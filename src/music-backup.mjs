// Portable collection data only. Do not copy SQLite files, temporary streams or audio cache.
export function exportCollections(profiles) {
  const snapshot = { version: 1 };
  for (const mode of ['listener', 'studio']) {
    const { db } = profiles[mode];
    const tracks = new Map();
    function collect(track) {
      const { play_count, last_played_at, cached, ...metadata } = track;
      tracks.set(track.id, metadata);
      return track.id;
    }
    const favorites = db.getFavorites().map(collect);
    const saved = db.getSavedTracks().map(collect);
    const playlists = db
      .getPlaylists()
      .map(({ tracks: items, ...playlist }) => ({ ...playlist, ids: items.map(collect) }));
    const albums = db.getSavedAlbums().map((album) => {
      const albumTracks = db.getAlbumTracks ? db.getAlbumTracks(album.album_id) : [];
      if (!albumTracks.length) return album;
      return {
        ...album,
        tracks: albumTracks.map((t, idx) => ({
          id: collect(t),
          disc_number: Math.max(1, Number(t.disc_number || 1) || 1),
          track_position: Math.max(1, Number(t.track_position || idx + 1) || idx + 1),
        })),
      };
    });
    snapshot[mode] = {
      tracks: [...tracks.values()],
      favorites,
      saved,
      playlists,
      artists: db.getFollowedArtists(),
      albums,
    };
  }
  validateCollections(snapshot);
  return snapshot;
}

export function validateCollections(snapshot) {
  if (snapshot === undefined) return;
  const requireValid = (value) => {
    if (!value) throw Error('Некорректные данные музыкальной коллекции в резервной копии.');
  };
  const id = (value) => typeof value === 'string' && /^[a-zA-Z0-9:_-]{1,160}$/.test(value);
  const number = (value) => Number.isSafeInteger(value) && value >= 0;
  const string = (value) => typeof value === 'string' && value.length <= 16384;
  const list = (value) => Array.isArray(value) && value.length <= 100000;
  requireValid(snapshot?.version === 1);
  for (const mode of ['listener', 'studio']) {
    const data = snapshot[mode];
    for (const key of ['tracks', 'favorites', 'saved', 'playlists', 'artists', 'albums'])
      requireValid(list(data?.[key]));
    const tracks = new Set();
    for (const t of data.tracks) {
      requireValid(
        id(t?.id) &&
          !tracks.has(t.id) &&
          ['local', 'deezer', 'youtube', 'soundcloud'].includes(t.source) &&
          string(t.title) &&
          string(t.artist) &&
          string(t.album) &&
          string(t.cover_url) &&
          string(t.source_url) &&
          (t.job_id === null || id(t.job_id)) &&
          number(t.artist_id) &&
          number(t.album_id) &&
          number(t.deezer_id) &&
          Number.isFinite(t.duration_sec) &&
          number(t.added_at) &&
          string(t.isrc) &&
          list(t.contributors) &&
          t.contributors.every((a) => number(a?.id) && string(a.name)),
      );
      tracks.add(t.id);
    }
    const refs = (ids) =>
      list(ids) && ids.every((v) => tracks.has(v)) && new Set(ids).size === ids.length;
    requireValid(refs(data.favorites) && refs(data.saved));
    const playlists = new Set();
    for (const p of data.playlists) {
      requireValid(
        id(p?.id) &&
          !playlists.has(p.id) &&
          string(p.title) &&
          p.title.trim() &&
          string(p.description) &&
          string(p.cover_url) &&
          number(p.created_at) &&
          number(p.updated_at) &&
          refs(p.ids),
      );
      playlists.add(p.id);
    }
    for (const a of data.artists)
      requireValid(
        number(a?.artist_id) &&
          a.artist_id > 0 &&
          string(a.name) &&
          string(a.picture_url) &&
          number(a.followed_at),
      );
    for (const a of data.albums)
      requireValid(
        number(a?.album_id) &&
          a.album_id > 0 &&
          number(a.artist_id) &&
          string(a.title) &&
          string(a.artist) &&
          string(a.cover_url) &&
          string(a.release_date) &&
          number(a.saved_at) &&
          (a.tracks === undefined ||
            (list(a.tracks) &&
              a.tracks.every(
                (ref) =>
                  tracks.has(ref?.id) &&
                  (ref.disc_number === undefined || number(ref.disc_number)) &&
                  (ref.track_position === undefined || number(ref.track_position)),
              ))),
      );
  }
}

export function importCollections(snapshot, profiles, available) {
  if (snapshot === undefined) return 0;
  validateCollections(snapshot);
  let count = 0;
  for (const mode of ['listener', 'studio']) {
    count += profiles[mode].db.mergeCollections(snapshot[mode], (id) => available(id, mode));
  }
  return count;
}
