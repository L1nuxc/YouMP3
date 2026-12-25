import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, createWriteStream, mkdirSync } from 'node:fs';
import { rename, stat, unlink } from 'node:fs/promises';
import path from 'node:path';
import { Readable } from 'node:stream';
import { promisify } from 'node:util';
import { rangeHeader } from './media.mjs';
import { createAudioWorker } from './audio-worker.mjs';
import { soundCloudAudio, loadSoundCloudStart, streamSoundCloudStart } from './audio-stream.mjs';
import { searchArgs, normalizeResults } from './search.mjs';

const execFileAsync = promisify(execFile);

const YTMUSIC_SEARCH_URL = 'https://music.youtube.com/youtubei/v1/search?prettyPrint=false';
const YT_IOS_PLAYER_URL = 'https://www.youtube.com/youtubei/v1/player?prettyPrint=false';
const IOS_USER_AGENT =
  'com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)';
const WEB_USER_AGENT =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

const MAX_CACHE_FILE_BYTES = 80 * 1024 * 1024;
const UNWANTED_KEYWORDS = [
  'live',
  'cover',
  'remix',
  'slowed',
  'sped up',
  'nightcore',
  '8d',
  'karaoke',
  'instrumental',
  'concert',
  'tutorial',
  'reaction',
];

function normalizeForMatch(str) {
  return String(str || '')
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^\p{L}\p{N}\s]+/gu, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

function tokenize(str) {
  const norm = normalizeForMatch(str);
  return norm ? norm.split(' ') : [];
}

function hasKeyword(lowerText, keyword) {
  if (!lowerText) return false;
  const escaped = keyword.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\s+/g, '\\s+');
  return new RegExp(`(?:^|[^\\p{L}\\p{N}])${escaped}(?:$|[^\\p{L}\\p{N}])`, 'iu').test(lowerText);
}

export function scoreCandidate(candidate, track) {
  const candTitleRaw = String(candidate?.title || '');
  const candArtistRaw = String(candidate?.artist || '');
  const trackTitleRaw = String(track?.title || '');
  const trackArtistRaw = String(track?.artist || '');

  const candTitleNorm = normalizeForMatch(candTitleRaw);
  const trackTitleNorm = normalizeForMatch(trackTitleRaw);
  const candArtistNorm = normalizeForMatch(candArtistRaw);
  const trackArtistNorm = normalizeForMatch(trackArtistRaw);

  let score = 0;

  if (trackTitleNorm && candTitleNorm) {
    if (candTitleNorm === trackTitleNorm) {
      score += 50;
    } else if (candTitleNorm.includes(trackTitleNorm) || trackTitleNorm.includes(candTitleNorm)) {
      score += 30;
    } else {
      const tTokens = tokenize(trackTitleNorm);
      const cTokens = new Set(tokenize(candTitleNorm));
      let hits = 0;
      for (const t of tTokens) if (cTokens.has(t)) hits++;
      if (tTokens.length) score += Math.round((hits / tTokens.length) * 35);
    }
  }

  // A similar duration and the right artist alone can otherwise outweigh a wrong title.
  if (trackTitleNorm && !score) return 0;

  if (trackArtistNorm) {
    const combinedCand = `${candArtistNorm} ${candTitleNorm}`.trim();
    if (
      candArtistNorm &&
      (candArtistNorm === trackArtistNorm ||
        candArtistNorm.includes(trackArtistNorm) ||
        trackArtistNorm.includes(candArtistNorm))
    ) {
      score += 35;
    } else if (combinedCand.includes(trackArtistNorm)) {
      score += 22;
    } else {
      const aTokens = tokenize(trackArtistNorm);
      const cTokens = new Set(tokenize(combinedCand));
      let hits = 0;
      for (const t of aTokens) if (cTokens.has(t)) hits++;
      if (hits > 0 && aTokens.length) {
        score += Math.round((hits / aTokens.length) * 20);
      } else {
        score -= 20;
      }
    }
  }

  const trackDur = Number(track?.duration_sec || 0);
  const candDur = Number(candidate?.duration_sec || 0);
  if (trackDur > 0 && candDur > 0) {
    const diff = Math.abs(candDur - trackDur);
    if (diff <= 2) score += 40;
    else if (diff <= 5) score += 25;
    else if (diff <= 10) score += 10;
    else if (diff > 25) score -= 40;
  }

  const trackCombinedLower = `${trackTitleRaw} ${trackArtistRaw}`.toLowerCase();
  const candCombinedLower = `${candTitleRaw} ${candArtistRaw}`.toLowerCase();
  for (const kw of UNWANTED_KEYWORDS) {
    if (hasKeyword(candCombinedLower, kw) && !hasKeyword(trackCombinedLower, kw)) {
      score -= 45;
    }
  }

  if (/\s-\s*topic$/i.test(candArtistRaw) || /\bofficial\s+audio\b/i.test(candCombinedLower)) {
    score += 15;
  } else if (/\bofficial\b/i.test(candCombinedLower)) {
    score += 6;
  }

  return Math.round(score);
}

function parseDurationSec(str) {
  const m = String(str || '')
    .trim()
    .match(/^(?:(\d+):)?(\d{1,2}):(\d{2})$/);
  if (!m) return 0;
  return Number(m[1] || 0) * 3600 + Number(m[2]) * 60 + Number(m[3]);
}

