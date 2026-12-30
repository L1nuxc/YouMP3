// Only these columns can cross devices. SQL identifiers never come from the network.
use super::MusicDb;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

const TABLES:&[(&str,&str,usize)]=&[
 ("playlists","id,title,description,cover_url,created_at,updated_at",1),
 ("saved_albums","album_id,title,artist,artist_id,cover_url,release_date,saved_at",1),
 ("tracks","id,is_favorite,added_at",1),
 ("playlist_tracks","playlist_id,track_id,position,added_at",2),
 ("album_tracks","album_id,track_id,disc_number,track_position",2),
 ("followed_artists","artist_id,name,picture_url,followed_at",1),
 ("taste_artists","artist_id,name,picture_url,position,added_at",1),
 ("disliked_items","item_key,kind,track_id,artist_id,title,artist,created_at",1),
 ("lyrics_offsets","track_id,offset_ms,updated_at",1),
 ("play_history","run_id,track_id,played_at,duration_played_sec,track_duration_sec,completion_ratio,outcome,context,session_id",1),
 ("wave_history","run_id,track_id,artist_id,mood,session_id,played_at,outcome",1),
 ("cloud_pref","key,value",1),
];
const TRACK:&str="id,source,deezer_id,title,artist,artist_id,contributors_json,album,album_id,duration_sec,cover_url,isrc,is_explicit,source_url,added_at";
fn fields(cols: &str, p: &str) -> String {
    cols.split(',').map(|c|{
 let v=if matches!(c,"cover_url"|"picture_url"|"source_url"){format!("CASE WHEN {p}.{c} LIKE 'https://%' OR {p}.{c} LIKE 'http://%' THEN {p}.{c} ELSE '' END")}else{format!("{p}.{c}")};
 format!("'{c}',{v}")
 }).collect::<Vec<_>>().join(",")
}
pub fn install(c: &Connection) -> Result<()> {
    if c.query_row(
        "SELECT 1 FROM sqlite_master WHERE name='cloud_state'",
        [],
        |_| Ok(()),
    )
    .optional()?
    .is_some()
    {
        return Ok(());
    }
    let tx = c.unchecked_transaction()?;
    tx.execute_batch("CREATE TABLE cloud_state(rev INTEGER,applying INTEGER,device TEXT);
 INSERT INTO cloud_state VALUES(0,0,hex(randomblob(16)));
 CREATE TABLE legacy_pages(section TEXT,token TEXT,body TEXT);
 CREATE TABLE cloud_pref(key TEXT PRIMARY KEY,value TEXT NOT NULL);
 CREATE TABLE outbox(seq INTEGER PRIMARY KEY AUTOINCREMENT,k TEXT UNIQUE,op TEXT,base INTEGER,payload TEXT);
 UPDATE play_history SET run_id='old-'||played_at||'-'||track_id||'-'||(SELECT count(*) FROM play_history p WHERE p.track_id=play_history.track_id AND p.played_at=play_history.played_at AND p.id<play_history.id) WHERE run_id='' OR run_id IS NULL;")?;
    for &(t, cols, n) in TABLES {
        let keys = cols.split(',').take(n).collect::<Vec<_>>();
        for event in ["seed", "INSERT", "UPDATE", "DELETE"] {
            let seed = event == "seed";
            let p = match event {
                "seed" => "s",
                "DELETE" => "old",
                _ => "new",
            };
            let k = format!(
                "json_array('{t}',{})",
                keys.iter()
                    .map(|x| format!("{p}.{x}"))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let mut condition = "1".to_string();
            let mut del = if event == "DELETE" { "1" } else { "0" };
            if t == "tracks" {
                condition = match event {
                    "UPDATE" => "old.is_favorite<>new.is_favorite",
                    "DELETE" => "old.is_favorite=1",
                    _ => {
                        if seed {
                            "s.is_favorite=1"
                        } else {
                            "new.is_favorite=1"
                        }
                    }
                }
                .into();
                if event == "UPDATE" {
                    del = "new.is_favorite=0";
                }
            }
            if t == "playlists" && event == "UPDATE" {
                condition="new.title IS NOT old.title OR new.description IS NOT old.description OR new.cover_url IS NOT old.cover_url".into();
            }
            if t == "playlist_tracks" && event == "UPDATE" {
                condition = "new.position IS NOT old.position".into();
            }
            if t == "wave_history" {
                if event == "DELETE" {
                    continue;
                }
                condition = format!("{p}.run_id<>'' AND {p}.outcome<>'queued'");
            }
            if t == "play_history" && event == "DELETE" {
                continue;
            }
            let track = if t == "tracks" {
                format!("json_object({})", fields(TRACK, p))
            } else if cols.contains("track_id") && t != "disliked_items" {
                format!(
                    "(SELECT json_object({}) FROM tracks a WHERE a.id={p}.track_id)",
                    fields(TRACK, "a")
                )
            } else {
                "NULL".into()
            };
            let row = fields(cols, p);
            let from = if seed {
                format!("FROM {t} s")
            } else {
                String::new()
            };
            let insert=format!("INSERT INTO outbox(k,op,base,payload) SELECT {k},hex(randomblob(16)),(SELECT rev FROM cloud_state),json_object('t','{t}','d',{del},'r',json_object({row}),'a',json({track}),'seed',{}) {from} WHERE {condition} ON CONFLICT(k) DO UPDATE SET op=excluded.op,base=excluded.base,payload=excluded.payload",seed as i32);
            if seed {
                tx.execute(&insert, [])?;
            } else {
                tx.execute_batch(&format!("CREATE TRIGGER cloud_{t}_{event} AFTER {event} ON {t} WHEN (SELECT applying FROM cloud_state)=0 BEGIN {insert}; END;"))?;
            }
        }
    }
    for (collection, t, id) in [
        ("favorites", "tracks", "id"),
        ("playlists", "playlists", "id"),
        ("savedAlbums", "saved_albums", "album_id"),
        ("followedArtists", "followed_artists", "artist_id"),
        ("dislikes", "disliked_items", "item_key"),
    ] {
        let key = if id.ends_with("_id") {
            "CAST(doc_id AS INTEGER)"
        } else {
            "doc_id"
        };
        tx.execute(&format!("INSERT OR IGNORE INTO outbox(k,op,base,payload) SELECT json_array('{t}',{key}),hex(randomblob(16)),0,json_object('t','{t}','d',1,'r',json_object('{id}',{key}),'at',deleted_at) FROM sync_tombstones WHERE collection=?"),[collection])?;
    }
    tx.execute("INSERT OR IGNORE INTO outbox(k,op,base,payload) SELECT json_array('taste_artists',CAST(doc_id AS INTEGER)),hex(randomblob(16)),0,json_object('t','taste_artists','d',1,'r',json_object('artist_id',CAST(doc_id AS INTEGER))) FROM sync_tombstones WHERE collection='followedArtists'",[])?;
    tx.commit()?;
    Ok(())
}
pub fn clear(c: &Connection) -> Result<()> {
    c.execute_batch("DELETE FROM play_history; DELETE FROM wave_history; INSERT OR REPLACE INTO sync_meta VALUES('historyCleared','1');
 DELETE FROM outbox WHERE json_extract(payload,'$.t') IN ('play_history','wave_history','clear');
 INSERT INTO outbox(k,op,base,payload) SELECT 'clear',hex(randomblob(16)),rev,json_object('t','clear') FROM cloud_state;")?;
    Ok(())
}
fn upsert(c: &Connection, t: &str, cols: &str, n: usize, row: &Value, ignore: bool) -> Result<()> {
    let fields = cols.split(',').collect::<Vec<_>>();
    let values = fields
        .iter()
        .map(|x| format!("json_extract(?1,'$.{x}')"))
        .collect::<Vec<_>>()
        .join(",");
    let changes = fields[n..]
        .iter()
        .map(|x| format!("{x}=excluded.{x}"))
        .collect::<Vec<_>>()
        .join(",");
    let action = if ignore {
        "NOTHING".into()
    } else {
        format!("UPDATE SET {changes}")
    };
    c.execute(
        &format!("INSERT INTO {t}({cols}) VALUES({values}) ON CONFLICT DO {action}"),
        [row.to_string()],
    )?;
    Ok(())
}
impl MusicDb {
    pub fn legacy_pages(
        &self,
        section: &str,
    ) -> Result<(Vec<serde_json::Map<String, Value>>, String, bool)> {
        let c = self.conn.lock();
        let mut stmt =
            c.prepare("SELECT token,body FROM legacy_pages WHERE section=? ORDER BY rowid")?;
        let mut rows = stmt.query([section])?;
        let mut docs = vec![];
        let mut token = String::new();
        let mut complete = false;
        while let Some(row) = rows.next()? {
            token = row.get(0)?;
            complete = token.is_empty();
            docs.extend(serde_json::from_str::<Vec<serde_json::Map<String, Value>>>(
                &row.get::<_, String>(1)?,
            )?);
        }
        Ok((docs, token, complete))
    }
    pub fn save_legacy_page(
        &self,
        section: &str,
        token: &str,
        docs: &[serde_json::Map<String, Value>],
    ) -> Result<()> {
        self.conn.lock().execute(
            "INSERT INTO legacy_pages VALUES(?,?,?)",
            params![section, token, serde_json::to_string(docs)?],
        )?;
        Ok(())
    }
    pub fn finish_legacy(&self, now: i64) -> Result<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO sync_meta VALUES('legacySince',?)",
            [now.to_string()],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO sync_meta VALUES('legacyCheck',?)",
            [now.to_string()],
        )?;
        tx.execute_batch("INSERT OR REPLACE INTO sync_meta SELECT substr(key,6),value FROM sync_meta WHERE key LIKE 'next:legacyCursor:%'; DELETE FROM sync_meta WHERE key LIKE 'next:legacyCursor:%'; DELETE FROM legacy_pages;")?;
        tx.commit()?;
        Ok(())
    }
    pub fn cloud_count(&self) -> i64 {
        self.conn
            .lock()
            .query_row("SELECT count(*) FROM outbox", [], |r| r.get(0))
            .unwrap_or_default()
    }
    pub fn revision(&self) -> Result<i64> {
        Ok(self
            .conn
            .lock()
            .query_row("SELECT rev FROM cloud_state", [], |r| r.get(0))?)
    }
    pub fn cloud_batch(&self) -> Result<Vec<Value>> {
        let c = self.conn.lock();
        let mut s = c.prepare(
            "SELECT op,base,payload,device FROM outbox,cloud_state ORDER BY seq LIMIT 200",
        )?;
        let mut rows = s.query([])?;
        let mut result = vec![];
        let mut size = 0;
        while let Some(r) = rows.next()? {
            let data: String = r.get(2)?;
            size += data.len() + 160;
            if size > 350000 {
                ensure!(!result.is_empty(), "oversize");
                break;
            }
            result.push(json!({"op":r.get::<_,String>(0)?,"base":r.get::<_,i64>(1)?,"src":r.get::<_,String>(3)?,"v":serde_json::from_str::<Value>(&data)?}));
        }
        Ok(result)
    }
    pub fn cloud_apply(&self, rev: i64, events: &[Value]) -> Result<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        ensure!(
            tx.execute(
                "UPDATE cloud_state SET applying=1,rev=? WHERE rev=? ",
                params![rev, rev - 1]
            )? == 1,
            "revision gap"
        );
        let mut counts = false;
        for e in events {
            let v = &e["v"];
            let t = v["t"].as_str().unwrap_or("");
            let own = tx.query_row(
                "SELECT device=? FROM cloud_state",
                [e["src"].as_str().unwrap_or("")],
                |r| r.get::<_, bool>(0),
            )?;
            if own {
                tx.execute(
                    "DELETE FROM outbox WHERE op=?",
                    [e["op"].as_str().unwrap_or("")],
                )?;
                continue;
            }
            if t == "clear" {
                tx.execute_batch("DELETE FROM play_history; DELETE FROM wave_history; INSERT OR REPLACE INTO sync_meta VALUES('historyCleared','1'); DELETE FROM outbox WHERE json_extract(payload,'$.t') IN ('play_history','wave_history');")?;
                counts = true;
                continue;
            }
            let &(table, cols, n) = TABLES
                .iter()
                .find(|x| x.0 == t)
                .ok_or_else(|| anyhow::anyhow!("unknown entity"))?;
            let row = &v["r"];
            let mut keys = vec![json!(t)];
            let mut clauses = vec![];
            for key in cols.split(',').take(n) {
                ensure!(!row[key].is_null(), "missing key");
                keys.push(row[key].clone());
                clauses.push(format!("{key}=json_extract(?1,'$.{key}')"));
            }
            if t == "play_history" {
                // Older clients keyed a play by time and track. Prefer a full run over its legacy alias.
                let id = row["run_id"].as_str().unwrap_or("");
                let legacy = format!(
                    "old-{}-{}-0",
                    row["played_at"],
                    row["track_id"].as_str().unwrap_or("")
                );
                if id==legacy && tx.query_row("SELECT EXISTS(SELECT 1 FROM play_history WHERE played_at=? AND track_id=? AND run_id<>?)",params![row["played_at"].as_i64(),row["track_id"].as_str(),id],|r|r.get::<_,bool>(0))?{continue}
                if id != legacy && !id.starts_with("old-") {
                    tx.execute("DELETE FROM play_history WHERE run_id=?", [&legacy])?;
                    tx.execute(
                        "DELETE FROM outbox WHERE k=json_array('play_history',?)",
                        [&legacy],
                    )?;
                }
            }
            let key = Value::Array(keys).to_string();
            let del = v["d"] == 1;
            if matches!(t, "play_history" | "wave_history")
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox WHERE k='clear')",
                    [],
                    |r| r.get::<_, bool>(0),
                )?
            {
                continue;
            }
            if del {
                tx.execute("DELETE FROM outbox WHERE k=?", [&key])?;
                if matches!(t, "playlists" | "saved_albums") {
                    let (child, field, id) = if t == "playlists" {
                        ("playlist_tracks", "playlist_id", "id")
                    } else {
                        ("album_tracks", "album_id", "album_id")
                    };
                    tx.execute("DELETE FROM outbox WHERE json_extract(payload,'$.t')=? AND json_extract(payload,?)=json_extract(?,?)",params![child,format!("$.r.{field}"),row.to_string(),format!("$.{id}")])?;
                }
            } else {
                tx.execute(
                    "DELETE FROM outbox WHERE k=? AND json_extract(payload,'$.seed')=1",
                    [&key],
                )?;
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox WHERE k=?)",
                    [&key],
                    |r| r.get::<_, bool>(0),
                )? {
                    continue;
                }
            }
            if del {
                let sql = if t == "tracks" {
                    "UPDATE tracks SET is_favorite=0".into()
                } else {
                    format!("DELETE FROM {table}")
                };
                tx.execute(
                    &format!("{sql} WHERE {}", clauses.join(" AND ")),
                    [row.to_string()],
                )?;
            } else {
                if v["a"].is_object() {
                    upsert(&tx, "tracks", TRACK, 1, &v["a"], true)?;
                }
                if t == "tracks" {
                    tx.execute(
                        "UPDATE tracks SET is_favorite=1,added_at=? WHERE id=?",
                        params![row["added_at"].as_i64(), row["id"].as_str()],
                    )?;
                } else {
                    if t == "cloud_pref" {
                        ensure!(
                            matches!(
                                row["key"].as_str(),
                                Some(
                                    "wave-settings"
                                        | "wave-sources"
                                        | "history-paused-listener"
                                        | "resume"
                                )
                            ),
                            "bad key"
                        );
                    }
                    if t == "playlist_tracks" || t == "album_tracks" {
                        let (parent, id, f) = if t == "playlist_tracks" {
                            ("playlists", "id", "playlist_id")
                        } else {
                            ("saved_albums", "album_id", "album_id")
                        };
                        if !tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {parent} WHERE {id}=json_extract(?1,'$.{f}'))"),[row.to_string()],|r|r.get::<_,bool>(0))?{continue}
                    }
                    upsert(&tx, table, cols, n, row, false)?;
                    counts |= t == "play_history";
                }
            }
        }
        if counts {
            tx.execute_batch("CREATE INDEX IF NOT EXISTS cloud_counts ON play_history(track_id,played_at); UPDATE tracks SET play_count=(SELECT count(*) FROM play_history WHERE track_id=tracks.id),last_played_at=(SELECT max(played_at) FROM play_history WHERE track_id=tracks.id);")?;
        }
        tx.execute_batch("UPDATE cloud_state SET applying=0")?;
        tx.commit()?;
        Ok(())
    }
}
impl MusicDb {
    pub fn import_play(&self, track: &crate::models::Track, at: i64, outcome: &str) -> Result<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM play_history WHERE played_at=? AND track_id=?) OR EXISTS(SELECT 1 FROM outbox WHERE k='clear')",params![at,track.id],|r|r.get::<_,bool>(0))?{return Ok(())}
        let id = super::upsert_track_conn(&tx, track)?;
        tx.execute(
            "INSERT INTO play_history(run_id,track_id,played_at,outcome) VALUES(?,?,?,?)",
            params![format!("old-{at}-{id}-0"), id, at, outcome],
        )?;
        tx.execute("UPDATE tracks SET play_count=play_count+1,last_played_at=max(coalesce(last_played_at,0),?) WHERE id=?",params![at,id])?;
        tx.commit()?;
        Ok(())
    }
    pub fn resume_queue(&self, save: Option<&Value>) -> Result<Option<Value>> {
        let c = self.conn.lock();
        if let Some(value) = save {
            let mut queue = value.clone();
            let index = queue["index"].as_u64().unwrap_or(u64::MAX) as usize;
            let tracks = queue["tracks"]
                .as_array_mut()
                .ok_or_else(|| anyhow::anyhow!("queue"))?;
            ensure!(tracks.len() <= 250 && index < tracks.len(), "queue");
            for track in tracks {
                let obj = track
                    .as_object_mut()
                    .ok_or_else(|| anyhow::anyhow!("track"))?;
                obj.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "id" | "source"
                            | "artist"
                            | "artist_id"
                            | "title"
                            | "album"
                            | "album_id"
                            | "duration_sec"
                            | "rank"
                            | "isrc"
                            | "is_explicit"
                            | "source_url"
                            | "cover_url"
                            | "canonical_id"
                            | "source_label"
                            | "release_tier"
                            | "uploader"
                            | "version_tag"
                    )
                });
                ensure!(
                    obj.get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| {
                            let valid_prefix = id.starts_with("dz:")
                                || id.starts_with("it:")
                                || id.starts_with("ym:")
                                || id.starts_with("yt:")
                                || id.starts_with("sc:");
                            valid_prefix
                                && id.len() <= 160
                                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
                        }),
                    "local"
                );
            }
            queue.as_object_mut().unwrap().retain(|k, _| {
                matches!(
                    k.as_str(),
                    "tracks" | "index" | "version" | "position" | "shuffle" | "repeat"
                )
            });
            ensure!(queue.to_string().len() < 180000, "queue");
            c.execute("INSERT INTO cloud_pref VALUES('resume',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",[queue.to_string()])?;
        }
        let raw: Option<String> = c
            .query_row("SELECT value FROM cloud_pref WHERE key='resume'", [], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    pub fn music_prefs(
        &self,
        p: &mut crate::models::Preferences,
        previous: Option<&crate::models::Preferences>,
    ) -> Result<bool> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        let mut changed = false;
        for k in ["wave-settings", "wave-sources", "history-paused-listener"] {
            if let Some(v) = p.get(k) {
                if v.len() > 2048 {
                    continue;
                }
                if previous.is_none() {
                    tx.execute(
                        "INSERT OR IGNORE INTO cloud_pref VALUES(?,?)",
                        params![k, v],
                    )?;
                } else if previous.and_then(|x| x.get(k)) != Some(v) {
                    changed|=tx.execute("INSERT INTO cloud_pref VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",params![k,v])?>0;
                }
            }
            if let Some(v) = tx
                .query_row("SELECT value FROM cloud_pref WHERE key=?", [k], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?
            {
                p.insert(k.into(), v);
            }
        }
        tx.commit()?;
        Ok(changed)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn send(a: &MusicDb, b: &MusicDb) -> Result<()> {
        while a.cloud_count() > 0 {
            let next = a.revision()? + 1;
            let batch = a.cloud_batch()?;
            b.cloud_apply(next, &batch)?;
            a.cloud_apply(next, &batch)?;
        }
        Ok(())
    }
    #[test]
    fn two_devices() -> Result<()> {
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let a = MusicDb::open(&path, "listener")?;
        let b = MusicDb::open(&path.join("b"), "listener")?;
        for i in 0..200 {
            let id = format!("dz:{i}");
            let track = crate::models::Track {
                id: id.clone(),
                title: "test".into(),
                source: "deezer".into(),
                ..Default::default()
            };
            a.upsert_track(&track)?;
            a.set_favorite(&id, true);
            if i < 30 {
                a.import_play(&track, i + 1, "played")?;
            }
        }
        assert_eq!(a.cloud_count(), 230);
        send(&a, &b)?;
        assert_eq!(b.get_favorites().len(), 200);
        assert_eq!(b.get_history(100).len(), 30);
        for _ in 0..12 {
            assert_eq!(a.revision()?, b.revision()?);
            assert!(a.cloud_batch()?.is_empty());
            assert_eq!(b.cloud_count(), 0);
        }
        a.follow_artist(42, "artist", "", None)?;
        send(&a, &b)?;
        b.unfollow_artist(42);
        send(&b, &a)?;
        assert!(a.get_taste_artists().is_empty());
        a.conn.lock().execute_batch(
            "INSERT INTO playlists(id,title,created_at,updated_at) VALUES('p','title',1,1)",
        )?;
        send(&a, &b)?;
        for (db, id) in [(&a, "dz:1"), (&b, "dz:2")] {
            db.conn
                .lock()
                .execute("INSERT INTO playlist_tracks VALUES('p',?,0,1)", [id])?;
        }
        send(&a, &b)?;
        send(&b, &a)?;
        assert_eq!(a.get_playlists()[0].tracks.len(), 2);
        b.clear_history();
        send(&b, &a)?;
        assert!(a.get_history(100).is_empty());
        a.set_favorite("dz:0", false);
        let batch = a.cloud_batch()?;
        assert_eq!(batch.len(), 1);
        drop(a);
        let a = MusicDb::open(&path, "listener")?;
        assert_eq!(batch, a.cloud_batch()?);
        send(&a, &b)?;
        assert_eq!(b.get_favorites().len(), 199);
        drop(a);
        drop(b);
        std::fs::remove_dir_all(path)?;
        Ok(())
    }

    #[test]
    fn two_devices_sync_preserves_multisource_ids_playlist_order_and_resume_queue() -> Result<()> {
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let a = MusicDb::open(&path, "listener")?;
        let b = MusicDb::open(&path.join("b"), "listener")?;

        let tracks = vec![
            crate::models::Track {
                id: "dz:100".into(),
                source: "deezer".into(),
                title: "Legacy Track".into(),
                artist: "Artist A".into(),
                ..Default::default()
            },
            crate::models::Track {
                id: "ym:200".into(),
                source: "yandex".into(),
                title: "Yandex Track".into(),
                artist: "Artist A".into(),
                ..Default::default()
            },
            crate::models::Track {
                id: "yt:dQw4w9WgXcQ".into(),
                source: "youtube".into(),
                title: "Rare Demo".into(),
                artist: "Artist A".into(),
                source_url: "https://music.youtube.com/watch?v=dQw4w9WgXcQ".into(),
                ..Default::default()
            },
            crate::models::Track {
                id: "sc:55443322".into(),
                source: "soundcloud".into(),
                title: "SC Exclusive".into(),
                artist: "Artist A".into(),
                source_url: "https://soundcloud.com/artista/sc-exclusive".into(),
                ..Default::default()
            },
        ];

        for t in &tracks {
            a.upsert_track(t)?;
            a.set_favorite(&t.id, true);
        }
        let pl = a.create_playlist(None, "MultiSource", "", "", &tracks, &[])?;
        a.resume_queue(Some(&serde_json::json!({
            "index": 2,
            "position": 42.5,
            "tracks": tracks,
        })))?;

        send(&a, &b)?;
        let fav_ids: Vec<String> = b.get_favorites().into_iter().map(|t| t.id).collect();
        assert!(fav_ids.contains(&"dz:100".to_string()));
        assert!(fav_ids.contains(&"yt:dQw4w9WgXcQ".to_string()));
        assert!(fav_ids.contains(&"sc:55443322".to_string()));

        let synced_pl = b.get_playlists().into_iter().find(|p| p.id == pl.id).unwrap();
        let order: Vec<String> = synced_pl.tracks.into_iter().map(|t| t.id).collect();
        assert_eq!(order, vec!["dz:100", "ym:200", "yt:dQw4w9WgXcQ", "sc:55443322"]);

        let resumed = b.resume_queue(None)?.expect("resume pref synced");
        let resumed_raw = resumed.to_string();
        assert!(resumed_raw.contains("yt:dQw4w9WgXcQ"));
        assert!(resumed_raw.contains("sc:55443322"));

        drop(a);
        drop(b);
        std::fs::remove_dir_all(path)?;
        Ok(())
    }
}
