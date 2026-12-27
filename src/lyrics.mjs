const LRCLIB_BASE = 'https://lrclib.net/api';
const GENIUS_API_BASE = 'https://api.genius.com';
const GENIUS_WEB_API_BASE = 'https://genius.com/api';
const USER_AGENT = 'YouMP3/1.0.4 (local desktop music player)';
const BROWSER_UA =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
const NOT_FOUND_TTL_MS = 24 * 60 * 60 * 1000;
const GENIUS_FOUND_TTL_MS = 30 * 24 * 60 * 60 * 1000;
const TIMEOUT_MS = 8000;

function decodeEntities(s) {
  return String(s || '')
    .replace(/&amp;/g, '&')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#x27;|&#39;|&apos;/g, "'")
    .replace(/&nbsp;/g, ' ');
}

export function parseGeniusLyricsHtml(html) {
  const raw = String(html || '');
  const containers = [];
  const cRe = /<div[^>]*data-lyrics-container=["']true["'][^>]*>([\s\S]*?)<\/div>/gi;
  let m;
  while ((m = cRe.exec(raw)) !== null) containers.push(m[1]);
  if (!containers.length && !raw.includes('<html') && raw.trim()) containers.push(raw);

  const lines = [];
  const linkRe =
    /<a[^>]*href=["'](?:\/|https:\/\/genius\.com\/)(\d+)\/[^"']*["'][^>]*>([\s\S]*?)<\/a>/gi;
  for (const block of containers) {
    let cursor = 0;
    const segments = [];
    let lm;
    linkRe.lastIndex = 0;
    while ((lm = linkRe.exec(block)) !== null) {
      if (lm.index > cursor) segments.push([null, block.slice(cursor, lm.index)]);
      segments.push([lm[1], lm[2]]);
      cursor = lm.index + lm[0].length;
    }
    if (cursor < block.length) segments.push([null, block.slice(cursor)]);

    let curText = '';
    let curRef = null;
    const flush = () => {
      const trimmed = curText.trim();
      const isHeader = /^\[[^\]]+\]$/.test(trimmed);
      lines.push({ text: trimmed, is_header: isHeader, referent_id: isHeader ? null : curRef });
      curText = '';
      curRef = null;
    };
    for (const [rid, chunk] of segments) {
      const clean = decodeEntities(chunk.replace(/<br\s*\/?>/gi, '\n').replace(/<[^>]+>/g, ''));
      const parts = clean.split('\n');
      parts.forEach((p, idx) => {
        if (idx > 0) flush();
        if (p) {
          curText += p;
          if (!curRef && rid && p.trim()) curRef = rid;
        }
      });
    }
    if (curText.trim()) flush();
  }
  while (lines.length && !lines[0].text) lines.shift();
  while (lines.length && !lines[lines.length - 1].text) lines.pop();
  return lines;
}

function normSimple(s) {
  return String(s || '')
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim();
}

function pickGeniusHit(hits, track) {
  const wt = normSimple(track?.title);
  const wa = normSimple(track?.artist);
  let best = null;
  let bestScore = 29;
  for (const h of hits || []) {
    const res = h?.result || h;
    const title = res?.title || '';
    const artist = res?.primary_artist?.name || res?.artist_names || '';
    if (!title || !res?.url) continue;
    const gt = normSimple(title);
    const ga = normSimple(artist);
    let score = 0;
    if (gt === wt) score += 60;
    else if (wt && (gt.includes(wt) || wt.includes(gt))) score += 35;
    if (wa) {
      if (ga === wa) score += 45;
      else if (ga.includes(wa) || wa.includes(ga)) score += 25;
    }
    if (/translation|перевод|romanized/i.test(title)) score -= 50;
    if (score > bestScore) {
      bestScore = score;
      best = res;
    }
  }
  return best;
}

function parseReferents(val) {
  const out = {};
  for (const item of val?.response?.referents || []) {
    const id = item?.id;
    const ann = item?.annotations?.[0];
    const body = String(ann?.body?.plain || '').trim();
    if (!id || !body) continue;
    out[String(id)] = {
      fragment: String(item.fragment || '').trim(),
      body,
      verified: Boolean(ann.verified),
      votes: Number(ann.votes_total || 0),
    };
  }
  return out;
}

function cacheEntryToJson(entry) {
  let lines = [];
  let annotations = {};
  try {
    lines = JSON.parse(entry.lines_json || '[]');
  } catch {}
  try {
    annotations = JSON.parse(entry.annotations_json || '{}');
  } catch {}
  return {
    track_id: entry.track_id,
    song_id: entry.song_id || 0,
    title: entry.title || '',
    artist: entry.artist || '',
    url: entry.url || '',
    about: entry.about || '',
    lines,
    annotations,
    status: entry.status || 'not_found',
    source: entry.source || 'genius',
  };
}

