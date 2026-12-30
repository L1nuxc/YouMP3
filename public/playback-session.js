// Persist metadata only. Stream URLs expire, and local paths belong to the active profile.
const text = (value, limit = 240) => (typeof value === 'string' ? value.slice(0, limit) : '');
const number = (value) => (Number.isFinite(value) && value > 0 ? value : 0);
const maxTracks = 250;
const maxBytes = 160 * 1024;

const CATALOG_ID_RE = /^(?:(?:dz|ym|it|sc):[0-9]{1,16}|yt:[a-zA-Z0-9_-]{6,32})$/;
const ALLOWED_COVER_RE =
  /^https:\/\/(?:[^/]*\.dzcdn\.net|avatars\.yandex\.net|is1-ssl\.mzstatic\.com|i\.ytimg\.com|lh3\.googleusercontent\.com|i1\.sndcdn\.com)\//i;
const ALLOWED_SOURCE_URL_RE =
  /^https:\/\/(?:(?:www\.|music\.|m\.)?youtube\.com|youtu\.be|(?:www\.|m\.|on\.)?soundcloud\.com|music\.yandex\.(?:ru|com|kz|by|ua)|music\.apple\.com|(?:www\.)?deezer\.com)\//i;

function sourceFromId(id, declared) {
  if (id.startsWith('ym:')) return 'yandex';
  if (id.startsWith('dz:')) return 'deezer';
  if (id.startsWith('it:')) return 'itunes';
  if (id.startsWith('yt:')) return 'youtube';
  if (id.startsWith('sc:')) return 'soundcloud';
  return typeof declared === 'string' && declared.trim() ? declared.trim() : 'unknown';
}

function defaultSourceUrl(id, rawUrl) {
  const safeRaw = ALLOWED_SOURCE_URL_RE.test(rawUrl || '') ? text(rawUrl, 500) : '';
  if (safeRaw) return safeRaw;
  if (id.startsWith('ym:')) return 'https://music.yandex.ru/track/' + id.slice(3);
  if (id.startsWith('dz:')) return 'https://www.deezer.com/track/' + id.slice(3);
  if (id.startsWith('yt:')) return 'https://music.youtube.com/watch?v=' + id.slice(3);
  return '';
}

function metadata(track) {
  if (!track || typeof track.id !== 'string' || !track.id) return null;
  if (track.source === 'local') return { id: text(track.id, 100), source: 'local' };
  if (!CATALOG_ID_RE.test(track.id) || !track.title) return null;
  const isDz = track.id.startsWith('dz:');
  const deezer_id = isDz ? Number(track.id.slice(3)) : 0;
  const source = sourceFromId(track.id, track.source);
  const entry = {
    id: track.id,
    source,
    deezer_id,
    title: text(track.title),
    artist: text(track.artist),
    artist_id: number(track.artist_id),
    album: text(track.album),
    album_id: number(track.album_id),
    contributors: Array.isArray(track.contributors)
      ? track.contributors
          .slice(0, 24)
          .map((a) => ({ id: number(a?.id), name: text(a?.name, 120) }))
          .filter((a) => a.name)
      : [],
    cover_url: ALLOWED_COVER_RE.test(track.cover_url || '') ? text(track.cover_url, 500) : '',
    source_url: defaultSourceUrl(track.id, track.source_url),
    duration_sec: number(track.duration_sec),
    isrc: text(track.isrc, 32),
    is_explicit: !!track.is_explicit,
    job_id: text(track.job_id, 100) || null,
  };
  if (track.source_label) entry.source_label = text(track.source_label, 64);
  if (track.canonical_id) entry.canonical_id = text(track.canonical_id, 120);
  if (track.release_tier) entry.release_tier = text(track.release_tier, 32);
  if (track.uploader) entry.uploader = text(track.uploader, 120);
  if (track.version_tag) entry.version_tag = text(track.version_tag, 40);
  return entry;
}

export function serializePlayback(engine) {
  if (!engine.current || engine.context || engine.remote) return null;
  const encoder = new TextEncoder();
  const order = new Map(engine.originalOrder.map((track, i) => [track, i]));
  const tracks = [];
  let size = 0;
  let index = 0;
  const append = (i) => {
    const track = engine.queue[i];
    const fields = metadata(track);
    if (!fields) return false;
    const entry = { ...fields, rank: order.get(track) ?? i };
    const bytes = encoder.encode(JSON.stringify(entry)).length;
    if (size + bytes > maxBytes) return false;
    size += bytes;
    if (i < engine.index) {
      tracks.unshift(entry);
      index++;
    } else tracks.push(entry);
    return true;
  };
  if (!append(engine.index)) return null;
  // Prefer upcoming tracks while retaining nearby playback history for Previous.
  for (let offset = 1; offset < maxTracks && tracks.length < maxTracks; offset++) {
    if (engine.index + offset < engine.queue.length) append(engine.index + offset);
    if (tracks.length < maxTracks && offset <= 50 && engine.index >= offset)
      append(engine.index - offset);
  }
  return JSON.stringify({
    version: 1,
    tracks,
    index,
    position: number(engine.time),
    shuffle: engine.shuffle,
    repeat: engine.repeat,
  });
}

export function parsePlayback(raw, jobs, toTrack) {
  let data;
  try {
    data = JSON.parse(raw);
  } catch {
    return null;
  }
  if (
    data?.version !== 1 ||
    !Array.isArray(data.tracks) ||
    data.tracks.length > maxTracks ||
    !Number.isInteger(data.index) ||
    !data.tracks[data.index]
  )
    return null;
  const local = new Map(
    jobs.filter((j) => j.status === 'done' && !j.deletedAt && !j.missing).map((j) => [j.id, j]),
  );
  const queue = [];
  const ranks = new Map();
  let index = -1;
  let position = 0;
  for (const [i, entry] of data.tracks.entries()) {
    let track = metadata(entry);
    if (!track) continue;
    if (track.source === 'local') {
      if (!local.has(track.id)) continue;
      track = toTrack(local.get(track.id));
    } else if (!local.has(track.job_id)) track.job_id = null;
    if (i >= data.index && index === -1) {
      index = queue.length;
      if (i === data.index && number(data.position) < track.duration_sec - 0.3)
        position = number(data.position);
    }
    ranks.set(track, number(entry.rank));
    queue.push(track);
  }
  if (index < 0) return null;
  return {
    queue,
    index,
    position,
    shuffle: data.shuffle === true,
    repeat: ['one', 'all'].includes(data.repeat) ? data.repeat : 'off',
    originalOrder: [...queue].sort((a, b) => ranks.get(a) - ranks.get(b)),
  };
}
