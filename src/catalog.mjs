import { alternateLayout, artistKey, searchTerms } from '../public/artist-search.js';
const DEEZER_API_BASE = 'https://api.deezer.com';
const CACHE_TTL_MS = 5 * 60 * 1000;
const CACHE_MAX_ENTRIES = 200;
const REQUEST_TIMEOUT_MS = 8000;

const cache = new Map();
const inFlight = new Map();

function getCached(key) {
  const entry = cache.get(key);
  if (!entry) return null;
  if (Date.now() >= entry.expiresAt) {
    cache.delete(key);
    return null;
  }
  cache.delete(key);
  cache.set(key, entry);
  return entry.value;
}

function setCached(key, value) {
  if (cache.has(key)) cache.delete(key);
  while (cache.size >= CACHE_MAX_ENTRIES) {
    const oldestKey = cache.keys().next().value;
    cache.delete(oldestKey);
  }
  cache.set(key, { value, expiresAt: Date.now() + CACHE_TTL_MS });
}

async function fetchDeezer(endpoint) {
  const url = `${DEEZER_API_BASE}${endpoint}`;
  const cached = getCached(url);
  if (cached) return cached;

  let pending = inFlight.get(url);
  if (!pending) {
    pending = (async () => {
      const res = await fetch(url, {
        headers: { Accept: 'application/json' },
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      });
      if (!res.ok) {
        throw Object.assign(new Error(`Deezer API HTTP ${res.status}`), { status: res.status });
      }
      const data = await res.json();
      if (data?.error) {
        const status = data.error.code === 800 ? 404 : 502;
        throw Object.assign(new Error(data.error.message || 'Deezer API error'), {
          status,
          code: data.error.code,
        });
      }
      setCached(url, data);
      return data;
    })().finally(() => {
      inFlight.delete(url);
    });
    inFlight.set(url, pending);
  }
  return pending;
}

export function normalizeDeezerTrack(raw) {
  return {
    id: 'dz:' + raw.id,
    source: 'deezer',
    deezer_id: Number(raw.id),
    title: raw.title || '',
    artist: raw.artist?.name || '',
    artist_id: Number(raw.artist?.id || 0),
    contributors: Array.isArray(raw.contributors)
      ? raw.contributors
          .map((c) => ({ id: Number(c.id || 0), name: c.name || '' }))
          .filter((c) => c.name)
      : raw.artist?.name
        ? [{ id: Number(raw.artist.id || 0), name: raw.artist.name }]
        : [],
    album: raw.album?.title || '',
    album_id: Number(raw.album?.id || 0),
    duration_sec: Number(raw.duration || 0),
    cover_url: raw.album?.cover_xl || raw.album?.cover_big || raw.album?.cover_medium || '',
    isrc: raw.isrc || '',
    is_explicit: Boolean(raw.explicit_lyrics),
    source_url: raw.link || 'https://www.deezer.com/track/' + raw.id,
    job_id: null,
    cached: false,
  };
}

function normalizeDeezerArtist(raw) {
  return {
    id: Number(raw.id),
    name: raw.name || '',
    picture_url: raw.picture_xl || raw.picture_big || raw.picture_medium || raw.picture || '',
    nb_fan: Number(raw.nb_fan || 0),
    nb_album: Number(raw.nb_album || 0),
    link: raw.link || `https://www.deezer.com/artist/${raw.id}`,
  };
}

function normalizeDeezerAlbum(raw) {
  return {
    id: Number(raw.id),
    title: raw.title || '',
    artist: raw.artist?.name || '',
    artist_id: Number(raw.artist?.id || 0),
    cover_url: raw.cover_xl || raw.cover_big || raw.cover_medium || raw.cover || '',
    release_date: raw.release_date || '',
    nb_tracks: Number(raw.nb_tracks || 0),
    record_type: raw.record_type || 'album',
    link: raw.link || `https://www.deezer.com/album/${raw.id}`,
  };
}

export function normalizeDeezerPlaylist(raw) {
  return {
    id: Number(raw.id),
    title: raw.title || '',
    description: raw.description || '',
    creator: raw.user?.name || raw.creator?.name || 'Подборка',
    nb_tracks: Number(raw.nb_tracks || raw.tracks?.data?.length || 0),
    cover_url: raw.picture_xl || raw.picture_big || raw.picture_medium || raw.picture || '',
    link: raw.link || `https://www.deezer.com/playlist/${raw.id}`,
  };
}

