use crate::db::MusicDb;
use crate::models::{FollowedArtist, Track};
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

static ID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-zA-Z0-9:_-]{1,160}$").unwrap());

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupPlaylist {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub cover_url: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupAlbumTrackRef {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_position: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupAlbum {
    pub album_id: i64,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artist_id: i64,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub release_date: String,
    pub saved_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracks: Option<Vec<BackupAlbumTrackRef>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModeCollection {
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub favorites: Vec<String>,
    #[serde(default)]
    pub saved: Vec<String>,
    #[serde(default)]
    pub playlists: Vec<BackupPlaylist>,
    #[serde(default)]
    pub artists: Vec<FollowedArtist>,
    #[serde(default)]
    pub albums: Vec<BackupAlbum>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionsSnapshot {
    pub version: u32,
    pub listener: ModeCollection,
    #[serde(default)]
    pub studio: ModeCollection,
}

fn export_mode(db: &MusicDb) -> ModeCollection {
    let mut tracks_map: HashMap<String, Track> = HashMap::new();
    let mut collect = |mut t: Track| -> String {
        let id = t.id.clone();
        t.play_count = 0;
        t.last_played_at = None;
        t.cached = false;
        tracks_map.insert(id.clone(), t);
        id
    };

    let favorites: Vec<String> = db.get_favorites().into_iter().map(&mut collect).collect();
    let saved: Vec<String> = db.get_saved_tracks().into_iter().map(&mut collect).collect();
    let playlists: Vec<BackupPlaylist> = db
        .get_playlists()
        .into_iter()
        .map(|p| {
            let ids = p.tracks.into_iter().map(&mut collect).collect();
            BackupPlaylist {
                id: p.id,
                title: p.title,
                description: p.description,
                cover_url: p.cover_url,
                created_at: p.created_at,
                updated_at: p.updated_at,
                ids,
            }
        })
        .collect();
    let albums: Vec<BackupAlbum> = db
        .get_saved_albums()
        .into_iter()
        .map(|alb| {
            let alb_tracks = db.get_album_tracks(alb.album_id);
            let tracks = if alb_tracks.is_empty() {
                None
            } else {
                Some(
                    alb_tracks
                        .into_iter()
                        .enumerate()
                        .map(|(idx, t)| {
                            let disc = t.disc_number.unwrap_or(1).max(1);
                            let pos = t
                                .track_position
                                .filter(|&p| p > 0)
                                .unwrap_or((idx + 1) as i64);
                            BackupAlbumTrackRef {
                                id: collect(t),
                                disc_number: Some(disc),
                                track_position: Some(pos),
                            }
                        })
                        .collect(),
                )
            };
            BackupAlbum {
                album_id: alb.album_id,
                title: alb.title,
                artist: alb.artist,
                artist_id: alb.artist_id,
                cover_url: alb.cover_url,
                release_date: alb.release_date,
                saved_at: alb.saved_at,
                tracks,
            }
        })
        .collect();

    ModeCollection {
        tracks: tracks_map.into_values().collect(),
        favorites,
        saved,
        playlists,
        artists: db.get_followed_artists(),
        albums,
    }
}

pub fn export_collections(listener: &MusicDb) -> Result<CollectionsSnapshot> {
    let snap = CollectionsSnapshot {
        version: 1,
        listener: export_mode(listener),
        studio: ModeCollection::default(),
    };
    validate_collections(Some(&snap))?;
    Ok(snap)
}

fn require(cond: bool) -> Result<()> {
    if !cond {
        return Err(anyhow!(
            "Некорректные данные музыкальной коллекции в резервной копии."
        ));
    }
    Ok(())
}

pub fn validate_collections(snapshot: Option<&CollectionsSnapshot>) -> Result<()> {
    let Some(snap) = snapshot else {
        return Ok(());
    };
    require(snap.version == 1)?;
    for data in [&snap.listener, &snap.studio] {
        require(data.tracks.len() <= 100_000)?;
        require(data.favorites.len() <= 100_000)?;
        require(data.saved.len() <= 100_000)?;
        require(data.playlists.len() <= 100_000)?;
        require(data.artists.len() <= 100_000)?;
        require(data.albums.len() <= 100_000)?;

        let mut track_ids = HashSet::new();
        for t in &data.tracks {
            require(
                ID_RE.is_match(&t.id)
                    && track_ids.insert(t.id.as_str())
                    && matches!(
                        t.source.as_str(),
                        "local" | "deezer" | "yandex" | "itunes" | "youtube" | "soundcloud" | "unknown"
                    )
                    && t.title.len() <= 16384
                    && t.artist.len() <= 16384
                    && t.album.len() <= 16384
                    && t.cover_url.len() <= 16384
                    && t.source_url.len() <= 16384
                    && t.job_id.as_deref().map(|j| ID_RE.is_match(j)).unwrap_or(true)
                    && t.artist_id >= 0
                    && t.album_id >= 0
                    && t.deezer_id >= 0
                    && t.duration_sec.is_finite()
                    && t.added_at >= 0
                    && t.isrc.len() <= 16384
                    && t.contributors.len() <= 100_000
                    && t.contributors
                        .iter()
                        .all(|c| c.id >= 0 && c.name.len() <= 16384),
            )?;
        }

        let check_refs = |ids: &[String]| -> Result<()> {
            require(ids.len() <= 100_000)?;
            let mut uniq = HashSet::new();
            for id in ids {
                require(track_ids.contains(id.as_str()) && uniq.insert(id.as_str()))?;
            }
            Ok(())
        };
        check_refs(&data.favorites)?;
        check_refs(&data.saved)?;

        let mut pl_ids = HashSet::new();
        for p in &data.playlists {
            require(
                ID_RE.is_match(&p.id)
                    && pl_ids.insert(p.id.as_str())
                    && !p.title.trim().is_empty()
                    && p.title.len() <= 16384
                    && p.description.len() <= 16384
                    && p.cover_url.len() <= 16384
                    && p.created_at >= 0
                    && p.updated_at >= 0,
            )?;
            check_refs(&p.ids)?;
        }

        for a in &data.artists {
            require(
                a.artist_id > 0
                    && a.name.len() <= 16384
                    && a.picture_url.len() <= 16384
                    && a.followed_at >= 0,
            )?;
        }

        for a in &data.albums {
            require(
                a.album_id > 0
                    && a.artist_id >= 0
                    && a.title.len() <= 16384
                    && a.artist.len() <= 16384
                    && a.cover_url.len() <= 16384
                    && a.release_date.len() <= 16384
                    && a.saved_at >= 0,
            )?;
            if let Some(refs) = &a.tracks {
                require(refs.len() <= 100_000)?;
                for r in refs {
                    require(
                        track_ids.contains(r.id.as_str())
                            && r.disc_number.map(|n| n >= 0).unwrap_or(true)
                            && r.track_position.map(|n| n >= 0).unwrap_or(true),
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub fn import_collections<F>(
    snapshot: Option<&CollectionsSnapshot>,
    listener: &MusicDb,
    available: F,
) -> Result<usize>
where
    F: Fn(&str, &str) -> bool,
{
    let Some(snap) = snapshot else {
        return Ok(0);
    };
    validate_collections(Some(snap))?;
    let count = listener.merge_collections(&snap.listener, |id| available(id, "listener"))?;
    Ok(count)
}
