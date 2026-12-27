const LRCLIB_BASE = 'https://lrclib.net/api';
const USER_AGENT = 'YouMP3/1.2 (local desktop music player)';
const NOT_FOUND_TTL_MS = 24 * 60 * 60 * 1000;
const TIMEOUT_MS = 8000;

function pickBestSearchMatch(results, durationSec) {
  if (!Array.isArray(results) || !results.length) return null;
  const dur = Number(durationSec || 0);
  const scored = results
    .filter((item) => item && (item.syncedLyrics || item.plainLyrics || item.instrumental))
    .map((item) => {
      let score = 0;
      if (item.syncedLyrics) score += 50;
      else if (item.plainLyrics) score += 20;
      else if (item.instrumental) score += 10;

      const itemDur = Number(item.duration || 0);
      if (dur > 0 && itemDur > 0) {
        const diff = Math.abs(itemDur - dur);
        if (diff <= 4) score += 40;
        else if (diff <= 10) score += 15;
        else if (diff > 25) score -= 30;
      }
      return { item, score };
    })
    .sort((a, b) => b.score - a.score);

  return scored[0]?.item || null;
}

async function fetchLrcLibJson(url) {
  const res = await fetch(url, {
    headers: {
      'User-Agent': USER_AGENT,
      Accept: 'application/json',
    },
    signal: AbortSignal.timeout(TIMEOUT_MS),
  });
  if (res.status === 404) return null;
  if (!res.ok) {
    throw Object.assign(new Error(`LRCLib HTTP ${res.status}`), { status: 502 });
  }
  return res.json();
}

export async function getLyrics(db, track, { force = false } = {}) {
  const trackId = String(track?.id || '');
  if (!trackId) throw new Error('Track id is required');

  const existing = db.getLyrics(trackId);
  if (!force && existing) {
    if (existing.status !== 'not_found') {
      return existing;
    }
    if (Date.now() - existing.updated_at < NOT_FOUND_TTL_MS) {
      return existing;
    }
  }

  const trackName = String(track?.title || '').trim();
  const artistName = String(track?.artist || '').trim();
  const albumName = String(track?.album || '').trim();
  const durationSec = Math.round(Number(track?.duration_sec || 0));

  let match = null;
  if (trackName) {
    const params = new URLSearchParams({ track_name: trackName });
    if (artistName) params.set('artist_name', artistName);
    if (albumName) params.set('album_name', albumName);
    if (durationSec > 0) params.set('duration', String(durationSec));

    try {
      const direct = await fetchLrcLibJson(`${LRCLIB_BASE}/get?${params.toString()}`);
      if (direct && (direct.syncedLyrics || direct.plainLyrics || direct.instrumental)) {
        match = direct;
      }
    } catch {}

    if (!match) {
      const searchParams = new URLSearchParams({ track_name: trackName });
      if (artistName) searchParams.set('artist_name', artistName);
      try {
        const list = await fetchLrcLibJson(`${LRCLIB_BASE}/search?${searchParams.toString()}`);
        match = pickBestSearchMatch(list, durationSec);
      } catch {}
    }
  }

  const status = match?.instrumental
    ? 'instrumental'
    : match?.syncedLyrics
      ? 'synced'
      : match?.plainLyrics
        ? 'plain'
        : 'not_found';

  const savedOffset = db.getLyricsOffset?.(trackId);
  const saved = db.saveLyrics({
    track_id: trackId,
    synced_lrc: match?.syncedLyrics || null,
    plain_lyrics: match?.plainLyrics || null,
    instrumental: Boolean(match?.instrumental),
    status,
    offset_ms: savedOffset ? savedOffset.offset_ms : existing?.offset_ms || 0,
    source: 'lrclib',
    updated_at: Date.now(),
  });

  return {
    track_id: saved.track_id,
    synced_lrc: saved.synced_lrc,
    plain_lyrics: saved.plain_lyrics,
    instrumental: saved.instrumental,
    status: saved.status,
    offset_ms: saved.offset_ms,
    source: saved.source,
  };
}

export function updateLyricsOffset(db, trackId, offsetMs) {
  const num = Number(offsetMs);
  if (!Number.isFinite(num)) {
    throw Object.assign(new Error('Invalid offset_ms'), { status: 400 });
  }
  const rounded = Math.max(-60000, Math.min(60000, Math.round(num)));
  const updated = db.updateLyricsOffset(trackId, rounded);
  if (!updated) {
    return db.saveLyrics({
      track_id: trackId,
      synced_lrc: null,
      plain_lyrics: null,
      instrumental: false,
      status: 'not_found',
      offset_ms: rounded,
      source: 'lrclib',
      updated_at: Date.now(),
    });
  }
  return updated;
}