export const HOME_GENRES = [
  { id: 0, name: 'Всё' },
  { id: 132, name: 'Поп' },
  { id: 116, name: 'Хип-хоп' },
  { id: 152, name: 'Рок' },
  { id: 106, name: 'Электроника' },
  { id: 113, name: 'Танцевальная' },
  { id: 165, name: 'R&B' },
  { id: 85, name: 'Альтернатива' },
  { id: 129, name: 'Джаз' },
  { id: 98, name: 'Классика' },
];

function normText(s) {
  return String(s || '')
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^\p{L}\p{N}\s]+/gu, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

function matchStrength(queryNorm, candidateText, baseBias = 0) {
  const c = normText(candidateText);
  if (!c || !queryNorm) return baseBias;
  if (c === queryNorm) return 100 + baseBias;
  if (c.startsWith(queryNorm)) return 75 + baseBias;
  if (c.includes(queryNorm)) return 50 + baseBias;
  const qTokens = queryNorm.split(' ');
  const cTokens = new Set(c.split(' '));
  let hits = 0;
  for (const t of qTokens) if (cTokens.has(t)) hits++;
  return (qTokens.length ? (hits / qTokens.length) * 35 : 0) + baseBias;
}

function pickTopResult(query, tracks, artists, albums) {
  const qNorm = normText(query);
  const candidates = [];
  if (artists[0]) {
    candidates.push({
      kind: 'artist',
      item: artists[0],
      score:
        artistKey(query) && artistKey(query) === artistKey(artists[0].name)
          ? 106
          : matchStrength(qNorm, artists[0].name, 6),
    });
  }
  if (tracks[0]) {
    const combined = `${tracks[0].artist} ${tracks[0].title}`;
    const s = Math.max(matchStrength(qNorm, tracks[0].title, 4), matchStrength(qNorm, combined, 3));
    candidates.push({ kind: 'track', item: tracks[0], score: s });
  }
  if (albums[0]) {
    candidates.push({
      kind: 'album',
      item: albums[0],
      score: matchStrength(qNorm, albums[0].title, 2),
    });
  }
  if (!candidates.length) return null;
  candidates.sort((a, b) => b.score - a.score);
  return { kind: candidates[0].kind, item: candidates[0].item };
}

async function searchExact(query, type = 'all') {
  const q = String(query || '').trim();
  if (!q) return { query: '', topResult: null, tracks: [], artists: [], albums: [] };

  const encoded = encodeURIComponent(q);
  const kind = String(type || 'all').toLowerCase();
  const wantTracks = kind === 'all' || kind === 'tracks' || kind === 'track';
  const wantArtists = kind === 'all' || kind === 'artists' || kind === 'artist';
  const wantAlbums = kind === 'all' || kind === 'albums' || kind === 'album';

  const [tracksRes, artistsRes, albumsRes] = await Promise.allSettled([
    wantTracks ? fetchDeezer(`/search/track?q=${encoded}&limit=25`) : Promise.resolve({ data: [] }),
    wantArtists
      ? fetchDeezer(`/search/artist?q=${encoded}&limit=10`)
      : Promise.resolve({ data: [] }),
    wantAlbums ? fetchDeezer(`/search/album?q=${encoded}&limit=12`) : Promise.resolve({ data: [] }),
  ]);

  const failures = [tracksRes, artistsRes, albumsRes].filter((r) => r.status === 'rejected');
  const activeCount = [wantTracks, wantArtists, wantAlbums].filter(Boolean).length;
  if (activeCount > 0 && failures.length === activeCount) {
    throw failures[0].reason;
  }

  const tracks =
    tracksRes.status === 'fulfilled' && Array.isArray(tracksRes.value?.data)
      ? tracksRes.value.data.map(normalizeDeezerTrack)
      : [];
  const artists =
    artistsRes.status === 'fulfilled' && Array.isArray(artistsRes.value?.data)
      ? artistsRes.value.data.map(normalizeDeezerArtist)
      : [];
  const albums =
    albumsRes.status === 'fulfilled' && Array.isArray(albumsRes.value?.data)
      ? albumsRes.value.data.map(normalizeDeezerAlbum)
      : [];

  return {
    query: q,
    topResult: pickTopResult(q, tracks, artists, albums),
    tracks,
    artists,
    albums,
  };
}