function collectNodes(root, key, out = []) {
  if (!root || typeof root !== 'object') return out;
  if (Array.isArray(root)) {
    for (const item of root) collectNodes(item, key, out);
    return out;
  }
  if (Object.hasOwn(root, key) && root[key] && typeof root[key] === 'object') {
    out.push(root[key]);
  }
  for (const v of Object.values(root)) {
    if (v && typeof v === 'object') collectNodes(v, key, out);
  }
  return out;
}

function extractRunsText(col) {
  const runs = col?.musicResponsiveListItemFlexColumnRenderer?.text?.runs;
  if (!Array.isArray(runs)) return '';
  return runs
    .map((r) => r?.text || '')
    .join('')
    .trim();
}

function parseYtMusicItem(renderer) {
  const videoId =
    renderer?.playlistItemData?.videoId ||
    renderer?.overlay?.musicItemThumbnailOverlayRenderer?.content?.musicPlayButtonRenderer
      ?.playNavigationEndpoint?.watchEndpoint?.videoId ||
    renderer?.flexColumns?.[0]?.musicResponsiveListItemFlexColumnRenderer?.text?.runs?.[0]
      ?.navigationEndpoint?.watchEndpoint?.videoId ||
    '';

  if (!videoId || !/^[\w-]{11}$/.test(videoId)) return null;

  const title = extractRunsText(renderer?.flexColumns?.[0]);
  const metaRuns =
    renderer?.flexColumns?.[1]?.musicResponsiveListItemFlexColumnRenderer?.text?.runs;
  let artist = '';
  let duration_sec = 0;

  if (Array.isArray(metaRuns)) {
    const artistRuns = [];
    let pastFirstBullet = false;
    for (const run of metaRuns) {
      const text = String(run?.text || '');
      const pageType =
        run?.navigationEndpoint?.browseEndpoint?.browseEndpointContextSupportedConfigs
          ?.browseEndpointContextMusicConfig?.pageType;
      if (pageType === 'MUSIC_PAGE_TYPE_ARTIST') {
        if (text.trim()) artistRuns.push(text.trim());
      } else if (/^(?:\d+:)?\d{1,2}:\d{2}$/.test(text.trim())) {
        duration_sec = parseDurationSec(text);
      } else if (!pastFirstBullet) {
        if (text.includes('•')) {
          pastFirstBullet = true;
        } else if (
          text.trim() &&
          !/^(?:song|video|песня|видео)$/i.test(text.trim()) &&
          !artistRuns.length
        ) {
          artistRuns.push(text.trim());
        }
      }
    }
    if (artistRuns.length) {
      artist = artistRuns.join(', ');
    } else {
      const joined = metaRuns.map((r) => r?.text || '').join('');
      const parts = joined
        .split('•')
        .map((p) => p.trim())
        .filter(Boolean);
      for (const p of parts) {
        if (/^(?:\d+:)?\d{1,2}:\d{2}$/.test(p)) {
          if (!duration_sec) duration_sec = parseDurationSec(p);
        } else if (!artist && !/^(?:song|video|песня|видео)$/i.test(p)) {
          artist = p;
        }
      }
    }
  }

  const thumbs = renderer?.thumbnail?.musicThumbnailRenderer?.thumbnail?.thumbnails;
  const thumbnail =
    Array.isArray(thumbs) && thumbs.length ? thumbs[thumbs.length - 1].url || '' : '';

  return { videoId, title, artist, duration_sec, thumbnail };
}

function fallbackExtractCandidates(data) {
  const seen = new Set();
  const results = [];
  const watchNodes = collectNodes(data, 'watchEndpoint');
  for (const w of watchNodes) {
    const videoId = w?.videoId;
    if (!videoId || !/^[\w-]{11}$/.test(videoId) || seen.has(videoId)) continue;
    seen.add(videoId);
    results.push({
      videoId,
      title: '',
      artist: '',
      duration_sec: 0,
      thumbnail: `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`,
    });
    if (results.length >= 10) break;
  }
  return results;
}

export async function searchYtMusic(query) {
  const q = String(query || '').trim();
  if (!q) return [];

  const res = await fetch(YTMUSIC_SEARCH_URL, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'User-Agent': WEB_USER_AGENT,
      Origin: 'https://music.youtube.com',
      Referer: 'https://music.youtube.com/',
    },
    body: JSON.stringify({
      context: {
        client: {
          clientName: 'WEB_REMIX',
          clientVersion: '1.20250101.01.00',
          hl: 'en',
          gl: 'US',
        },
      },
      query: q,
      params: 'EgWKAQIIAWoMEAMQBBAJEAoQBRAV',
    }),
    signal: AbortSignal.timeout(8000),
  });

  if (!res.ok) {
    throw new Error(`YT Music search HTTP ${res.status}`);
  }

  const data = await res.json();
  const renderers = collectNodes(data, 'musicResponsiveListItemRenderer');
  const seen = new Set();
  const items = [];

  for (const r of renderers) {
    const parsed = parseYtMusicItem(r);
    if (!parsed || seen.has(parsed.videoId)) continue;
    seen.add(parsed.videoId);
    items.push(parsed);
  }

  if (!items.length) {
    return fallbackExtractCandidates(data);
  }
  return items;
}

