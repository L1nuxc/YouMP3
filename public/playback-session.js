// Persist metadata only. Stream URLs expire, and local paths belong to the active profile.
const text = (value, limit = 240) => (typeof value === 'string' ? value.slice(0, limit) : '');
const number = (value) => (Number.isFinite(value) && value > 0 ? value : 0);
const maxTracks = 250;
const maxBytes = 160 * 1024;

function metadata(track) {
  if (!track || typeof track.id !== 'string' || !track.id) return null;
  if (track.source === 'local') return { id: text(track.id, 100), source: 'local' };
  if (!/^(?:dz|ym|it):[0-9]{1,16}$/.test(track.id) || !track.title) return null;
  const isDz = track.id.startsWith('dz:');
  const isYm = track.id.startsWith('ym:');
  const rawId = Number(track.id.slice(3));
  const deezer_id = isDz ? rawId : 0;
  const source = isYm ? 'yandex' : isDz ? 'deezer' : 'itunes';
  const defaultUrl = isYm
    ? 'https://music.yandex.ru/track/' + rawId
    : isDz
      ? 'https://www.deezer.com/track/' + rawId
      : text(track.source_url, 500);
  return {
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
    cover_url:
      /^https:\/\/(?:[^/]*\.dzcdn\.net|avatars\.yandex\.net|is1-ssl\.mzstatic\.com)\//i.test(
        track.cover_url,
      )
        ? text(track.cover_url, 500)
        : '',
    source_url: defaultUrl,
    duration_sec: number(track.duration_sec),
    isrc: text(track.isrc, 32),
    is_explicit: !!track.is_explicit,
    job_id: text(track.job_id, 100) || null,
  };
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