function containsQuery(page, query) {
  const key = artistKey(query);
  if (!key) return false;
  const matches = (text) => artistKey(text || '').includes(key);
  return (
    page.artists.some((a) => matches(a.name)) ||
    [...page.tracks, ...page.albums].some(
      (item) =>
        matches(item.title) ||
        matches(item.artist) ||
        matches(item.artist + ' ' + item.title) ||
        matches(item.title + ' ' + item.artist) ||
        item.contributors?.some((a) => matches(a.name)),
    )
  );
}

export async function searchCatalog(query, type = 'all') {
  const original = await searchVariants(query, type);
  const alternate = alternateLayout(original.query);
  if (!alternate || containsQuery(original, original.query)) return original;
  // Only accept a layout correction if the catalogue actually corroborates it.
  try {
    const corrected = await searchVariants(alternate, type);
    if (containsQuery(corrected, alternate)) {
      return { ...corrected, query: original.query, correctedQuery: alternate };
    }
  } catch {
    // Preserve usable results if the second lookup fails.
  }
  return original;
}

async function searchVariants(query, type) {
  const q = String(query || '').trim();
  const key = artistKey(q);
  const results = await Promise.allSettled(searchTerms(q).map((term) => searchExact(term, type)));
  const pages = results.filter((r) => r.status === 'fulfilled').map((r) => r.value);
  if (!pages.length) throw results[0].reason;
  const merge = (field) => [
    ...new Map(pages.flatMap((p) => p[field]).map((item) => [item.id, item])).values(),
  ];
  const rank = (a) => {
    if (!key || artistKey(a.name) !== key) return 0;
    return 1 + Math.log10(1 + a.nb_fan) + (normText(a.name) === normText(q) ? 0.35 : 0);
  };
  const artists = merge('artists')
    .sort((a, b) => rank(b) - rank(a))
    .slice(0, 12);
  const match = artists.find((a) => rank(a) > 0);
  const preferred = match && pages.find((p) => p.artists[0]?.id === match.id);
  if (preferred) pages.sort((a, b) => Number(b === preferred) - Number(a === preferred));
  const relevance = (t) =>
    match && (t.artist_id === match.id || t.contributors?.some((a) => a.id === match.id))
      ? 3
      : normText(t.title) === normText(q)
        ? 2
        : key && artistKey(t.artist) === key
          ? 1
          : 0;
  const tracks = merge('tracks')
    .sort((a, b) => relevance(b) - relevance(a))
    .slice(0, 40);
  const albums = merge('albums')
    .sort((a, b) => relevance(b) - relevance(a))
    .slice(0, 20);
  return {
    query: q,
    topResult: pickTopResult(q, tracks, artists, albums),
    tracks,
    artists,
    albums,
  };
}

function extractAlbumsFromTracks(tracks) {
  const seen = new Set();
  const albums = [];
  for (const t of tracks) {
    if (!t.album_id || !t.album || seen.has(t.album_id)) continue;
    seen.add(t.album_id);
    albums.push({
      id: t.album_id,
      title: t.album,
      artist: t.artist,
      artist_id: t.artist_id,
      cover_url: t.cover_url,
      release_date: '',
      nb_tracks: 0,
      record_type: 'album',
      link: `https://www.deezer.com/album/${t.album_id}`,
    });
    if (albums.length >= 12) break;
  }
  return albums;
}

export async function getCharts() {
  const [data, selection] = await Promise.all([
    fetchDeezer('/chart/0?limit=20'),
    fetchDeezer('/editorial/0/selection?limit=12').catch(() => ({ data: [] })),
  ]);
  const tracks = Array.isArray(data?.tracks?.data)
    ? data.tracks.data.map(normalizeDeezerTrack)
    : [];
  const chartAlbums = Array.isArray(data?.albums?.data)
    ? data.albums.data.map(normalizeDeezerAlbum)
    : [];
  const editorialAlbums = Array.isArray(selection?.data)
    ? selection.data.filter((item) => item?.id && item?.title).map(normalizeDeezerAlbum)
    : [];
  const albums = chartAlbums.length
    ? chartAlbums
    : editorialAlbums.length
      ? editorialAlbums
      : extractAlbumsFromTracks(tracks);
  const artists = Array.isArray(data?.artists?.data)
    ? data.artists.data.map(normalizeDeezerArtist)
    : [];
  const playlists = Array.isArray(data?.playlists?.data)
    ? data.playlists.data.filter((p) => p?.id && p?.title).map(normalizeDeezerPlaylist)
    : [];
  return { tracks, albums, artists, playlists };
}