function parseExpireFromUrl(streamUrl) {
  try {
    const exp = Number(new URL(streamUrl).searchParams.get('expire') || 0);
    if (Number.isFinite(exp) && exp > 0) return exp;
  } catch {}
  return Math.floor(Date.now() / 1000) + 5 * 3600;
}

export async function resolveIosStream(videoId) {
  const res = await fetch(YT_IOS_PLAYER_URL, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'User-Agent': IOS_USER_AGENT,
      'X-YouTube-Client-Name': '5',
      'X-YouTube-Client-Version': '20.10.4',
    },
    body: JSON.stringify({
      videoId,
      context: {
        client: {
          clientName: 'IOS',
          clientVersion: '20.10.4',
          deviceMake: 'Apple',
          deviceModel: 'iPhone16,2',
          osName: 'iPhone',
          osVersion: '18.3.2.22D82',
          hl: 'en',
          gl: 'US',
        },
      },
    }),
    signal: AbortSignal.timeout(8000),
  });

  if (!res.ok) {
    throw new Error(`YouTube IOS player HTTP ${res.status}`);
  }

  const data = await res.json();
  if (data?.playabilityStatus?.status !== 'OK') {
    throw new Error(data?.playabilityStatus?.reason || 'YouTube stream unavailable');
  }

  const formats = (data?.streamingData?.adaptiveFormats || []).filter(
    (f) => typeof f?.mimeType === 'string' && f.mimeType.startsWith('audio/') && f.url,
  );
  if (!formats.length) {
    throw new Error('No audio adaptiveFormats returned');
  }

  formats.sort((a, b) => {
    const aPref = a.mimeType.startsWith('audio/webm') || a.mimeType.startsWith('audio/mp4') ? 1 : 0;
    const bPref = b.mimeType.startsWith('audio/webm') || b.mimeType.startsWith('audio/mp4') ? 1 : 0;
    if (aPref !== bPref) return bPref - aPref;
    return Number(b.bitrate || 0) - Number(a.bitrate || 0);
  });

  const best = formats[0];
  const contentType = best.mimeType.split(';')[0].trim();
  return {
    stream_url: best.url,
    content_type: contentType,
    byte_len: Number(best.contentLength || 0),
    duration_sec: best.approxDurationMs ? Number(best.approxDurationMs) / 1000 : 0,
    expires_at: parseExpireFromUrl(best.url),
  };
}

function mimeForExt(ext) {
  switch (String(ext || '').toLowerCase()) {
    case 'webm':
    case 'opus':
      return 'audio/webm';
    case 'm4a':
    case 'mp4':
    case 'aac':
      return 'audio/mp4';
    case 'mp3':
      return 'audio/mpeg';
    case 'ogg':
      return 'audio/ogg';
    default:
      return 'audio/mp4';
  }
}

function extForMime(contentType) {
  const mime = String(contentType || '').toLowerCase();
  if (mime.includes('webm')) return '.webm';
  if (mime.includes('mpeg') || mime.includes('mp3')) return '.mp3';
  if (mime.includes('ogg')) return '.ogg';
  if (mime.includes('flac')) return '.flac';
  if (mime.includes('wav')) return '.wav';
  return '.m4a';
}

function parseTotalFromContentRange(headerVal) {
  const m = /bytes\s+\d+-\d+\/(\d+)/i.exec(headerVal || '');
  return m ? Number(m[1]) : 0;
}

function isFullContentRange(headerVal) {
  const m = /bytes\s+(\d+)-(\d+)\/(\d+)/i.exec(headerVal || '');
  if (!m) return false;
  return Number(m[1]) === 0 && Number(m[2]) + 1 === Number(m[3]);
}