export async function getGenius(db, track, { apiToken = '', force = false } = {}) {
  const trackId = String(track?.id || '');
  if (!trackId) throw new Error('Track id is required');
  const now = Date.now();
  if (!force) {
    const cached = db?.getGeniusCache?.(trackId);
    if (cached && cached.status !== 'needs_webview') {
      const ttl = cached.status === 'found' ? GENIUS_FOUND_TTL_MS : NOT_FOUND_TTL_MS;
      if (now - cached.updated_at < ttl) return cacheEntryToJson(cached);
    }
  }
  const query = `${track?.artist || ''} ${track?.title || ''}`.trim();
  if (!query) {
    return {
      track_id: trackId,
      status: 'not_found',
      lines: [],
      annotations: {},
      about: '',
      source: 'genius',
    };
  }
  const token = String(apiToken || '').trim();
  let songId = 0;
  let songTitle = track.title || '';
  let songArtist = track.artist || '';
  let songUrl = '';
  let about = '';
  let annotations = {};
  let cfBlocked = false;

  try {
    const base = token ? GENIUS_API_BASE : GENIUS_WEB_API_BASE;
    const headers = token
      ? { Authorization: `Bearer ${token}`, 'User-Agent': USER_AGENT }
      : { 'User-Agent': BROWSER_UA, Accept: 'application/json' };
    const searchEp = token
      ? `${base}/search?q=${encodeURIComponent(query)}`
      : `${base}/search/multi?per_page=5&q=${encodeURIComponent(query)}`;
    const sr = await fetch(searchEp, { headers, signal: AbortSignal.timeout(7000) });
    if (sr.status === 403) cfBlocked = true;
    else if (sr.ok) {
      const sj = await sr.json();
      const hits = token
        ? sj?.response?.hits || []
        : (sj?.response?.sections || [])
            .filter((s) => s.type === 'top_hit' || s.type === 'song')
            .flatMap((s) => s.hits || []);
      const hit = pickGeniusHit(hits, track);
      if (hit) {
        songId = Number(hit.id || 0);
        songTitle = hit.title || songTitle;
        songArtist = hit.primary_artist?.name || songArtist;
        songUrl = hit.url || '';
      }
    }
    if (songId > 0) {
      const [songR, refR] = await Promise.all([
        fetch(`${base}/songs/${songId}?text_format=plain`, {
          headers,
          signal: AbortSignal.timeout(7000),
        }).catch(() => null),
        fetch(`${base}/referents?song_id=${songId}&text_format=plain&per_page=50`, {
          headers,
          signal: AbortSignal.timeout(7000),
        }).catch(() => null),
      ]);
      if (songR?.status === 403) cfBlocked = true;
      else if (songR?.ok) {
        const sv = await songR.json();
        about = String(sv?.response?.song?.description?.plain || '').trim();
        if (about === '?') about = '';
      }
      if (refR?.ok) annotations = parseReferents(await refR.json());
    }
  } catch {}

  let lines = [];
  if (songUrl) {
    try {
      const hr = await fetch(songUrl, {
        headers: { 'User-Agent': BROWSER_UA, Accept: 'text/html' },
        signal: AbortSignal.timeout(7000),
      });
      if (hr.status === 403) cfBlocked = true;
      else if (hr.ok) lines = parseGeniusLyricsHtml(await hr.text());
    } catch {}
  }

  if (!lines.length && cfBlocked) {
    return {
      track_id: trackId,
      song_id: songId,
      title: songTitle,
      artist: songArtist,
      url: songUrl,
      about,
      lines: [],
      annotations,
      search_query: query,
      status: 'needs_webview',
      source: token ? 'genius_api' : 'genius',
    };
  }

  const status = lines.length || about ? 'found' : 'not_found';
  const entry = {
    track_id: trackId,
    song_id: songId,
    title: songTitle,
    artist: songArtist,
    url: songUrl,
    about,
    lyrics_html: '',
    lines_json: JSON.stringify(lines),
    annotations_json: JSON.stringify(annotations),
    status,
    source: token ? 'genius_api' : 'genius',
    updated_at: now,
  };
  db?.saveGeniusCache?.(entry);
  return cacheEntryToJson(entry);
}

export function saveGeniusFromWebview(db, trackId, payload = {}) {
  const html = String(payload.lyrics_html || '');
  const lines =
    Array.isArray(payload.lines) && payload.lines.length
      ? payload.lines
      : html
        ? parseGeniusLyricsHtml(html)
        : [];
  const annotations =
    payload.annotations && typeof payload.annotations === 'object' ? payload.annotations : {};
  let about = String(payload.about || '').trim();
  if (about === '?') about = '';
  const entry = {
    track_id: String(trackId),
    song_id: Number(payload.song_id || 0),
    title: String(payload.title || ''),
    artist: String(payload.artist || ''),
    url: String(payload.url || ''),
    about,
    lyrics_html: '',
    lines_json: JSON.stringify(lines),
    annotations_json: JSON.stringify(annotations),
    status: lines.length || about ? 'found' : 'not_found',
    source: 'genius',
    updated_at: Date.now(),
  };
  db?.saveGeniusCache?.(entry);
  return cacheEntryToJson(entry);
}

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