export async function getHomeFeed(genreId = 0) {
  const gid = HOME_GENRES.some((g) => g.id === Number(genreId)) ? Number(genreId) : 0;
  const [tracksRes, playlistsRes, artistsRes, selectionRes] = await Promise.allSettled([
    fetchDeezer(`/chart/${gid}/tracks?limit=20`),
    fetchDeezer(`/chart/${gid}/playlists?limit=14`),
    fetchDeezer(`/chart/${gid}/artists?limit=14`),
    fetchDeezer(`/editorial/${gid}/selection?limit=12`),
  ]);

  if (
    tracksRes.status === 'rejected' &&
    playlistsRes.status === 'rejected' &&
    artistsRes.status === 'rejected'
  ) {
    throw tracksRes.reason;
  }

  const tracks =
    tracksRes.status === 'fulfilled' && Array.isArray(tracksRes.value?.data)
      ? tracksRes.value.data.map(normalizeDeezerTrack)
      : [];
  const playlists =
    playlistsRes.status === 'fulfilled' && Array.isArray(playlistsRes.value?.data)
      ? playlistsRes.value.data.filter((p) => p?.id && p?.title).map(normalizeDeezerPlaylist)
      : [];
  const artists =
    artistsRes.status === 'fulfilled' && Array.isArray(artistsRes.value?.data)
      ? artistsRes.value.data.map(normalizeDeezerArtist)
      : [];
  const selection =
    selectionRes.status === 'fulfilled' && Array.isArray(selectionRes.value?.data)
      ? selectionRes.value.data.filter((a) => a?.id && a?.title).map(normalizeDeezerAlbum)
      : [];
  const albums = selection.length >= 4 ? selection : extractAlbumsFromTracks(tracks);

  return {
    genreId: gid,
    genres: HOME_GENRES,
    tracks,
    playlists,
    artists,
    albums,
  };
}

export async function getCatalogPlaylist(playlistId) {
  const id = Number(playlistId);
  if (!Number.isFinite(id) || id <= 0) {
    throw Object.assign(new Error('Invalid playlist id'), { status: 400 });
  }
  const raw = await fetchDeezer(`/playlist/${id}`);
  const playlist = normalizeDeezerPlaylist(raw);
  const tracks = Array.isArray(raw?.tracks?.data)
    ? raw.tracks.data.filter((t) => t?.id && t?.title).map(normalizeDeezerTrack)
    : [];
  return { playlist, tracks };
}

export async function getArtistMix(artistIds = []) {
  const ids = [...new Set(artistIds.map(Number).filter((n) => Number.isFinite(n) && n > 0))].slice(
    0,
    3,
  );
  if (!ids.length) return { artists: [], tracks: [] };

  const relatedLists = await Promise.all(
    ids.map((id) => fetchDeezer(`/artist/${id}/related?limit=6`).catch(() => ({ data: [] }))),
  );
  const seenArtists = new Set(ids);
  const relatedArtists = [];
  for (const list of relatedLists) {
    for (const raw of list?.data || []) {
      const a = normalizeDeezerArtist(raw);
      if (a.id > 0 && !seenArtists.has(a.id)) {
        seenArtists.add(a.id);
        relatedArtists.push(a);
      }
    }
  }
  const sampleArtists = relatedArtists.slice(0, 4);
  const topLists = await Promise.all(
    sampleArtists.map((a) =>
      fetchDeezer(`/artist/${a.id}/top?limit=4`).catch(() => ({ data: [] })),
    ),
  );
  const tracks = uniqueRecordings(
    topLists.flatMap((list, idx) =>
      (list?.data || []).map((t) =>
        normalizeDeezerTrack({
          ...t,
          artist: t.artist?.name
            ? t.artist
            : { id: sampleArtists[idx].id, name: sampleArtists[idx].name },
        }),
      ),
    ),
  ).slice(0, 10);

  return { artists: relatedArtists.slice(0, 10), tracks };
}