export function createAudioResolver({
  db,
  cacheDir,
  ytdlp,
  nodeBin,
  ffmpeg = process.env.FFMPEG_PATH || 'ffmpeg',
  budgetBytes = 2 * 1024 * 1024 * 1024,
}) {
  function ensureCacheDir() {
    mkdirSync(cacheDir, { recursive: true });
  }

  const inFlightResolves = new Map();
  const inFlightCache = new Set();
  const pendingMp4 = new Map();
  const worker = createAudioWorker(ytdlp, scoreCandidate);
  // Keep the initialization and one bounded segment per track in memory.
  const starts = new Map();
  let stopped = false;
  function discardStart(id, consumed = false) {
    const entry = starts.get(id);
    if (!entry) return;
    clearTimeout(entry.timer);
    if (!consumed) entry.controller.abort();
    starts.delete(id);
  }
  function prepareStart(track, foreground = false) {
    const existing = starts.get(track.id);
    if (existing) {
      if (foreground && !existing.failed) existing.foreground = true;
      starts.delete(track.id);
      starts.set(track.id, existing);
      return existing.promise;
    }
    const mapping = db.getMapping(track.id);
    if (stopped || !ytdlp || track.source !== 'deezer' || mapping?.pinned || !track.title) return;
    if (starts.size >= 6) {
      const oldest = [...starts.keys()].find((id) => !starts.get(id).foreground);
      if (!oldest) return;
      discardStart(oldest);
    }
    const controller = new AbortController();
    const entry = { controller, foreground };
    entry.timer = setTimeout(() => discardStart(track.id), 60000);
    entry.timer.unref();
    starts.set(track.id, entry);
    entry.promise = (async () => {
      const candidate =
        mapping?.provider === 'soundcloud' &&
        mapping.expires_at > Date.now() / 1000 + 75 &&
        mapping.content_type === 'audio/mp4'
          ? mapping
          : await worker.lookup(track);
      if (!candidate || controller.signal.aborted) return null;
      const start = await loadSoundCloudStart(candidate, controller.signal);
      if (start instanceof Response) {
        await start.body?.cancel();
        return null;
      }
      if (controller.signal.aborted) return null;
      return { mapping: candidate, start };
    })()
      .catch(() => null)
      .then((value) => {
        // A click immediately following unsuccessful prefetch should fall through
        // to the other provider instead of repeating the same search.
        if (!value && starts.get(track.id) === entry) {
          clearTimeout(entry.timer);
          entry.foreground = false;
          entry.failed = true;
          entry.timer = setTimeout(() => discardStart(track.id), 8000);
          entry.timer.unref();
        }
        return value;
      });
    return entry.promise;
  }
  function close() {
    stopped = true;
    for (const id of starts.keys()) discardStart(id);
    worker.close();
  }

  function buildSearchQuery(track) {
    const artist = String(track?.artist || '').trim();
    const title = String(track?.title || '').trim();
    return [artist, title].filter(Boolean).join(' ').trim();
  }

  function isSoundCloudTrack(track) {
    return (
      track?.source === 'soundcloud' ||
      String(track?.source_url || '')
        .toLowerCase()
        .includes('soundcloud.com')
    );
  }

  async function resolveWithYtDlp(
    target,
    { provider = 'youtube', score = 0, pinned = false, matchTrack } = {},
  ) {
    if (!ytdlp) throw new Error('yt-dlp binary path is not configured');
    const args = [
      '--ignore-config',
      '--no-warnings',
      '--skip-download',
      '--no-playlist',
      '--socket-timeout',
      '8',
      '--js-runtimes',
      nodeBin ? 'node:' + nodeBin : 'node',
      '-f',
      provider === 'soundcloud'
        ? 'bestaudio[protocol=https]/bestaudio[protocol=m3u8_native][container=m4a_dash]'
        : 'bestaudio[protocol=https]',
      '--retries',
      '1',
      '--extractor-retries',
      '1',
      ...(provider === 'soundcloud' && process.env.YOUMP3_SEARCH_PLUGINS
        ? ['--plugin-dirs', process.env.YOUMP3_SEARCH_PLUGINS]
        : []),
      '--dump-single-json',
      '--',
      target,
    ];
    const { stdout } = await execFileAsync(ytdlp, args, {
      timeout: 20000,
      maxBuffer: 16 * 1024 * 1024,
      windowsHide: true,
    });
    const raw = JSON.parse(stdout);
    const info = Array.isArray(raw?.entries) ? raw.entries[0] : raw;
    if (matchTrack) {
      const match = {
        title: info?.title,
        artist: info?.artist || info?.uploader,
        duration_sec: Number(info?.duration),
      };
      score = scoreCandidate(match, matchTrack);
      if (
        score < 65 ||
        !match.duration_sec ||
        (matchTrack.duration_sec && Math.abs(match.duration_sec - matchTrack.duration_sec) > 8)
      )
        throw new Error('Не найдена подходящая версия трека');
    }
    const streamUrl = info?.url || info?.requested_formats?.[0]?.url || '';
    if (/preview/i.test(info?.format_id || '')) throw new Error('Only a preview is available');
    if (!streamUrl) throw new Error('yt-dlp returned no stream URL');
    const videoId = String(info?.id || '');
    const pageUrl =
      info?.webpage_url ||
      (provider === 'youtube' && videoId ? `https://www.youtube.com/watch?v=${videoId}` : target);
    const contentType = mimeForExt(info?.ext);
    const byteLen = Number(info?.filesize || info?.filesize_approx || 0);
    const durationSec = Number(info?.duration || 0);
    return {
      provider: info?.extractor_key?.toLowerCase().includes('soundcloud') ? 'soundcloud' : provider,
      video_id: videoId,
      page_url: pageUrl,
      stream_url: streamUrl,
      content_type: contentType,
      byte_len: byteLen,
      duration_sec: durationSec,
      score,
      pinned,
      expires_at:
        provider === 'soundcloud'
          ? Math.floor(Date.now() / 1000) + 240
          : parseExpireFromUrl(streamUrl),
      updated_at: Date.now(),
    };
  }

  async function soundCloudFallback(track) {
    const key = 'sc:' + track.id;
    if (inFlightResolves.has(key)) return inFlightResolves.get(key);
    const pending = (async () => {
      const query = buildSearchQuery(track);
      // Resolve the strongest hit in one extractor run for the common case.
      try {
        const audio = await resolveWithYtDlp('scsearch1:' + query, {
          provider: 'soundcloud',
          matchTrack: track,
        });
        const current = db.getMapping(track.id);
        if (current?.pinned) return current;
        return db.saveMapping({ track_id: track.id, ...audio });
      } catch {
        /* Rank alternatives when the first hit is a preview or a different version. */
      }
      const { stdout } = await execFileAsync(
        ytdlp,
        searchArgs({ service: 'soundcloud', query, page: 1 }),
        {
          timeout: 15000,
          maxBuffer: 8 * 1024 * 1024,
          windowsHide: true,
        },
      );
      const candidates = normalizeResults(JSON.parse(stdout), 'soundcloud')
        .map((item) => ({ ...item, duration_sec: item.duration }))
        .map((item) => ({ ...item, score: scoreCandidate(item, track) }))
        .filter(
          (item) =>
            item.score >= 55 &&
            item.duration > 0 &&
            (!track.duration_sec || Math.abs(item.duration - track.duration_sec) <= 8),
        )
        .sort((a, b) => b.score - a.score);
      for (const candidate of candidates.slice(0, 2)) {
        try {
          const audio = await resolveWithYtDlp(candidate.url, {
            provider: 'soundcloud',
            score: candidate.score,
          });
          if (Math.abs(audio.duration_sec - candidate.duration) > 4) continue;
          const current = db.getMapping(track.id);
          if (current?.pinned) return current;
          return db.saveMapping({ track_id: track.id, ...audio });
        } catch {
          /* Try the next full-length match. */
        }
      }
      throw new Error('Не найдена полная версия трека');
    })().finally(() => inFlightResolves.delete(key));
    inFlightResolves.set(key, pending);
    return pending;
  }

  async function resolveUncached(track, existingPinned = null) {
    const sc = isSoundCloudTrack(track);
    if (existingPinned?.page_url) {
      if (existingPinned.provider === 'youtube' && existingPinned.video_id) {
        try {
          const ios = await resolveIosStream(existingPinned.video_id);
          return db.saveMapping({
            track_id: track.id,
            provider: 'youtube',
            video_id: existingPinned.video_id,
            page_url: existingPinned.page_url,
            ...ios,
            score: existingPinned.score || 100,
            pinned: true,
            updated_at: Date.now(),
          });
        } catch {
          const ytdlpRes = await resolveWithYtDlp(existingPinned.page_url, {
            provider: 'youtube',
            score: existingPinned.score || 100,
            pinned: true,
          });
          return db.saveMapping({ track_id: track.id, ...ytdlpRes });
        }
      }
      const ytdlpRes = await resolveWithYtDlp(existingPinned.page_url, {
        provider: existingPinned.provider || (sc ? 'soundcloud' : 'youtube'),
        score: existingPinned.score || 100,
        pinned: true,
      });
      return db.saveMapping({ track_id: track.id, ...ytdlpRes });
    }

    if (sc && track.source_url) {
      const ytdlpRes = await resolveWithYtDlp(track.source_url, {
        provider: 'soundcloud',
        score: 100,
      });
      return db.saveMapping({ track_id: track.id, ...ytdlpRes });
    }

    const query = buildSearchQuery(track);
    if (!query) {
      if (track.source_url) {
        const ytdlpRes = await resolveWithYtDlp(track.source_url, { provider: 'youtube' });
        return db.saveMapping({ track_id: track.id, ...ytdlpRes });
      }
      throw new Error('Cannot resolve track without title/artist or source_url');
    }

    let bestCandidate = null;
    try {
      const candidates = await searchYtMusic(query);
      if (candidates.length) {
        const scored = candidates
          .map((c) => ({ ...c, score: scoreCandidate(c, track) }))
          .sort((a, b) => b.score - a.score);
        bestCandidate = scored[0];
      }
    } catch {}

    if (bestCandidate?.videoId) {
      const pageUrl = `https://www.youtube.com/watch?v=${bestCandidate.videoId}`;
      try {
        const ios = await resolveIosStream(bestCandidate.videoId);
        return db.saveMapping({
          track_id: track.id,
          provider: 'youtube',
          video_id: bestCandidate.videoId,
          page_url: pageUrl,
          ...ios,
          duration_sec: ios.duration_sec || bestCandidate.duration_sec || track.duration_sec || 0,
          score: bestCandidate.score,
          pinned: false,
          updated_at: Date.now(),
        });
      } catch {
        const ytdlpRes = await resolveWithYtDlp(pageUrl, {
          provider: 'youtube',
          score: bestCandidate.score,
        });
        return db.saveMapping({ track_id: track.id, ...ytdlpRes });
      }
    }

    const ytdlpRes = await resolveWithYtDlp(`ytsearch1:${query}`, { provider: 'youtube' });
    return db.saveMapping({ track_id: track.id, ...ytdlpRes });
  }

  async function resolveTrack(track, { refresh = false } = {}) {
    const nowSec = Math.floor(Date.now() / 1000);
    const existing = db.getMapping(track.id);
    if (!refresh && existing?.stream_url && existing.expires_at > nowSec + 30) {
      return existing;
    }

    const key = `${track.id}:${refresh ? 'r' : 'n'}`;
    let pending = inFlightResolves.get(key);
    if (!pending) {
      const pinned = existing?.pinned ? existing : null;
      pending = resolveUncached(track, pinned).finally(() => {
        inFlightResolves.delete(key);
      });
      inFlightResolves.set(key, pending);
    }
    return pending;
  }

  async function listCandidates(track) {
    const query = buildSearchQuery(track);
    if (!query) return [];
    const candidates = await searchYtMusic(query);
    return candidates
      .map((c) => ({
        videoId: c.videoId,
        title: c.title,
        artist: c.artist,
        duration_sec: c.duration_sec,
        thumbnail: c.thumbnail,
        score: scoreCandidate(c, track),
        page_url: `https://www.youtube.com/watch?v=${c.videoId}`,
        provider: 'youtube',
      }))
      .sort((a, b) => b.score - a.score)
      .slice(0, 6);
  }

  async function removeDiskCacheForTrack(trackId) {
    const cached = db.getAudioCache(trackId);
    if (cached) {
      await unlink(path.join(cacheDir, cached.file_name)).catch(() => {});
      db.deleteAudioCache(trackId);
    }
  }

  async function setOverride(track, candidate) {
    // A failed alternative must leave the playable version available offline.
    async function commit(mapping) {
      db.upsertTrack(track);
      const saved = db.saveMapping(mapping);
      discardStart(track.id);
      await removeDiskCacheForTrack(track.id);
      return saved;
    }

    const provider = candidate.provider || 'youtube';
    const videoId = candidate.videoId || candidate.video_id || '';
    const pageUrl =
      candidate.page_url ||
      (videoId ? `https://www.youtube.com/watch?v=${videoId}` : track.source_url || '');
    if (!pageUrl) throw new Error('Candidate page_url or videoId is required');

    if (provider === 'youtube' && videoId) {
      try {
        const ios = await resolveIosStream(videoId);
        return commit({
          track_id: track.id,
          provider: 'youtube',
          video_id: videoId,
          page_url: pageUrl,
          ...ios,
          duration_sec: ios.duration_sec || candidate.duration_sec || track.duration_sec || 0,
          score: Number(candidate.score || 100),
          pinned: true,
          updated_at: Date.now(),
        });
      } catch {}
    }

    const ytdlpRes = await resolveWithYtDlp(pageUrl, {
      provider,
      score: Number(candidate.score || 100),
      pinned: true,
    });
    return commit({
      track_id: track.id,
      ...ytdlpRes,
      video_id: videoId || ytdlpRes.video_id,
      pinned: true,
    });
  }

  function prepareTracks(tracks) {
    if (!Array.isArray(tracks) || !tracks.length) return;
    const batch = tracks.filter((t) => t && (t.id || t.deezer_id)).slice(0, 5);
    if (!batch.length) return;
    try {
      db.upsertTracks(batch);
    } catch {}

    for (const t of batch) {
      const normalized = t.id ? t : { ...t, id: 'dz:' + t.deezer_id };
      if (db.getAudioCache(normalized.id)) continue;
      if (normalized.source === 'deezer' && !db.getMapping(normalized.id)?.pinned && ytdlp) {
        prepareStart(normalized);
      } else {
        void resolveTrack(normalized).catch(() => {});
      }
    }
  }

  async function evictIfNeeded() {
    let stats = db.audioCacheStats();
    if (stats.bytes <= budgetBytes) return;
    const candidates = db.listAudioCacheLRU();
    for (const row of candidates) {
      if (stats.bytes <= budgetBytes) break;
      await unlink(path.join(cacheDir, row.file_name)).catch(() => {});
      db.deleteAudioCache(row.track_id);
      stats.bytes = Math.max(0, stats.bytes - Number(row.byte_len || 0));
    }
  }

  async function commitCacheFile(track, partPath, fileName, contentType, byteLen) {
    const finalPath = path.join(cacheDir, fileName);
    await rename(partPath, finalPath);
    db.saveAudioCache({
      track_id: track.id,
      file_name: fileName,
      content_type: contentType,
      byte_len: byteLen,
      duration_sec: Number(track.duration_sec || 0),
      last_accessed_at: Date.now(),
      pinned: false,
    });
    await evictIfNeeded();
  }

  function cacheFileNameFor(trackId, contentType) {
    const hash = createHash('sha1').update(String(trackId)).digest('hex');
    return hash + extForMime(contentType);
  }

  async function downloadToCache(track, mapping) {
    if (!mapping?.stream_url || inFlightCache.has(track.id)) return;
    if (mapping.byte_len > MAX_CACHE_FILE_BYTES) return;
    inFlightCache.add(track.id);
    const contentType = mapping.content_type || 'audio/mp4';
    const fileName = cacheFileNameFor(track.id, contentType);
    const partPath = path.join(cacheDir, `${fileName}.${Date.now()}.part`);
    try {
      const upstream = await fetch(mapping.stream_url, {
        headers: mapping.provider === 'youtube' ? { 'User-Agent': IOS_USER_AGENT } : {},
        signal: AbortSignal.timeout(60000),
      });
      if (!upstream.ok || !upstream.body) return;
      const actualType = upstream.headers.get('content-type')?.split(';')[0].trim() || contentType;
      const actualName = cacheFileNameFor(track.id, actualType);
      const expectedLen = Number(upstream.headers.get('content-length') || mapping.byte_len || 0);
      if (expectedLen > MAX_CACHE_FILE_BYTES) return;

      ensureCacheDir();
      const ws = createWriteStream(partPath);
      let written = 0;
      const reader = upstream.body.getReader();
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          written += value.byteLength;
          if (written > MAX_CACHE_FILE_BYTES) {
            throw new Error('Cache file size limit exceeded');
          }
          if (!ws.write(value)) {
            await new Promise((resolve) => ws.once('drain', resolve));
          }
        }
        await new Promise((resolve, reject) => {
          ws.end((err) => (err ? reject(err) : resolve()));
        });
      } catch (err) {
        ws.destroy();
        await unlink(partPath).catch(() => {});
        throw err;
      }

      if (written > 0 && (!expectedLen || written === expectedLen)) {
        await commitCacheFile(track, partPath, actualName, actualType, written);
      } else {
        await unlink(partPath).catch(() => {});
      }
    } catch {
      await unlink(partPath).catch(() => {});
    } finally {
      inFlightCache.delete(track.id);
    }
  }

  async function serveDiskCache(req, res, cached) {
    const filePath = path.join(cacheDir, cached.file_name);
    let st;
    try {
      st = await stat(filePath);
    } catch {
      db.deleteAudioCache(cached.track_id);
      return false;
    }

    db.touchAudioCache(cached.track_id);

    let range = null;
    if (req.headers.range) {
      range = rangeHeader(req.headers.range, st.size);
      if (!range) {
        res.writeHead(416, { 'Content-Range': 'bytes */' + st.size });
        res.end();
        return true;
      }
    }

    res.writeHead(range ? 206 : 200, {
      'Content-Type': cached.content_type || 'audio/mp4',
      'Accept-Ranges': 'bytes',
      'Content-Length': range ? range.end - range.start + 1 : st.size,
      ...(range ? { 'Content-Range': `bytes ${range.start}-${range.end}/${st.size}` } : {}),
    });

    if (req.method === 'HEAD') {
      res.end();
      return true;
    }

    const stream = createReadStream(filePath, range || {});
    res.on('close', () => stream.destroy());
    stream.on('error', () => res.destroy());
    stream.pipe(res);
    return true;
  }

  async function fetchUpstreamStream(mapping, req, controller) {
    const signal = controller.signal;
    if (mapping.provider === 'soundcloud')
      return soundCloudAudio(mapping, signal, req.headers.range);
    const headers = { 'User-Agent': IOS_USER_AGENT };
    if (req.headers.range) headers.Range = req.headers.range;
    const deadline = new AbortController();
    const timeout = setTimeout(() => deadline.abort(), 2500);
    try {
      return await fetch(mapping.stream_url, {
        method: req.method,
        headers,
        signal: AbortSignal.any([signal, deadline.signal]),
      });
    } finally {
      clearTimeout(timeout);
    }
  }

  async function streamTrack(req, res, track, { refresh = false } = {}) {
    if (!refresh) {
      if (pendingMp4.has(track.id)) await pendingMp4.get(track.id);
      if (res.destroyed) return;
      const cached = db.getAudioCache(track.id);
      if (cached && (await serveDiskCache(req, res, cached))) {
        return;
      }
    }

    const allowFallback = track.source === 'deezer' && !db.getMapping(track.id)?.pinned && ytdlp;
    let mapping, prepared;
    if (
      allowFallback &&
      !refresh &&
      req.method === 'GET' &&
      (!req.headers.range || /^bytes=0-$/.test(req.headers.range))
    ) {
      prepared = await prepareStart(track, true);
      if (res.destroyed || stopped) {
        const abandoned = starts.get(track.id);
        if (abandoned) abandoned.foreground = false;
        return;
      }
      if (prepared && !db.getMapping(track.id)?.pinned) {
        mapping = db.saveMapping(prepared.mapping);
        discardStart(track.id, true);
      } else prepared = null;
    }
    try {
      mapping ??= await resolveTrack(track, { refresh });
    } catch (error) {
      if (!allowFallback || res.destroyed) throw error;
      mapping = await soundCloudFallback(track);
    }
    if (res.destroyed) return;
    const controller = new AbortController();
    const onClose = () => {
      if (!res.writableEnded) controller.abort();
    };
    res.on('close', onClose);

    try {
      let upstream;
      try {
        upstream = prepared
          ? streamSoundCloudStart(prepared.start, controller.signal)
          : await fetchUpstreamStream(mapping, req, controller);
        if (!upstream.ok && upstream.status !== 416) {
          await upstream.body?.cancel();
          throw new Error('Audio HTTP ' + upstream.status);
        }
      } catch (error) {
        if (controller.signal.aborted) return;
        if (allowFallback && mapping.provider === 'youtube') {
          mapping = await soundCloudFallback(track);
        } else if (!refresh && mapping.provider === 'soundcloud' && mapping.page_url) {
          const updated = await resolveWithYtDlp(mapping.page_url, {
            provider: 'soundcloud',
            pinned: mapping.pinned,
            score: mapping.score,
          });
          mapping = db.saveMapping({ track_id: track.id, ...updated });
        } else if (!refresh) {
          mapping = await resolveTrack(track, { refresh: true });
        } else throw error;
        if (controller.signal.aborted) return;
        upstream = await fetchUpstreamStream(mapping, req, controller);
      }

      if (!upstream.ok && upstream.status !== 206) {
        if (upstream.status === 416) {
          const cr = upstream.headers.get('content-range');
          res.writeHead(416, cr ? { 'Content-Range': cr } : {});
          res.end();
          return;
        }
        throw Object.assign(new Error(`Upstream audio HTTP ${upstream.status}`), {
          status: upstream.status >= 500 ? 502 : upstream.status,
        });
      }

      const contentType =
        upstream.headers.get('content-type')?.split(';')[0].trim() ||
        mapping.content_type ||
        'audio/mp4';
      const contentLength = upstream.headers.get('content-length');
      const contentRange = upstream.headers.get('content-range');
      const segmented = mapping.provider === 'soundcloud' && !contentLength && !contentRange;
      const totalLen = segmented
        ? 0
        : parseTotalFromContentRange(contentRange) ||
          Number(contentLength || 0) ||
          Number(mapping.byte_len || 0);

      const respHeaders = {
        'Content-Type': contentType,
        'Accept-Ranges': segmented ? 'none' : 'bytes',
      };
      if (contentLength) respHeaders['Content-Length'] = contentLength;
      if (contentRange) respHeaders['Content-Range'] = contentRange;

      res.writeHead(upstream.status === 206 ? 206 : 200, respHeaders);
      if (req.method === 'HEAD' || !upstream.body) {
        await upstream.body?.cancel();
        res.end();
        return;
      }

      const isFullPayload =
        upstream.status === 200 || (upstream.status === 206 && isFullContentRange(contentRange));
      const canTeeCache =
        isFullPayload &&
        !inFlightCache.has(track.id) &&
        (segmented || totalLen > 0) &&
        totalLen <= MAX_CACHE_FILE_BYTES;

      if (canTeeCache) {
        ensureCacheDir();
        inFlightCache.add(track.id);
        const fileName = cacheFileNameFor(track.id, contentType);
        const partPath = path.join(cacheDir, `${fileName}.${Date.now()}.part`);
        let finishMp4;
        if (segmented)
          pendingMp4.set(
            track.id,
            new Promise((resolve) => {
              finishMp4 = resolve;
            }),
          );
        const ws = createWriteStream(partPath);
        let written = 0;
        let cacheFailed = false;
        ws.on('error', () => {
          cacheFailed = true;
        });

        const reader = upstream.body.getReader();
        try {
          while (true) {
            const { done, value } = await reader.read();
            if (done) break;
            if (!cacheFailed) {
              written += value.byteLength;
              if (written > MAX_CACHE_FILE_BYTES) {
                cacheFailed = true;
                ws.destroy();
              } else {
                ws.write(value);
              }
            }
            if (!res.destroyed) {
              const ok = res.write(value);
              if (!ok) {
                await new Promise((resolve) => {
                  const done = () => {
                    res.off('drain', done);
                    res.off('close', done);
                    resolve();
                  };
                  res.once('drain', done);
                  res.once('close', done);
                });
              }
            }
          }
          if (!res.destroyed) res.end();

          if (!cacheFailed && written > 0 && (segmented || written === totalLen)) {
            await new Promise((resolve, reject) => {
              ws.end((err) => (err ? reject(err) : resolve()));
            });
            if (segmented) {
              // Give Chromium a seek index for subsequent range and blob reads.
              // Copy AAC packets without transcoding while the first stream plays.
              const indexed = partPath + '.m4a';
              try {
                await execFileAsync(
                  ffmpeg,
                  [
                    '-nostdin',
                    '-v',
                    'error',
                    '-protocol_whitelist',
                    'file',
                    '-f',
                    'mov',
                    '-i',
                    partPath,
                    '-map',
                    '0:a:0',
                    '-c:a',
                    'copy',
                    '-movflags',
                    '+faststart',
                    indexed,
                  ],
                  { timeout: 20000, windowsHide: true },
                );
                const { size } = await stat(indexed);
                await commitCacheFile(track, indexed, fileName, contentType, size);
              } finally {
                await unlink(indexed).catch(() => {});
                await unlink(partPath).catch(() => {});
              }
            } else {
              await commitCacheFile(track, partPath, fileName, contentType, written);
            }
          } else {
            ws.destroy();
            await unlink(partPath).catch(() => {});
          }
        } catch (err) {
          ws.destroy();
          await unlink(partPath).catch(() => {});
          if (!res.destroyed) res.destroy(err);
        } finally {
          inFlightCache.delete(track.id);
          if (finishMp4) {
            pendingMp4.delete(track.id);
            finishMp4();
          }
        }
        return;
      }

      if (
        mapping.provider !== 'soundcloud' &&
        !inFlightCache.has(track.id) &&
        totalLen > 0 &&
        totalLen <= MAX_CACHE_FILE_BYTES
      ) {
        downloadToCache(track, { ...mapping, content_type: contentType, byte_len: totalLen }).catch(
          () => {},
        );
      }

      const nodeStream = Readable.fromWeb(upstream.body);
      nodeStream.on('error', () => {
        if (!res.destroyed) res.destroy();
      });
      res.on('close', () => nodeStream.destroy());
      nodeStream.pipe(res);
    } finally {
      res.off('close', onClose);
    }
  }

  async function clearCache() {
    for (const id of starts.keys()) discardStart(id);
    const rows = db.listAudioCacheLRU();
    let cleared = 0;
    for (const row of rows) {
      await unlink(path.join(cacheDir, row.file_name)).catch(() => {});
      db.deleteAudioCache(row.track_id);
      cleared++;
    }
    return { ok: true, cleared };
  }

  function cacheStats() {
    const stats = db.audioCacheStats();
    return { ...stats, budgetBytes };
  }

  return {
    warmup: () => {
      worker.start();
    },
    close,
    resolveTrack,
    listCandidates,
    setOverride,
    prepareTracks,
    streamTrack,
    clearCache,
    cacheStats,
  };
}
