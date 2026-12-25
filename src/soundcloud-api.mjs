const SC_HOME_URL = 'https://soundcloud.com';
const SC_API_BASE = 'https://api-v2.soundcloud.com';
const SC_UA =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
const CLIENT_ID_TTL_MS = 6 * 60 * 60 * 1000;

let cachedClientId = null;
let clientIdExpiresAt = 0;
let clientIdInFlight = null;

function isAllowedMediaHost(rawUrl) {
  try {
    const u = new URL(rawUrl);
    return (
      u.protocol === 'https:' &&
      !u.username &&
      !u.password &&
      !u.port &&
      /(^|\.)(sndcdn\.com|soundcloud\.cloud|soundcloud\.com)$/.test(u.hostname)
    );
  } catch {
    return false;
  }
}

export function invalidateSoundCloudClientId() {
  cachedClientId = null;
  clientIdExpiresAt = 0;
}

export async function getSoundCloudClientId(signal) {
  if (cachedClientId && Date.now() < clientIdExpiresAt) return cachedClientId;
  if (clientIdInFlight) return clientIdInFlight;

  clientIdInFlight = (async () => {
    const fetchSig = signal
      ? AbortSignal.any([signal, AbortSignal.timeout(5000)])
      : AbortSignal.timeout(5000);
    const homeRes = await fetch(SC_HOME_URL, {
      headers: { 'User-Agent': SC_UA, Accept: 'text/html' },
      signal: fetchSig,
    });
    if (!homeRes.ok) throw new Error(`SoundCloud home HTTP ${homeRes.status}`);
    const html = await homeRes.text();
    const scripts = [...html.matchAll(/https:\/\/a-v2\.sndcdn\.com\/assets\/[^"'\s]+\.js/g)].map(
      (m) => m[0],
    );

    // The client_id is almost always in one of the last few asset bundles.
    for (const scriptUrl of scripts.reverse().slice(0, 8)) {
      if (signal?.aborted) throw new Error('Aborted');
      try {
        const jsRes = await fetch(scriptUrl, {
          headers: { 'User-Agent': SC_UA },
          signal: signal
            ? AbortSignal.any([signal, AbortSignal.timeout(4000)])
            : AbortSignal.timeout(4000),
        });
        if (!jsRes.ok) continue;
        const js = await jsRes.text();
        const match = js.match(/client_id\s*:\s*["']([a-zA-Z0-9]{20,40})["']/);
        if (match) {
          cachedClientId = match[1];
          clientIdExpiresAt = Date.now() + CLIENT_ID_TTL_MS;
          return cachedClientId;
        }
      } catch {
        // Try next bundle
      }
    }
    throw new Error('Could not extract SoundCloud client_id');
  })().finally(() => {
    clientIdInFlight = null;
  });

  return clientIdInFlight;
}

async function fetchScApi(endpoint, params = {}, signal, retried = false) {
  const clientId = await getSoundCloudClientId(signal);
  const url = new URL(endpoint.startsWith('https://') ? endpoint : `${SC_API_BASE}${endpoint}`);
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null) url.searchParams.set(k, String(v));
  }
  url.searchParams.set('client_id', clientId);

  const fetchSig = signal
    ? AbortSignal.any([signal, AbortSignal.timeout(5000)])
    : AbortSignal.timeout(5000);
  const res = await fetch(url.href, {
    headers: { 'User-Agent': SC_UA, Accept: 'application/json' },
    signal: fetchSig,
  });

  if ((res.status === 401 || res.status === 403) && !retried) {
    invalidateSoundCloudClientId();
    return fetchScApi(endpoint, params, signal, true);
  }
  if (!res.ok) throw new Error(`SoundCloud API HTTP ${res.status}`);
  return res.json();
}

function pickTranscoding(item) {
  const list = (item?.media?.transcodings || []).filter(
    (t) => t?.url && !t.snipped && !/preview/i.test(t.preset || ''),
  );
  if (!list.length) return null;
  // Prefer direct progressive MP3 (instant seeking, no HLS assembly or ffmpeg remux),
  // then AAC HLS (fMP4, high quality), then any other non-snipped HLS.
  return (
    list.find(
      (t) =>
        t.format?.protocol === 'progressive' && String(t.format?.mime_type || '').includes('mpeg'),
    ) ||
    list.find((t) => t.format?.protocol === 'hls' && String(t.preset || '').startsWith('aac_')) ||
    list.find((t) => t.format?.protocol === 'progressive') ||
    null
  );
}

function normalizeScItem(item) {
  if (!item || !item.streamable || item.policy === 'BLOCK' || item.policy === 'SNIP') return null;
  const transcoding = pickTranscoding(item);
  if (!transcoding) return null;
  const pageUrl = String(item.permalink_url || '');
  if (!/^https:\/\/soundcloud\.com\//.test(pageUrl)) return null;
  return {
    id: String(item.id || ''),
    title: String(item.title || ''),
    artist: String(item.publisher_metadata?.artist || item.user?.username || ''),
    duration_sec: Math.round(Number(item.duration || 0) / 1000),
    page_url: pageUrl,
    transcoding,
  };
}

async function resolveTranscoding(item, signal) {
  const data = await fetchScApi(item.transcoding.url, {}, signal);
  const streamUrl = String(data?.url || '');
  if (!streamUrl || !isAllowedMediaHost(streamUrl)) {
    throw new Error('Invalid SoundCloud stream URL');
  }
  const isProgressive = item.transcoding.format?.protocol === 'progressive';
  const contentType = isProgressive ? 'audio/mpeg' : 'audio/mp4';
  return {
    provider: 'soundcloud',
    video_id: item.id,
    page_url: item.page_url,
    stream_url: streamUrl,
    content_type: contentType,
    duration_sec: item.duration_sec,
    byte_len: 0,
    expires_at: Math.floor(Date.now() / 1000) + 240,
    updated_at: Date.now(),
  };
}

export async function searchAndResolveSoundCloud(track, scoreCandidate, { query, signal } = {}) {
  const q = String(query || [track?.artist, track?.title].filter(Boolean).join(' ')).trim();
  if (!q) return null;

  const data = await fetchScApi('/search/tracks', { q: q.slice(0, 200), limit: 12 }, signal);
  const items = (data?.collection || []).map(normalizeScItem).filter(Boolean);
  if (!items.length) return null;

  const scored = items
    .map((item) => ({ ...item, score: scoreCandidate(item, track) }))
    .sort((a, b) => b.score - a.score);

  const trackDur = Number(track?.duration_sec || 0);
  const best =
    scored.find(
      (item) =>
        item.score >= 65 &&
        item.duration_sec > 0 &&
        (!trackDur || Math.abs(item.duration_sec - trackDur) <= 8),
    ) ||
    scored.find(
      (item) =>
        item.score >= 55 &&
        item.duration_sec > 0 &&
        (!trackDur || Math.abs(item.duration_sec - trackDur) <= 14),
    );

  if (!best) return null;
  const resolved = await resolveTranscoding(best, signal);
  return {
    track_id: track.id,
    ...resolved,
    score: best.score,
    pinned: false,
  };
}

export async function resolveSoundCloudPageUrl(
  pageUrl,
  { trackId = '', score = 100, pinned = false, signal } = {},
) {
  const item = await fetchScApi('/resolve', { url: pageUrl }, signal);
  const normalized = normalizeScItem(item);
  if (!normalized) throw new Error('SoundCloud track is not streamable');
  const resolved = await resolveTranscoding(normalized, signal);
  return {
    ...(trackId ? { track_id: trackId } : {}),
    ...resolved,
    score,
    pinned,
  };
}