export async function getArtist(artistId) {
  const id = Number(artistId);
  if (!Number.isFinite(id) || id <= 0) {
    throw Object.assign(new Error('Invalid artist id'), { status: 400 });
  }
  const artistRequest = fetchDeezer(`/artist/${id}`);
  const [artistRaw, topRaw, albumsRaw, relatedRaw, searchRaw] = await Promise.all([
    artistRequest,
    fetchDeezer(`/artist/${id}/top?limit=25`).catch(() => ({ data: [] })),
    fetchDeezer(`/artist/${id}/albums?limit=100`).catch(() => ({ data: [] })),
    fetchDeezer(`/artist/${id}/related?limit=10`).catch(() => ({ data: [] })),
    artistRequest
      .then((a) => fetchDeezer('/search/track?q=' + encodeURIComponent(a.name) + '&limit=100'))
      .catch(() => ({ data: [] })),
  ]);
  const artist = normalizeDeezerArtist(artistRaw);
  const topTracks = Array.isArray(topRaw?.data)
    ? topRaw.data.map((t) =>
        normalizeDeezerTrack({
          ...t,
          artist: t.artist?.name ? t.artist : { id: artist.id, name: artist.name },
        }),
      )
    : [];
  const albums = Array.isArray(albumsRaw?.data)
    ? albumsRaw.data.map((a) =>
        normalizeDeezerAlbum({
          ...a,
          artist: a.artist?.name ? a.artist : { id: artist.id, name: artist.name },
        }),
      )
    : [];
  const related = Array.isArray(relatedRaw?.data) ? relatedRaw.data.map(normalizeDeezerArtist) : [];

  const found = (searchRaw.data || []).map(normalizeDeezerTrack);
  const belongs = (t) => t.artist_id === id || t.contributors.some((a) => a.id === id);
  // A name match alone is insufficient evidence of a guest appearance.
  const guests = found.filter((t) => !belongs(t)).slice(0, 5);
  const details = await Promise.all(guests.map((t) => getTrack(t.id).catch(() => null)));
  const confirmed = new Map(details.filter(Boolean).map((t) => [t.id, t]));
  const tracks = uniqueRecordings([
    ...topTracks,
    ...found.map((t) => confirmed.get(t.id) || t).filter(belongs),
  ]);
  if (tracks.length < 6 && albums.length) {
    const releases = await Promise.all(
      albums.slice(0, 4).map((a) => getAlbum(a.id).catch(() => null)),
    );
    return {
      artist,
      topTracks: uniqueRecordings([
        ...tracks,
        ...releases.flatMap((r) => r?.tracks || []).filter(belongs),
      ]),
      albums,
      related,
    };
  }
  return { artist, topTracks: tracks, albums, related };
}

function uniqueRecordings(tracks) {
  const seen = new Set();
  return tracks.filter((t) => {
    if (seen.has(t.id) || (t.isrc && seen.has(t.isrc))) return false;
    seen.add(t.id);
    if (t.isrc) seen.add(t.isrc);
    return true;
  });
}

export async function getAlbum(albumId) {
  const id = Number(albumId);
  if (!Number.isFinite(id) || id <= 0) {
    throw Object.assign(new Error('Invalid album id'), { status: 400 });
  }
  const raw = await fetchDeezer(`/album/${id}`);
  const album = normalizeDeezerAlbum(raw);
  const albumMeta = {
    id: raw.id,
    title: raw.title,
    cover_xl: raw.cover_xl,
    cover_big: raw.cover_big,
    cover_medium: raw.cover_medium,
  };
  const tracks = Array.isArray(raw?.tracks?.data)
    ? raw.tracks.data.map((t) =>
        normalizeDeezerTrack({
          ...t,
          album: { ...albumMeta, ...(t.album || {}) },
          contributors: t.contributors?.length
            ? t.contributors
            : raw.tracks.data.length === 1
              ? raw.contributors
              : undefined,
          artist: t.artist?.name ? t.artist : raw.artist,
        }),
      )
    : [];
  return { album, tracks };
}

export async function getTrack(deezerId) {
  const id = String(deezerId || '').replace(/^dz:/, '');
  const numId = Number(id);
  if (!Number.isFinite(numId) || numId <= 0) {
    throw Object.assign(new Error('Invalid track id'), { status: 400 });
  }
  const raw = await fetchDeezer(`/track/${numId}`);
  return normalizeDeezerTrack(raw);
}
