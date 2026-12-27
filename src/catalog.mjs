import {
  alternateLayout,
  artistKey,
  editDistance,
  foldYo,
  resolveAlias,
  searchTerms,
  transliterate,
} from '../public/artist-search.js';

const DEEZER_API_BASE = 'https://api.deezer.com';
const CACHE_TTL_MS = 5 * 60 * 1000;
const CACHE_MAX_ENTRIES = 350;
const REQUEST_TIMEOUT_MS = 8000;

const cache = new Map();
const inFlight = new Map();
const trackRankById = new Map();
const curatedPlaylistCache = new Map();

// Priority concurrency limiter to stay well under Deezer's 50 req / 5s quota.
// User-initiated searches/details jump ahead of background/home requests.
const MAX_CONCURRENT = 6;
const PRIORITY_RANK = { high: 0, normal: 1, low: 2 };
let activeRequests = 0;
const requestQueue = [];

function dequeueNext() {
  while (requestQueue.length) {
    const next = requestQueue.shift();
    if (next.signal?.aborted) {
      next.reject(Object.assign(new Error('Request aborted'), { name: 'AbortError' }));
      continue;
    }
    return next;
  }
  return null;
}

function scheduleRequest(fn, { priority = 'normal', signal } = {}) {
  if (signal?.aborted) {
    return Promise.reject(Object.assign(new Error('Request aborted'), { name: 'AbortError' }));
  }
  return new Promise((resolve, reject) => {
    const entry = {
      priority: PRIORITY_RANK[priority] ?? PRIORITY_RANK.normal,
      signal,
      reject,
      run: () => {
        if (signal?.aborted) {
          reject(Object.assign(new Error('Request aborted'), { name: 'AbortError' }));
          return;
        }
        activeRequests++;
        Promise.resolve()
          .then(fn)
          .then(resolve, reject)
          .finally(() => {
            activeRequests--;
            const next = dequeueNext();
            if (next) next.run();
          });
      },
    };
    if (activeRequests < MAX_CONCURRENT) {
      entry.run();
    } else {
      let idx = requestQueue.length;
      for (let i = 0; i < requestQueue.length; i++) {
        if (entry.priority < requestQueue[i].priority) {
          idx = i;
          break;
        }
      }
      requestQueue.splice(idx, 0, entry);
    }
  });
}

function rememberRank(raw) {
  if (!raw?.id) return;
  const r = Number(raw.rank || 0);
  if (r > 0) {
    if (trackRankById.size > 4000) {
      const oldest = trackRankById.keys().next().value;
      trackRankById.delete(oldest);
    }
    trackRankById.set('dz:' + raw.id, r);
  }
}

function getTrackRank(track) {
  return trackRankById.get(track?.id) || 0;
}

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

async function fetchDeezer(endpoint, { bypassCache = false, priority = 'normal', signal } = {}) {
  const url = `${DEEZER_API_BASE}${endpoint}`;
  if (!bypassCache) {
    const cached = getCached(url);
    if (cached) return cached;
  }

  let pending = inFlight.get(url);
  if (!pending) {
    pending = scheduleRequest(
      async () => {
        const fetchSignal = signal
          ? AbortSignal.any([signal, AbortSignal.timeout(REQUEST_TIMEOUT_MS)])
          : AbortSignal.timeout(REQUEST_TIMEOUT_MS);
        for (let attempt = 0; attempt < 2; attempt++) {
          const res = await fetch(url, {
            headers: {
              Accept: 'application/json',
              'Accept-Language': 'ru-RU,ru;q=0.9,en;q=0.5',
            },
            signal: fetchSignal,
          });
          if (!res.ok) {
            throw Object.assign(new Error(`Deezer API HTTP ${res.status}`), {
              status: res.status,
            });
          }
          const data = await res.json();
          if (data?.error) {
            // Deezer quota limit (code 4): brief backoff and retry once.
            if (data.error.code === 4 && attempt === 0) {
              await new Promise((r) => setTimeout(r, 450));
              continue;
            }
            const status = data.error.code === 800 ? 404 : 502;
            throw Object.assign(new Error(data.error.message || 'Deezer API error'), {
              status,
              code: data.error.code,
            });
          }
          setCached(url, data);
          return data;
        }
        return { data: [] };
      },
      { priority, signal },
    ).finally(() => {
      inFlight.delete(url);
    });
    inFlight.set(url, pending);
  }
  return pending;
}

// Canonicalize artist top-track requests to one cached limit=10 endpoint so limits 4/6/10 share one fetch.
export async function fetchArtistTopTracks(artistId, limit = 10, opts = {}) {
  const id = Number(artistId);
  if (!Number.isFinite(id) || id <= 0) return [];
  const fetchLimit = limit > 10 ? limit : 10;
  const res = await fetchDeezer(`/artist/${id}/top?limit=${fetchLimit}`, opts);
  const data = Array.isArray(res?.data) ? res.data : [];
  return data.slice(0, limit);
}

export function normalizeDeezerTrack(raw) {
  rememberRank(raw);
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
    ...(raw.disk_number != null || raw.disc_number != null
      ? { disc_number: Math.max(1, Number(raw.disk_number ?? raw.disc_number ?? 1) || 1) }
      : {}),
    ...(raw.track_position != null
      ? { track_position: Math.max(0, Number(raw.track_position) || 0) }
      : {}),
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
  { id: 116, name: 'Хип-хоп' },
  { id: 132, name: 'Поп' },
  { id: 152, name: 'Рок' },
  { id: 85, name: 'Альтернатива' },
  { id: 106, name: 'Электроника' },
  { id: 113, name: 'Танцевальная' },
  { id: 165, name: 'R&B' },
  { id: 129, name: 'Джаз' },
  { id: 98, name: 'Классика' },
];

// Verified Deezer artist IDs curated for a Russian-speaking audience by genre.
const RU_GENRE_ARTISTS = {
  116: [
    { id: 14277587, name: 'Big Baby Tape' },
    { id: 5603958, name: 'Скриптонит' },
    { id: 8687202, name: 'Kizaru' },
    { id: 15037981, name: 'OG Buda' },
    { id: 11028668, name: 'MiyaGi & Эндшпиль' },
    { id: 4170146, name: 'Баста' },
    { id: 10216612, name: 'Pharaoh' },
    { id: 8720732, name: 'Macan' },
    { id: 8874422, name: 'ЛСП' },
    { id: 8778868, name: 'GONE.Fludd' },
    { id: 4942575, name: 'Markul' },
    { id: 14097523, name: 'Платина' },
    { id: 10520799, name: 'SALUKI' },
    { id: 1944341, name: 'Mayot' },
    { id: 140431282, name: 'FRIENDLY THUG 52 NGG' },
    { id: 181958547, name: 'ALBLAK 52' },
    { id: 129513512, name: 'Icegergert' },
    { id: 153072532, name: 'madk1d' },
    { id: 50462772, name: 'SODA LUV' },
    { id: 80614422, name: 'BUSHIDO ZHO' },
    { id: 11815291, name: 'T-Fest' },
    { id: 291076, name: 'Oxxxymiron' },
    { id: 57256202, name: 'Miyagi & Andy Panda' },
    { id: 7800506, name: 'OBLADAET' },
  ],
  132: [
    { id: 12250622, name: 'Zivert' },
    { id: 157286752, name: 'ANNA ASTI' },
    { id: 4315121, name: 'Artik & Asti' },
    { id: 5532315, name: 'Егор Крид' },
    { id: 4512791, name: 'Мот' },
    { id: 5569223, name: 'JONY' },
    { id: 12615805, name: 'HammAli & Navai' },
    { id: 10184856, name: 'Rauf & Faik' },
    { id: 5014953, name: 'Макс Корж' },
    { id: 5810420, name: 'Мари Краймбрери' },
    { id: 4398405, name: 'Полина Гагарина' },
    { id: 4237484, name: 'Руки Вверх' },
    { id: 5854427, name: 'МакSим' },
    { id: 4237486, name: 'Ёлка' },
    { id: 7446926, name: 'FEDUK' },
    { id: 5294157, name: 'Моя Мишель' },
  ],
  152: [
    { id: 4505880, name: 'Кино' },
    { id: 4237492, name: 'Король и Шут' },
    { id: 4546074, name: 'Би-2' },
    { id: 4394822, name: 'Сплин' },
    { id: 4913467, name: 'Земфира' },
    { id: 296604, name: 'Мумий Тролль' },
    { id: 4487262, name: 'Звери' },
    { id: 73922432, name: 'Три дня дождя' },
    { id: 4937924, name: 'Нервы' },
    { id: 148130, name: 'Noize MC' },
    { id: 12080830, name: 'Пошлая Молли' },
  ],
  85: [
    { id: 73922432, name: 'Три дня дождя' },
    { id: 11052788, name: 'Монеточка' },
    { id: 12373790, name: 'Дайте танк (!)' },
    { id: 98846202, name: 'Кишлак' },
    { id: 13382351, name: 'ssshhhiiittt!' },
    { id: 73228892, name: 'Molchat Doma' },
    { id: 57812002, name: 'Дора' },
    { id: 13235877, name: 'polnalyubvi' },
    { id: 12080830, name: 'Пошлая Молли' },
    { id: 5578492, name: 'IC3PEAK' },
    { id: 6363110, name: 'Хаски' },
    { id: 207836777, name: 'Комната культуры' },
  ],
  106: [
    { id: 88333752, name: 'DVRST' },
    { id: 66628592, name: 'lxst cxntury' },
    { id: 5578492, name: 'IC3PEAK' },
    { id: 5535442, name: 'Cream Soda' },
    { id: 73228892, name: 'Molchat Doma' },
    { id: 7968842, name: 'Элджей' },
    { id: 10520799, name: 'SALUKI' },
    { id: 8778868, name: 'GONE.Fludd' },
  ],
  113: [
    { id: 5535442, name: 'Cream Soda' },
    { id: 12250622, name: 'Zivert' },
    { id: 7968842, name: 'Элджей' },
    { id: 7446926, name: 'FEDUK' },
    { id: 4153472, name: 'Иван Дорн' },
    { id: 4315121, name: 'Artik & Asti' },
    { id: 88333752, name: 'DVRST' },
    { id: 157286752, name: 'ANNA ASTI' },
  ],
  165: [
    { id: 7448696, name: 'Jah Khalib' },
    { id: 4512791, name: 'Мот' },
    { id: 5569223, name: 'JONY' },
    { id: 10184856, name: 'Rauf & Faik' },
    { id: 12615805, name: 'HammAli & Navai' },
    { id: 4153472, name: 'Иван Дорн' },
    { id: 5603958, name: 'Скриптонит' },
    { id: 4050205, name: 'The Weeknd' },
  ],
  129: [
    { id: 2060, name: 'Bill Evans' },
    { id: 5853, name: 'Chet Baker' },
    { id: 1910, name: 'Miles Davis' },
    { id: 617, name: 'Frank Sinatra' },
  ],
  98: [
    { id: 364336, name: 'Пётр Чайковский' },
    { id: 70515, name: 'Сергей Рахманинов' },
    { id: 4331, name: 'Ludovico Einaudi' },
  ],
};

// Map artist_id -> genre_ids for instant taste profiling & Russian-audience search boost.
const RU_ARTIST_GENRES = new Map();
const RU_ARTIST_IDS = new Set();
const RU_ARTIST_NAME_BY_ID = new Map();
for (const [gidStr, list] of Object.entries(RU_GENRE_ARTISTS)) {
  const gid = Number(gidStr);
  for (const entry of list) {
    if (!RU_ARTIST_NAME_BY_ID.has(entry.id)) RU_ARTIST_NAME_BY_ID.set(entry.id, entry.name);
    if (![129, 98].includes(gid) || entry.id === 364336 || entry.id === 70515) {
      RU_ARTIST_IDS.add(entry.id);
    }
    const existing = RU_ARTIST_GENRES.get(entry.id) || [];
    if (!existing.includes(gid)) existing.push(gid);
    RU_ARTIST_GENRES.set(entry.id, existing);
  }
}

// Map Deezer album genre_id (including subgenres) onto our HOME_GENRES buckets.
const DEEZER_GENRE_MAP = new Map([
  [116, 116],
  [117, 116],
  [118, 116],
  [132, 132],
  [133, 132],
  [152, 152],
  [153, 152],
  [154, 152],
  [155, 152],
  [85, 85],
  [86, 85],
  [87, 85],
  [106, 106],
  [107, 106],
  [108, 106],
  [109, 106],
  [113, 113],
  [114, 113],
  [165, 165],
  [166, 165],
  [167, 165],
  [129, 129],
  [130, 129],
  [98, 98],
  [99, 98],
]);

// Curated Russian-language playlist blueprints (100% Russian titles & descriptions).
const CURATED_RU_PLAYLISTS = [
  {
    id: 'ru:hits',
    genreId: 0,
    title: 'Главные русские хиты',
    description: 'Самые популярные русскоязычные треки прямо сейчас',
    creator: 'Подборка',
    artistIds: [14277587, 5603958, 12250622, 11028668, 8720732, 157286752, 73922432, 4170146],
  },
  {
    id: 'ru:rap',
    genreId: 116,
    title: 'Русский рэп и хип-хоп',
    description: 'Главные голоса русскоязычной хип-хоп сцены',
    creator: 'Подборка',
    artistIds: [14277587, 8687202, 5603958, 15037981, 10216612, 8720732, 4170146, 8874422],
  },
  {
    id: 'ru:new-wave',
    genreId: 116,
    title: 'Новая школа',
    description: 'Свежий звук: трэп, дрилл и новая волна',
    creator: 'Подборка',
    artistIds: [14277587, 15037981, 140431282, 181958547, 129513512, 153072532, 14097523, 80614422],
  },
  {
    id: 'ru:pop',
    genreId: 132,
    title: 'Русский поп',
    description: 'Лёгкие припевы, хиты и любимые голоса',
    creator: 'Подборка',
    artistIds: [12250622, 157286752, 4315121, 5532315, 4512791, 5569223, 12615805, 5810420],
  },
  {
    id: 'ru:rock',
    genreId: 152,
    title: 'Русский рок',
    description: 'От культовой классики до современного звучания',
    creator: 'Подборка',
    artistIds: [4505880, 4237492, 4546074, 4394822, 4913467, 296604, 73922432, 4487262],
  },
  {
    id: 'ru:night',
    genreId: 0,
    title: 'Ночной вайб',
    description: 'Атмосферные треки для дороги и позднего вечера',
    creator: 'Настроение',
    artistIds: [5603958, 73922432, 8874422, 10216612, 73228892, 4942575, 10520799, 88333752],
  },
  {
    id: 'ru:alt',
    genreId: 85,
    title: 'Инди и альтернатива',
    description: 'Честные тексты, пост-панк и гитарный инди',
    creator: 'Подборка',
    artistIds: [73922432, 11052788, 12373790, 98846202, 13382351, 73228892, 57812002, 12080830],
  },
  {
    id: 'ru:electro',
    genreId: 106,
    title: 'Электроника и фонк',
    description: 'Фонк, синти и тёмная электроника',
    creator: 'Подборка',
    artistIds: [88333752, 66628592, 5578492, 5535442, 73228892, 7968842],
  },
  {
    id: 'ru:dance',
    genreId: 113,
    title: 'Танцевальные хиты',
    description: 'Энергичные биты для движения и вечеринки',
    creator: 'Подборка',
    artistIds: [5535442, 12250622, 7968842, 7446926, 4153472, 4315121],
  },
  {
    id: 'ru:rnb',
    genreId: 165,
    title: 'Лирика и R&B',
    description: 'Плавный грув, соул и романтичное звучание',
    creator: 'Подборка',
    artistIds: [7448696, 4512791, 5569223, 10184856, 12615805, 4153472],
  },
  {
    id: 'ru:jazz',
    genreId: 129,
    title: 'Вечерний джаз',
    description: 'Спокойный джаз для работы и отдыха',
    creator: 'Подборка',
    artistIds: [2060, 5853, 1910, 617],
  },
  {
    id: 'ru:classic',
    genreId: 98,
    title: 'Классика на все времена',
    description: 'Чайковский, Рахманинов и неоклассика',
    creator: 'Подборка',
    artistIds: [364336, 70515, 4331],
  },
];

const NOISE_KEYWORDS = [
  'karaoke',
  'караоке',
  'tribute',
  'ringtone',
  'рингтон',
  '8d audio',
  'slowed',
  'sped up',
  'nightcore',
  'lullaby',
  'instrumental version',
  'originally performed',
  'made famous by',
  'cover version',
];

function normText(s) {
  return foldYo(String(s || ''))
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^\p{L}\p{N}\s]+/gu, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

function tokenize(s) {
  const n = normText(s);
  return n ? n.split(' ') : [];
}

function hasCyrillic(s) {
  return /[а-яё]/i.test(String(s || ''));
}

function tokenMatchQuality(qTok, cTokens, cKeys) {
  if (!qTok) return 0;
  const qKey = artistKey(qTok);
  for (let i = 0; i < cTokens.length; i++) {
    const ct = cTokens[i];
    const ck = cKeys[i];
    if (ct === qTok || (qKey && ck && ck === qKey)) return 1.0;
  }
  for (let i = 0; i < cTokens.length; i++) {
    const ct = cTokens[i];
    const ck = cKeys[i];
    if (ct.startsWith(qTok) || (qKey.length >= 2 && ck && ck.startsWith(qKey))) return 0.82;
  }
  if (qTok.length >= 4) {
    const maxDist = qTok.length >= 7 ? 2 : 1;
    for (let i = 0; i < cTokens.length; i++) {
      const ct = cTokens[i];
      if (ct.length >= 3 && editDistance(qTok, ct, maxDist) <= maxDist) return 0.62;
      const ck = cKeys[i];
      if (qKey.length >= 4 && ck && ck.length >= 3 && editDistance(qKey, ck, maxDist) <= maxDist) {
        return 0.58;
      }
    }
  }
  return 0;
}

function fieldMatchScore(queryForms, candidateText, fieldWeight = 1) {
  const cNorm = normText(candidateText);
  if (!cNorm) return 0;
  const cKey = artistKey(candidateText);
  const cTokens = cNorm.split(' ');
  const cKeys = cTokens.map((t) => artistKey(t));

  let best = 0;
  for (const form of queryForms) {
    const qNorm = form.norm;
    const qKey = form.key;
    if (!qNorm) continue;

    let score = 0;
    if (cNorm === qNorm || (qKey && cKey === qKey)) {
      score = 100;
    } else if (cNorm.startsWith(qNorm) || (qKey.length >= 3 && cKey.startsWith(qKey))) {
      score = 78;
    } else if (cNorm.includes(qNorm) || (qKey.length >= 3 && cKey.includes(qKey))) {
      score = 56;
    } else if (form.tokens.length) {
      let sum = 0;
      let matched = 0;
      for (const qt of form.tokens) {
        const q = tokenMatchQuality(qt, cTokens, cKeys);
        if (q > 0) {
          sum += q;
          matched++;
        }
      }
      if (matched > 0) {
        const ratio = sum / form.tokens.length;
        const coverage = matched / form.tokens.length;
        score = ratio * 44 + (coverage === 1 ? 14 : 0);
      }
    }
    if (score > best) best = score;
  }
  return best * fieldWeight;
}

function buildQueryForms(query) {
  const raw = String(query || '').trim();
  const alias = resolveAlias(raw);
  const roman = transliterate(raw);
  const forms = [];
  const seen = new Set();
  for (const text of [raw, alias, roman]) {
    const norm = normText(text);
    const key = artistKey(text);
    if (!norm || seen.has(norm + '|' + key)) continue;
    seen.add(norm + '|' + key);
    forms.push({ raw: text, norm, key, tokens: tokenize(norm) });
  }
  return forms;
}

function noisePenalty(title, queryLower) {
  const lower = String(title || '').toLowerCase();
  for (const kw of NOISE_KEYWORDS) {
    if (lower.includes(kw) && !queryLower.includes(kw)) return -38;
  }
  return 0;
}

function scoreArtist(artist, queryForms, queryIsRu) {
  const nameScore = fieldMatchScore(queryForms, artist.name, 1.15);
  const fanPrior = Math.log10(1 + Math.max(0, artist.nb_fan || 0)) * 5.2;
  const ruBoost = RU_ARTIST_IDS.has(artist.id)
    ? 14
    : queryIsRu && hasCyrillic(artist.name)
      ? 10
      : 0;
  return nameScore + fanPrior + ruBoost;
}

function scoreTrack(track, queryForms, queryLower, queryIsRu, matchedArtistId = 0) {
  const titleScore = fieldMatchScore(queryForms, track.title, 1.15);
  const artistNames = track.contributors?.length
    ? track.contributors.map((c) => c.name).join(' ')
    : track.artist;
  const artistScore = fieldMatchScore(queryForms, artistNames, 1.0);
  const combinedScore = fieldMatchScore(queryForms, `${artistNames} ${track.title}`, 1.08);
  const reverseCombined = fieldMatchScore(queryForms, `${track.title} ${artistNames}`, 1.04);
  const albumScore = fieldMatchScore(queryForms, track.album, 0.45);

  let textScore = Math.max(titleScore, artistScore, combinedScore, reverseCombined, albumScore);

  // Bonus when query spans BOTH artist and title (e.g. "Big Baby Tape Gimme" or "Кино Группа крови")
  if (titleScore >= 25 && artistScore >= 25) {
    textScore += 28;
  }

  // Exact matched artist boost (e.g. searching "madk1d" or "Кино" elevates that artist's own tracks)
  if (
    matchedArtistId &&
    (track.artist_id === matchedArtistId ||
      track.contributors?.some((c) => c.id === matchedArtistId))
  ) {
    textScore += 32;
  }

  const rankPrior = Math.log10(1 + getTrackRank(track)) * 2.8;
  const ruArtist =
    RU_ARTIST_IDS.has(track.artist_id) || track.contributors?.some((c) => RU_ARTIST_IDS.has(c.id));
  const ruBoost =
    (ruArtist ? 10 : 0) +
    (queryIsRu && (hasCyrillic(track.title) || hasCyrillic(track.artist)) ? 9 : 0);
  const penalty = noisePenalty(track.title, queryLower);

  return textScore + rankPrior + ruBoost + penalty;
}

function scoreAlbum(album, queryForms, queryIsRu, matchedArtistId = 0) {
  const titleScore = fieldMatchScore(queryForms, album.title, 1.1);
  const artistScore = fieldMatchScore(queryForms, album.artist, 0.95);
  const combinedScore = fieldMatchScore(queryForms, `${album.artist} ${album.title}`, 1.05);
  let score = Math.max(titleScore, artistScore, combinedScore);
  if (titleScore >= 25 && artistScore >= 25) score += 22;
  if (matchedArtistId && album.artist_id === matchedArtistId) score += 26;
  const ruBoost =
    (RU_ARTIST_IDS.has(album.artist_id) ? 8 : 0) +
    (queryIsRu && (hasCyrillic(album.title) || hasCyrillic(album.artist)) ? 8 : 0);
  return score + ruBoost;
}

function pickTopResult(query, tracks, artists, albums) {
  const queryForms = buildQueryForms(query);
  const queryLower = String(query || '').toLowerCase();
  const queryIsRu = hasCyrillic(query) || Boolean(resolveAlias(query));
  const candidates = [];

  if (artists[0]) {
    const exactKey = queryForms.some((f) => f.key && f.key === artistKey(artists[0].name));
    const base = exactKey ? 135 : fieldMatchScore(queryForms, artists[0].name, 1.15);
    const fanBonus = Math.min(20, Math.log10(1 + (artists[0].nb_fan || 0)) * 3.5);
    candidates.push({ kind: 'artist', item: artists[0], score: base + fanBonus + 6 });
  }
  if (tracks[0]) {
    const titleS = fieldMatchScore(queryForms, tracks[0].title, 1.18);
    const combinedS = fieldMatchScore(queryForms, `${tracks[0].artist} ${tracks[0].title}`, 1.12);
    const s = Math.max(titleS, combinedS) + noisePenalty(tracks[0].title, queryLower);
    candidates.push({ kind: 'track', item: tracks[0], score: s + 4 });
  }
  if (albums[0]) {
    const s = Math.max(
      fieldMatchScore(queryForms, albums[0].title, 1.05),
      fieldMatchScore(queryForms, `${albums[0].artist} ${albums[0].title}`, 1.0),
    );
    candidates.push({ kind: 'album', item: albums[0], score: s + 2 });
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
    wantTracks
      ? fetchDeezer(`/search/track?q=${encoded}&limit=25`, { priority: 'high' })
      : Promise.resolve({ data: [] }),
    wantArtists
      ? fetchDeezer(`/search/artist?q=${encoded}&limit=12`, { priority: 'high' })
      : Promise.resolve({ data: [] }),
    wantAlbums
      ? fetchDeezer(`/search/album?q=${encoded}&limit=12`, { priority: 'high' })
      : Promise.resolve({ data: [] }),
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
  const forms = buildQueryForms(query);
  if (!forms.length) return false;
  const matches = (text) => {
    const k = artistKey(text || '');
    const n = normText(text || '');
    return forms.some((f) => (f.key && k.includes(f.key)) || (f.norm && n.includes(f.norm)));
  };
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

export async function searchTrackPage(query, index) {
  const data = await fetchDeezer(
    `/search/track?q=${encodeURIComponent(query)}&limit=25&index=${index}`,
    { priority: 'high' },
  );
  const tracks = data.data.map(normalizeDeezerTrack);
  const next = index + tracks.length;
  return { tracks, nextIndex: tracks.length && (data.next || data.total > next) ? next : null };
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

function deduplicateTracksSmart(tracks) {
  const seenId = new Set();
  const seenSig = new Set();
  const out = [];
  for (const t of tracks) {
    if (!t?.id || seenId.has(t.id)) continue;
    if (t.isrc && seenId.has('isrc:' + t.isrc)) continue;
    const sig = `${artistKey(t.artist)}|${normText(t.title)}`;
    if (sig.length > 2 && seenSig.has(sig)) continue;
    seenId.add(t.id);
    if (t.isrc) seenId.add('isrc:' + t.isrc);
    if (sig.length > 2) seenSig.add(sig);
    out.push(t);
  }
  return out;
}

async function searchVariants(query, type) {
  const q = String(query || '').trim();
  if (!q) return { query: '', topResult: null, tracks: [], artists: [], albums: [] };

  const terms = searchTerms(q);
  // If user typed "Artist - Track", also search cleaned "Artist Track"
  const dashSplit = q.split(/\s+[-—–]\s+/);
  if (dashSplit.length === 2 && terms.length < 4) {
    const joined = `${dashSplit[0].trim()} ${dashSplit[1].trim()}`;
    if (!terms.includes(joined)) terms.push(joined);
  }

  const results = await Promise.allSettled(terms.map((term) => searchExact(term, type)));
  const pages = results.filter((r) => r.status === 'fulfilled').map((r) => r.value);
  if (!pages.length) throw results[0].reason;

  const merge = (field) => [
    ...new Map(pages.flatMap((p) => p[field]).map((item) => [item.id, item])).values(),
  ];

  const queryForms = buildQueryForms(q);
  const queryLower = q.toLowerCase();
  const queryIsRu = hasCyrillic(q) || Boolean(resolveAlias(q));

  const artists = merge('artists')
    .sort((a, b) => scoreArtist(b, queryForms, queryIsRu) - scoreArtist(a, queryForms, queryIsRu))
    .slice(0, 14);

  const exactArtist = artists.find((a) =>
    queryForms.some((f) => f.key && artistKey(a.name) === f.key),
  );
  const matchedArtistId = exactArtist?.id || 0;

  const rawTracks = merge('tracks').sort(
    (a, b) =>
      scoreTrack(b, queryForms, queryLower, queryIsRu, matchedArtistId) -
      scoreTrack(a, queryForms, queryLower, queryIsRu, matchedArtistId),
  );
  const tracks = deduplicateTracksSmart(rawTracks).slice(0, 40);

  const albums = merge('albums')
    .sort(
      (a, b) =>
        scoreAlbum(b, queryForms, queryIsRu, matchedArtistId) -
        scoreAlbum(a, queryForms, queryIsRu, matchedArtistId),
    )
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

function interleaveByArtist(trackLists, limit = 24) {
  const queues = trackLists.map((list) => [...list]);
  const out = [];
  const seen = new Set();
  while (out.length < limit && queues.some((q) => q.length > 0)) {
    for (const q of queues) {
      while (q.length) {
        const t = q.shift();
        if (!t?.id || seen.has(t.id) || (t.isrc && seen.has('isrc:' + t.isrc))) continue;
        seen.add(t.id);
        if (t.isrc) seen.add('isrc:' + t.isrc);
        out.push(t);
        break;
      }
      if (out.length >= limit) break;
    }
  }
  return out;
}

function rotateSlice(list, count, offset = 0) {
  if (!list.length) return [];
  const start = ((offset % list.length) + list.length) % list.length;
  const out = [];
  for (let i = 0; i < Math.min(count, list.length); i++) {
    out.push(list[(start + i) % list.length]);
  }
  return out;
}

async function detectUserPreferredGenres(userProfile) {
  const genreWeights = new Map();
  const addWeight = (gid, w) => {
    if (!gid || !HOME_GENRES.some((g) => g.id === gid)) return;
    genreWeights.set(gid, (genreWeights.get(gid) || 0) + w);
  };

  const seedArtists = userProfile?.seedArtists || [];
  for (const sa of seedArtists) {
    const mapped = RU_ARTIST_GENRES.get(Number(sa.id));
    if (mapped) {
      for (const gid of mapped) addWeight(gid, sa.weight || 2);
    }
  }

  const albumIds = (userProfile?.seedAlbumIds || []).slice(0, 4);
  if (albumIds.length) {
    const albumDetails = await Promise.all(
      albumIds.map((aid) => fetchDeezer(`/album/${aid}`).catch(() => null)),
    );
    for (const raw of albumDetails) {
      const rawGid = Number(raw?.genre_id || 0);
      const mapped = DEEZER_GENRE_MAP.get(rawGid);
      if (mapped) addWeight(mapped, 3);
      if (Array.isArray(raw?.genres?.data)) {
        for (const g of raw.genres.data) {
          const mg = DEEZER_GENRE_MAP.get(Number(g.id));
          if (mg) addWeight(mg, 2);
        }
      }
    }
  }

  return [...genreWeights.entries()].sort((a, b) => b[1] - a[1]).map(([gid]) => gid);
}

function orderGenresForUser(preferredGenreIds = []) {
  if (!preferredGenreIds.length) return HOME_GENRES;
  const prefSet = new Set(preferredGenreIds);
  const allGenre = HOME_GENRES[0];
  const preferred = preferredGenreIds
    .map((id) => HOME_GENRES.find((g) => g.id === id))
    .filter(Boolean)
    .map((g) => ({ ...g, preferred: true }));
  const rest = HOME_GENRES.slice(1).filter((g) => !prefSet.has(g.id));
  return [allGenre, ...preferred, ...rest];
}

async function buildCuratedPlaylistFromArtists({
  id,
  title,
  description,
  creator = 'Подборка',
  artistIds,
  excludeTrackIds = null,
  limit = 24,
  topTrackPool = null,
}) {
  const ids = [...new Set(artistIds.map(Number).filter((n) => n > 0))].slice(0, 8);
  if (!ids.length) return null;

  const missingIds = topTrackPool ? ids.filter((aid) => !topTrackPool.has(aid)) : ids;
  if (missingIds.length) {
    const fetched = await Promise.all(
      missingIds.map((aid) =>
        fetchArtistTopTracks(aid, 10, { priority: 'low' })
          .then((list) => list.map(normalizeDeezerTrack))
          .catch(() => []),
      ),
    );
    if (topTrackPool) {
      missingIds.forEach((aid, idx) => topTrackPool.set(aid, fetched[idx]));
    } else {
      const normalizedLists = fetched
        .map((list) => list.filter((t) => !excludeTrackIds || !excludeTrackIds.has(t.id)))
        .filter((l) => l.length > 0);
      const tracks = interleaveByArtist(normalizedLists, limit);
      if (!tracks.length) return null;
      const playlist = {
        id,
        title,
        description,
        creator,
        nb_tracks: tracks.length,
        cover_url: tracks[0]?.cover_url || '',
        link: '',
      };
      curatedPlaylistCache.set(id, { playlist, tracks, expiresAt: Date.now() + CACHE_TTL_MS * 3 });
      return { playlist, tracks };
    }
  }

  const normalizedLists = ids
    .map((aid) =>
      (topTrackPool.get(aid) || []).filter((t) => !excludeTrackIds || !excludeTrackIds.has(t.id)),
    )
    .filter((l) => l.length > 0);
  const tracks = interleaveByArtist(normalizedLists, limit);
  if (!tracks.length) return null;
  const playlist = {
    id,
    title,
    description,
    creator,
    nb_tracks: tracks.length,
    cover_url: tracks[0]?.cover_url || '',
    link: '',
  };
  curatedPlaylistCache.set(id, { playlist, tracks, expiresAt: Date.now() + CACHE_TTL_MS * 3 });
  return { playlist, tracks };
}

export async function getCharts(userProfile = null) {
  const ruTopIds = [14277587, 5603958, 12250622, 11028668, 4505880, 4170146, 8720732, 73922432];
  const seedIds = (userProfile?.seedArtists || []).map((a) => a.id).slice(0, 3);
  const artistIds = [...new Set([...seedIds, ...ruTopIds])].slice(0, 8);

  const [topLists, artistDetails] = await Promise.all([
    Promise.all(
      artistIds.map((id) =>
        fetchArtistTopTracks(id, 4, { priority: 'low' })
          .then((data) => ({ data }))
          .catch(() => ({ data: [] })),
      ),
    ),
    Promise.all(
      artistIds.map((id) => fetchDeezer(`/artist/${id}`, { priority: 'low' }).catch(() => null)),
    ),
  ]);

  const ruTracks = interleaveByArtist(
    topLists.map((l) => (l?.data || []).map(normalizeDeezerTrack)),
    20,
  );
  const ruArtists = artistDetails.filter((a) => a?.id && a?.name).map(normalizeDeezerArtist);

  if (ruTracks.length >= 4) {
    const albums = extractAlbumsFromTracks(ruTracks);
    return { tracks: ruTracks, albums, artists: ruArtists, playlists: [] };
  }

  // Fallback to Deezer global charts when Russian artist lookups are unavailable (e.g. unit mocks).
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

export async function getHomeFeed(genreId = 0, options = {}) {
  const gid = HOME_GENRES.some((g) => g.id === Number(genreId)) ? Number(genreId) : 0;
  const userProfile = options?.userProfile || null;
  const refresh = Boolean(options?.refresh);
  const rotationSeed = refresh
    ? Math.floor(Date.now() / 1000)
    : Math.floor(Date.now() / (1000 * 60 * 30));

  const preferredGenreIds = userProfile ? await detectUserPreferredGenres(userProfile) : [];
  const orderedGenres = orderGenresForUser(preferredGenreIds);

  const seedArtists = (userProfile?.seedArtists || []).filter((a) => a.id > 0);
  const likedIds = new Set(userProfile?.likedTrackIds || []);
  const dislikedTrackSet = new Set(userProfile?.dislikedTrackIds || []);
  const dislikedArtistSet = new Set((userProfile?.dislikedArtistIds || []).map(Number));
  const seedIdSet = new Set(seedArtists.map((a) => a.id));
  const isBlocked = (t) =>
    !t ||
    dislikedTrackSet.has(t.id) ||
    (t.artist_id > 0 && dislikedArtistSet.has(Number(t.artist_id)));

  // Build artist pool for this genre (Russian-first + user taste).
  let genreRoster = [];
  if (gid === 0) {
    const activeGenreIds = preferredGenreIds.length
      ? preferredGenreIds.slice(0, 3)
      : [116, 132, 152, 85];
    const pooled = [];
    const seen = new Set();
    for (const pg of activeGenreIds) {
      for (const a of RU_GENRE_ARTISTS[pg] || []) {
        if (!seen.has(a.id)) {
          seen.add(a.id);
          pooled.push(a);
        }
      }
    }
    genreRoster = pooled;
  } else {
    genreRoster = RU_GENRE_ARTISTS[gid] || [];
  }

  // Filter user seed artists relevant to the active genre
  const relevantSeeds =
    gid === 0
      ? seedArtists.slice(0, 5)
      : seedArtists.filter((sa) => (RU_ARTIST_GENRES.get(sa.id) || []).includes(gid)).slice(0, 3);

  // Pull related artists for personalization
  const relatedLists = relevantSeeds.length
    ? await Promise.all(
        relevantSeeds
          .slice(0, 3)
          .map((sa) => fetchDeezer(`/artist/${sa.id}/related?limit=6`).catch(() => ({ data: [] }))),
      )
    : [];
  const relatedArtists = [];
  const seenRel = new Set(seedIdSet);
  for (const list of relatedLists) {
    for (const raw of list?.data || []) {
      const a = normalizeDeezerArtist(raw);
      if (a.id > 0 && a.name && !seenRel.has(a.id)) {
        seenRel.add(a.id);
        relatedArtists.push(a);
      }
    }
  }

  // Combine user seeds + related + rotated Russian roster
  const selectedRoster = rotateSlice(genreRoster, 10, rotationSeed);
  const trackArtistIds = [
    ...new Set([
      ...relevantSeeds.slice(0, 3).map((a) => a.id),
      ...relatedArtists.slice(0, 4).map((a) => a.id),
      ...selectedRoster.map((a) => a.id),
    ]),
  ].slice(0, 10);

  const albumArtistIds = [
    ...new Set([
      ...relevantSeeds.slice(0, 4).map((a) => a.id),
      ...relatedArtists.slice(0, 3).map((a) => a.id),
      ...selectedRoster.slice(0, 6).map((a) => a.id),
    ]),
  ].slice(0, 8);

  const artistCardIds = [
    ...new Set([
      ...relatedArtists.slice(0, 6).map((a) => a.id),
      ...selectedRoster.map((a) => a.id),
    ]),
  ].slice(0, 12);

  // Choose Russian curated playlists relevant to this tab + personal playlists on "Всё"
  const playlistBlueprints = [];
  if (gid === 0 && seedArtists.length) {
    playlistBlueprints.push({
      id: 'ru:personal-mix',
      title: 'Микс дня',
      description: 'По вашим любимым трекам и похожим исполнителям',
      creator: 'Для вас',
      artistIds: [
        ...seedArtists.slice(0, 4).map((a) => a.id),
        ...relatedArtists.slice(0, 4).map((a) => a.id),
      ],
    });
    if (relatedArtists.length >= 2) {
      playlistBlueprints.push({
        id: 'ru:discover',
        title: 'Новые открытия',
        description: 'Похожие исполнители, которых ещё нет в любимом',
        creator: 'Для вас',
        artistIds: relatedArtists.slice(0, 8).map((a) => a.id),
        excludeTrackIds: likedIds,
      });
    }
    const leadArtist = seedArtists[0];
    if (leadArtist?.name) {
      const leadRelated = (relatedLists[0]?.data || [])
        .map((r) => Number(r?.id || 0))
        .filter((n) => n > 0)
        .slice(0, 5);
      playlistBlueprints.push({
        id: `ru:artist-wave:${leadArtist.id}`,
        title: `В стиле ${leadArtist.name}`,
        description: `${leadArtist.name} и близкие по духу артисты`,
        creator: 'Для вас',
        artistIds: [leadArtist.id, ...leadRelated],
      });
    }
  }

  const matchingEditorial = CURATED_RU_PLAYLISTS.filter((p) => {
    if (gid === 0) return true;
    return p.genreId === gid;
  });
  // Prioritize editorial playlists matching the user's preferred genres first on "Всё"
  const prefSet = new Set(preferredGenreIds);
  const sortedEditorial = [...matchingEditorial].sort((a, b) => {
    const ap = prefSet.has(a.genreId) ? 1 : 0;
    const bp = prefSet.has(b.genreId) ? 1 : 0;
    return bp - ap;
  });
  // Limit playlist blueprints to 6 rich Russian playlists so we stay well within Deezer quota
  for (const bp of sortedEditorial) {
    if (playlistBlueprints.length >= 6) break;
    playlistBlueprints.push(bp);
  }

  // Deduplicate all artist top-track fetches across tracks + playlists (capped to stay fast and lean!)
  const allTopArtistIds = [
    ...new Set([
      ...trackArtistIds,
      ...playlistBlueprints.flatMap((bp) => bp.artistIds.slice(0, 4)),
    ]),
  ].slice(0, 12);

  const artistNameLookup = new Map(RU_ARTIST_NAME_BY_ID);
  for (const sa of seedArtists) {
    if (sa.id && sa.name) artistNameLookup.set(sa.id, sa.name);
  }
  for (const ra of relatedArtists) {
    if (ra.id && ra.name) artistNameLookup.set(ra.id, ra.name);
  }

  // Only fetch artist profiles we don't already have from relatedArtists
  const relatedMap = new Map(relatedArtists.map((a) => [a.id, a]));
  const missingArtistProfileIds = artistCardIds.filter((id) => !relatedMap.has(id)).slice(0, 6);

  const [topEntries, albumLists, artistDetails] = await Promise.all([
    Promise.all(
      allTopArtistIds.map((id) =>
        fetchArtistTopTracks(id, 10, { priority: 'normal' })
          .then((list) => [id, list.map(normalizeDeezerTrack)])
          .catch(() => [id, []]),
      ),
    ),
    Promise.all(
      albumArtistIds.slice(0, 4).map((id) =>
        fetchDeezer(`/artist/${id}/albums?limit=6`, { priority: 'low' })
          .then((res) => ({ artistId: id, data: res?.data || [] }))
          .catch(() => ({ artistId: id, data: [] })),
      ),
    ),
    Promise.all(
      missingArtistProfileIds.map((id) =>
        fetchDeezer(`/artist/${id}`, { priority: 'low' }).catch(() => null),
      ),
    ),
  ]);

  const topTrackPool = new Map(topEntries);
  for (const [, list] of topEntries) {
    for (const t of list) {
      if (t.artist_id && t.artist && !artistNameLookup.has(t.artist_id)) {
        artistNameLookup.set(t.artist_id, t.artist);
      }
    }
  }
  for (const raw of artistDetails) {
    if (raw?.id && raw?.name) artistNameLookup.set(Number(raw.id), raw.name);
  }

  const ruTracks = interleaveByArtist(
    trackArtistIds.map((id) => (topTrackPool.get(id) || []).filter((t) => !isBlocked(t))),
    20,
  );

  // Build playlists instantly from the shared topTrackPool (zero extra network calls!)
  const builtPlaylists = await Promise.all(
    playlistBlueprints.map((bp) => buildCuratedPlaylistFromArtists({ ...bp, topTrackPool })),
  );
  const ruPlaylists = builtPlaylists.filter(Boolean).map((p) => p.playlist);

  // Build personalized + Russian albums (attaching artist info since /artist/{id}/albums omits raw.artist!)
  const seenAlb = new Set();
  const ruAlbumsRaw = [];
  for (const entry of albumLists) {
    const artistName = artistNameLookup.get(entry.artistId) || '';
    const items = entry.data
      .map((raw) =>
        normalizeDeezerAlbum({
          ...raw,
          artist: raw.artist?.name ? raw.artist : { id: entry.artistId, name: artistName },
        }),
      )
      .filter((a) => a.id > 0 && a.title)
      .sort((a, b) => {
        const typeScore = (x) => (x.record_type === 'album' ? 2 : x.record_type === 'ep' ? 1 : 0);
        const dateDiff = String(b.release_date || '').localeCompare(String(a.release_date || ''));
        if (dateDiff !== 0) return dateDiff;
        return typeScore(b) - typeScore(a);
      });
    let taken = 0;
    for (const alb of items) {
      if (seenAlb.has(alb.id)) continue;
      seenAlb.add(alb.id);
      ruAlbumsRaw.push(alb);
      taken++;
      if (taken >= 2) break;
    }
  }
  const ruAlbums = ruAlbumsRaw
    .sort((a, b) => String(b.release_date || '').localeCompare(String(a.release_date || '')))
    .slice(0, 14);

  // Combine related artist objects + fetched Russian artist objects
  const artistMap = new Map();
  for (const a of relatedArtists) {
    if (a.id > 0 && a.name) artistMap.set(a.id, a);
  }
  for (const raw of artistDetails) {
    if (raw?.id && raw?.name) artistMap.set(Number(raw.id), normalizeDeezerArtist(raw));
  }
  const ruArtists = [...artistMap.values()].slice(0, 14);

  // If Russian/personalized discovery returned tracks, use it!
  if (ruTracks.length > 0 || ruPlaylists.length > 0) {
    return {
      genreId: gid,
      genres: orderedGenres,
      preferredGenreIds,
      tracks: ruTracks,
      playlists: ruPlaylists,
      artists: ruArtists,
      albums: ruAlbums.length ? ruAlbums : extractAlbumsFromTracks(ruTracks),
    };
  }

  // Fallback to Deezer genre charts (also keeps offline/unit-test fetch mocks compatible).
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
    genres: orderedGenres,
    preferredGenreIds,
    tracks,
    playlists,
    artists,
    albums,
  };
}

export async function getCatalogPlaylist(playlistId, userProfile = null) {
  const rawId = String(playlistId || '').trim();
  if (rawId.startsWith('ru:')) {
    const cached = curatedPlaylistCache.get(rawId);
    if (cached && Date.now() < cached.expiresAt) {
      return { playlist: cached.playlist, tracks: cached.tracks };
    }
    const editorial = CURATED_RU_PLAYLISTS.find((p) => p.id === rawId);
    if (editorial) {
      const built = await buildCuratedPlaylistFromArtists(editorial);
      if (built) return built;
    }
    if (rawId.startsWith('ru:artist-wave:')) {
      const artistId = Number(rawId.slice('ru:artist-wave:'.length));
      if (artistId > 0) {
        const [artistRaw, relRaw] = await Promise.all([
          fetchDeezer(`/artist/${artistId}`).catch(() => null),
          fetchDeezer(`/artist/${artistId}/related?limit=6`).catch(() => ({ data: [] })),
        ]);
        const name = artistRaw?.name || 'артиста';
        const relIds = (relRaw?.data || []).map((a) => Number(a.id)).filter((n) => n > 0);
        const built = await buildCuratedPlaylistFromArtists({
          id: rawId,
          title: `В стиле ${name}`,
          description: `${name} и близкие по духу артисты`,
          creator: 'Для вас',
          artistIds: [artistId, ...relIds],
        });
        if (built) return built;
      }
    }
    if ((rawId === 'ru:personal-mix' || rawId === 'ru:discover') && userProfile) {
      await getHomeFeed(0, { userProfile });
      const rebuilt = curatedPlaylistCache.get(rawId);
      if (rebuilt) return { playlist: rebuilt.playlist, tracks: rebuilt.tracks };
    }
    throw Object.assign(new Error('Подборка не найдена'), { status: 404 });
  }

  const id = Number(rawId);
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
      fetchArtistTopTracks(a.id, 4, { priority: 'low' })
        .then((data) => ({ data }))
        .catch(() => ({ data: [] })),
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

const recentWaveServed = [];

function rememberWaveServed(ids) {
  const now = Date.now();
  while (recentWaveServed.length && now - recentWaveServed[0].at > 20 * 60 * 1000) {
    recentWaveServed.shift();
  }
  for (const id of ids) recentWaveServed.push({ id, at: now });
  if (recentWaveServed.length > 240) recentWaveServed.splice(0, recentWaveServed.length - 240);
}

export async function getRelatedArtistsList(artistId) {
  const id = Number(artistId);
  if (!Number.isFinite(id) || id <= 0) return { artists: [] };
  const raw = await fetchDeezer(`/artist/${id}/related?limit=10`).catch(() => ({ data: [] }));
  const seen = new Set();
  const artists = (raw?.data || [])
    .map(normalizeDeezerArtist)
    .filter((a) => a.id > 0 && a.name && !seen.has(a.id) && seen.add(a.id));
  return { artists };
}

export async function getArtistSuggestions(userProfile = null, index = 0) {
  const out = [];
  const seen = new Set();
  if (index === 0) {
    const seeds = (userProfile?.seedArtists || []).slice(0, 3);
    const [relLists, chart] = await Promise.all([
      Promise.all(
        seeds.map((s) =>
          fetchDeezer(`/artist/${s.id}/related?limit=8`).catch(() => ({ data: [] })),
        ),
      ),
      fetchDeezer('/chart/0/artists?limit=30').catch(() => ({ data: [] })),
    ]);
    for (const l of [...relLists, chart]) {
      for (const raw of l?.data || []) {
        const a = normalizeDeezerArtist(raw);
        if (a.id > 0 && a.name && !seen.has(a.id)) {
          seen.add(a.id);
          out.push(a);
        }
      }
    }
    return { artists: out.slice(0, 30), next_index: out.length >= 18 ? 24 : null };
  }
  const chart = await fetchDeezer(`/chart/0/artists?limit=24&index=${index}`).catch(() => ({
    data: [],
  }));
  for (const raw of chart?.data || []) {
    const a = normalizeDeezerArtist(raw);
    if (a.id > 0 && a.name && !seen.has(a.id)) {
      seen.add(a.id);
      out.push(a);
    }
  }
  return { artists: out, next_index: out.length >= 20 && index < 96 ? index + 24 : null };
}

const WAVE_GRAPH_TTL_MS = 7 * 24 * 60 * 60 * 1000;
const YTMUSIC_SEARCH_URL = 'https://music.youtube.com/youtubei/v1/search?prettyPrint=false';
const YTMUSIC_NEXT_URL = 'https://music.youtube.com/youtubei/v1/next?prettyPrint=false';
const YTMUSIC_BROWSE_URL = 'https://music.youtube.com/youtubei/v1/browse?prettyPrint=false';

const SAD_HINTS = [
  'sad',
  'lonely',
  'tears',
  'cry',
  'rain',
  'broken',
  'miss',
  'goodbye',
  'empty',
  'hurt',
  'pain',
  'sorry',
  'melancholy',
  'ballad',
  'acoustic',
  'груст',
  'тоск',
  'боль',
  'слёз',
  'слез',
  'один',
  'дожд',
  'прощай',
  'пустот',
  'холод',
  'ночь',
  'осень',
];
const WORK_HINTS = [
  'ambient',
  'lofi',
  'lo-fi',
  'instrumental',
  'chill',
  'study',
  'focus',
  'flow',
  'theme',
  'soundtrack',
  'beat',
  'beats',
  'interlude',
  'synth',
  'deep',
];
const INSTRUMENTAL_HINTS = [
  'instrumental',
  'инструментал',
  'без слов',
  'piano',
  'ambient',
  'lo-fi',
  'lofi',
  'soundtrack',
  'original score',
  'ost',
  'interlude',
  'overture',
  'nocturne',
  'etude',
  'prelude',
  'beat',
  'type beat',
  'chillhop',
  'synthwave',
  'post-rock',
  'minimal',
  'orchestral',
];

function collectJsonNodes(root, key, out = []) {
  if (!root || typeof root !== 'object') return out;
  if (Array.isArray(root)) {
    for (const item of root) collectJsonNodes(item, key, out);
    return out;
  }
  if (root[key] && typeof root[key] === 'object') out.push(root[key]);
  for (const val of Object.values(root)) {
    if (val && typeof val === 'object') collectJsonNodes(val, key, out);
  }
  return out;
}

function ytRunsText(v) {
  return Array.isArray(v?.runs)
    ? v.runs
        .map((r) => r?.text || '')
        .join('')
        .trim()
    : '';
}

function parseMusicMapHtml(html, seedName) {
  const seedKey = artistKey(seedName || '');
  const out = [];
  const seen = new Set();
  const re = /<a[^>]*class=["']S["'][^>]*>([^<]+)<\/a>/gi;
  let match;
  let idx = 0;
  while ((match = re.exec(html)) !== null) {
    const decoded = match[1]
      .trim()
      .replace(/&amp;/g, '&')
      .replace(/&#39;/g, "'")
      .replace(/&quot;/g, '"');
    const k = artistKey(decoded);
    if (idx++ > 0 && k && k !== seedKey && !seen.has(k)) {
      seen.add(k);
      out.push(decoded);
    }
  }
  return out;
}

function isInstrumentalTrack(t) {
  const txt = `${t?.title || ''} ${t?.album || ''}`.toLowerCase();
  return INSTRUMENTAL_HINTS.some((h) => txt.includes(h));
}

function normalizeWaveSources(sources) {
  if (!sources || !sources.length) {
    return { deezer: true, ytmusic: true, playlists: true, musicmap: true };
  }
  const set = new Set(sources.map((s) => String(s).toLowerCase()));
  const out = {
    deezer: set.has('deezer'),
    ytmusic: set.has('ytmusic'),
    playlists: set.has('playlists'),
    musicmap: set.has('musicmap'),
  };
  if (!out.deezer && !out.ytmusic && !out.playlists && !out.musicmap) out.deezer = true;
  return out;
}

async function resolveArtistDeezer(name, excludeId) {
  if (!name?.trim()) return null;
  try {
    const res = await fetchDeezer(`/search/artist?q=${encodeURIComponent(name.trim())}&limit=3`, {
      priority: 'low',
    });
    const want = artistKey(name);
    for (const raw of res?.data || []) {
      const a = normalizeDeezerArtist(raw);
      if (a.id > 0 && a.id !== excludeId && artistKey(a.name) === want) return a;
    }
  } catch {}
  return null;
}

async function resolveTrackDeezer(title, artist) {
  try {
    const q = `${artist} ${title}`.trim();
    const res = await fetchDeezer(`/search/track?q=${encodeURIComponent(q)}&limit=4`, {
      priority: 'low',
    });
    const wantTitle = normText(title);
    const wantArtist = artistKey(artist);
    for (const raw of res?.data || []) {
      const t = normalizeDeezerTrack(raw);
      if (!t.id || noisePenalty(t.title, '') < 0) continue;
      const gt = normText(t.title);
      const ga = artistKey(t.artist);
      if (
        (gt === wantTitle || gt.includes(wantTitle) || wantTitle.includes(gt)) &&
        (ga === wantArtist || ga.includes(wantArtist) || wantArtist.includes(ga))
      ) {
        return t;
      }
    }
  } catch {}
  return null;
}

async function fetchYtMusicSignals(seed, db) {
  if (!seed?.id || !seed?.name?.trim()) return { neighbors: [], tracks: [] };
  const cachedNbrs =
    db?.getCachedGraphNeighborsBySource?.(seed.id, 'ytmusic', WAVE_GRAPH_TTL_MS) || [];
  const cacheKey = `ytmusic:artist:${seed.id}`;
  const cachedTracks = db?.getWaveRadioCache?.(cacheKey, WAVE_GRAPH_TTL_MS);
  if (cachedNbrs.length && Array.isArray(cachedTracks)) {
    return { neighbors: cachedNbrs, tracks: cachedTracks };
  }
  try {
    const context = {
      client: { clientName: 'WEB_REMIX', clientVersion: '1.20250401.01.00', hl: 'ru', gl: 'RU' },
    };
    const sr = await fetch(YTMUSIC_SEARCH_URL, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Origin: 'https://music.youtube.com' },
      body: JSON.stringify({ context, query: seed.name.trim() }),
      signal: AbortSignal.timeout(3000),
    });
    if (!sr.ok) return { neighbors: cachedNbrs, tracks: cachedTracks || [] };
    const sj = await sr.json();
    const watch = collectJsonNodes(sj, 'watchEndpoint').find(
      (w) => String(w?.videoId || '').length === 11,
    );
    const browse = collectJsonNodes(sj, 'browseEndpoint').find((b) =>
      String(b?.browseId || '').startsWith('UC'),
    );

    let tracks = Array.isArray(cachedTracks) ? cachedTracks : [];
    if (!Array.isArray(cachedTracks) && watch?.videoId) {
      const nr = await fetch(YTMUSIC_NEXT_URL, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Origin: 'https://music.youtube.com' },
        body: JSON.stringify({
          context,
          videoId: watch.videoId,
          playlistId: `RDAMVM${watch.videoId}`,
          isAudioOnly: true,
        }),
        signal: AbortSignal.timeout(3000),
      }).catch(() => null);
      if (nr?.ok) {
        const nj = await nr.json();
        const pairs = collectJsonNodes(nj, 'playlistPanelVideoRenderer')
          .map((r) => ({
            title: ytRunsText(r.title),
            artist: r.shortBylineText?.runs?.[0]?.text || r.longBylineText?.runs?.[0]?.text || '',
          }))
          .filter((p) => p.title && p.artist)
          .slice(0, 8);
        const resolved = await Promise.all(pairs.map((p) => resolveTrackDeezer(p.title, p.artist)));
        tracks = resolved.filter(Boolean);
        if (tracks.length) db?.saveWaveRadioCache?.(cacheKey, 'ytmusic', tracks);
      }
    }

    let neighbors = cachedNbrs;
    if (!neighbors.length && browse?.browseId) {
      const br = await fetch(YTMUSIC_BROWSE_URL, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Origin: 'https://music.youtube.com' },
        body: JSON.stringify({ context, browseId: browse.browseId }),
        signal: AbortSignal.timeout(3000),
      }).catch(() => null);
      if (br?.ok) {
        const bj = await br.json();
        const shelves = collectJsonNodes(bj, 'musicCarouselShelfRenderer').filter((sh) => {
          const h = ytRunsText(
            sh.header?.musicCarouselShelfBasicHeaderRenderer?.title,
          ).toLowerCase();
          return h.includes('also like') || h.includes('поклонникам') || h.includes('похожи');
        });
        const names = [];
        for (const sh of shelves) {
          for (const card of collectJsonNodes(sh, 'musicTwoRowItemRenderer')) {
            const n = ytRunsText(card.title);
            if (n) names.push(n);
          }
        }
        const resolved = await Promise.all(
          names.slice(0, 5).map((n) => resolveArtistDeezer(n, seed.id)),
        );
        neighbors = resolved.filter(Boolean).map((a, idx) => ({
          artist_id: a.id,
          name: a.name,
          picture_url: a.picture_url,
          weight: Math.max(0.55, 1.15 - idx * 0.08),
          source: 'ytmusic',
        }));
        if (neighbors.length) db?.saveGraphNeighbors?.(seed.id, 'ytmusic', neighbors);
      }
    }
    return { neighbors, tracks };
  } catch {
    return { neighbors: cachedNbrs, tracks: cachedTracks || [] };
  }
}

async function fetchPlaylistCooc(seed, db) {
  if (!seed?.id || !seed?.name?.trim()) return { neighbors: [], tracks: [] };
  const cachedNbrs =
    db?.getCachedGraphNeighborsBySource?.(seed.id, 'playlists', WAVE_GRAPH_TTL_MS) || [];
  const cacheKey = `playlists:artist:${seed.id}`;
  const cachedTracks = db?.getWaveRadioCache?.(cacheKey, WAVE_GRAPH_TTL_MS);
  if (cachedNbrs.length && Array.isArray(cachedTracks)) {
    return { neighbors: cachedNbrs, tracks: cachedTracks };
  }
  try {
    const search = await fetchDeezer(
      `/search/playlist?q=${encodeURIComponent(seed.name.trim())}&limit=8`,
      { priority: 'low' },
    );
    const pids = (search?.data || [])
      .filter((p) => p?.id > 0 && Number(p.nb_tracks) >= 8 && Number(p.nb_tracks) <= 250)
      .slice(0, 4)
      .map((p) => p.id);
    if (!pids.length) return { neighbors: [], tracks: [] };
    const lists = await Promise.all(
      pids.map((pid) =>
        fetchDeezer(`/playlist/${pid}/tracks?limit=50`, { priority: 'low' }).catch(() => ({
          data: [],
        })),
      ),
    );
    const artCo = new Map();
    const trkCo = new Map();
    for (const l of lists) {
      const tracks = (l?.data || [])
        .map(normalizeDeezerTrack)
        .filter((t) => t.id && noisePenalty(t.title, '') >= 0);
      const step = tracks.some((t) => t.artist_id === seed.id) ? 2 : 1;
      const seenA = new Set();
      const seenT = new Set();
      for (const t of tracks) {
        if (t.artist_id > 0 && t.artist_id !== seed.id && !seenA.has(t.artist_id)) {
          seenA.add(t.artist_id);
          const cur = artCo.get(t.artist_id) || { artist_id: t.artist_id, name: t.artist, cnt: 0 };
          cur.cnt += step;
          artCo.set(t.artist_id, cur);
        }
        if (t.artist_id !== seed.id && !seenT.has(t.id)) {
          seenT.add(t.id);
          const cur = trkCo.get(t.id) || { track: t, cnt: 0 };
          cur.cnt += step;
          trkCo.set(t.id, cur);
        }
      }
    }
    const neighbors = [...artCo.values()]
      .filter((x) => x.cnt >= 2)
      .sort((a, b) => b.cnt - a.cnt)
      .slice(0, 12)
      .map((x) => ({
        artist_id: x.artist_id,
        name: x.name,
        picture_url: '',
        weight: Math.min(1.5, 0.55 + x.cnt * 0.16),
        source: 'playlists',
      }));
    const tracks = [...trkCo.values()]
      .sort((a, b) => b.cnt - a.cnt)
      .slice(0, 14)
      .map((x) => x.track);
    if (neighbors.length) db?.saveGraphNeighbors?.(seed.id, 'playlists', neighbors);
    if (tracks.length) db?.saveWaveRadioCache?.(cacheKey, 'playlists', tracks);
    return { neighbors, tracks };
  } catch {
    return { neighbors: cachedNbrs, tracks: cachedTracks || [] };
  }
}

async function fetchMusicMapNeighbors(seed, db) {
  if (!seed?.id || !seed?.name?.trim()) return [];
  const cached =
    db?.getCachedGraphNeighborsBySource?.(seed.id, 'musicmap', WAVE_GRAPH_TTL_MS) || [];
  if (cached.length) return cached;
  try {
    const slug = seed.name.trim().split(/\s+/).join('+');
    const res = await fetch(`https://www.music-map.com/${encodeURIComponent(slug)}`, {
      signal: AbortSignal.timeout(2400),
    });
    if (!res.ok) return [];
    const html = await res.text();
    const names = parseMusicMapHtml(html, seed.name).slice(0, 5);
    const resolved = await Promise.all(names.map((n) => resolveArtistDeezer(n, seed.id)));
    const out = resolved.filter(Boolean).map((a, idx) => ({
      artist_id: a.id,
      name: a.name,
      picture_url: a.picture_url,
      weight: Math.max(0.45, 0.95 - idx * 0.08),
      source: 'musicmap',
    }));
    if (out.length) db?.saveGraphNeighbors?.(seed.id, 'musicmap', out);
    return out;
  } catch {
    return [];
  }
}

export async function getPersonalWave(
  userProfile = null,
  {
    excludeIds = [],
    mood = 'any',
    character = '',
    language = 'any',
    sessionLiked = [],
    sessionSkipped = [],
    sources = null,
    db = null,
  } = {},
) {
  const effChar = ['familiar', 'balance', 'discovery'].includes(character)
    ? character
    : mood === 'familiar'
      ? 'familiar'
      : mood === 'discovery'
        ? 'discovery'
        : 'balance';
  const effMood =
    mood === 'chill' || mood === 'calm'
      ? 'calm'
      : mood === 'energy' || mood === 'energetic'
        ? 'energetic'
        : mood === 'focus'
          ? 'focus'
          : mood === 'sad'
            ? 'sad'
            : mood === 'work'
              ? 'work'
              : 'any';
  const srcFlags = normalizeWaveSources(sources);

  const dislikedTracks = new Set(userProfile?.dislikedTrackIds || []);
  const dislikedArtists = new Set((userProfile?.dislikedArtistIds || []).map(Number));
  const now = Date.now();
  const servedIds = recentWaveServed.filter((e) => now - e.at < 20 * 60 * 1000).map((e) => e.id);
  const exclude = new Set([
    ...excludeIds.map(String),
    ...dislikedTracks,
    ...servedIds,
    ...(userProfile?.waveRecentTrackIds || []),
  ]);
  const likedSet = new Set(userProfile?.likedTrackIds || []);
  const recentSet = new Set((userProfile?.recentTrackIds || []).slice(0, 35));
  const sessionLikedSet = new Set(sessionLiked.map(Number));
  const sessionSkippedSet = new Set(sessionSkipped.map(Number));
  const fatigue = userProfile?.waveRecentArtistCounts || {};

  const seedArtists = (userProfile?.seedArtists || []).filter(
    (a) => a.id > 0 && !dislikedArtists.has(Number(a.id)),
  );
  const pool = seedArtists.map((a) => ({
    artist: a,
    w:
      (Math.pow(Math.max(1, a.weight || 1), 0.72) / (1 + 0.75 * Number(fatigue[a.id] || 0))) *
      (sessionLikedSet.has(a.id) ? 2.4 : sessionSkippedSet.has(a.id) ? 0.12 : 1),
  }));
  const sampled = [];
  while (sampled.length < 6 && pool.length) {
    const total = pool.reduce((s, p) => s + p.w, 0);
    let r = Math.random() * total;
    let pick = pool.length - 1;
    for (let i = 0; i < pool.length; i++) {
      r -= pool[i].w;
      if (r <= 0) {
        pick = i;
        break;
      }
    }
    sampled.push(pool.splice(pick, 1)[0].artist);
  }

  const [radioLists, relLists, ytLists, plLists, mmLists, seedTops, instLists] = await Promise.all([
    srcFlags.deezer
      ? Promise.all(
          sampled.slice(0, 4).map((s) =>
            fetchDeezer(`/artist/${s.id}/radio?limit=35`, { priority: 'normal' })
              .then((res) => ({ seed: s, data: res?.data || [] }))
              .catch(() => ({ seed: s, data: [] })),
          ),
        )
      : Promise.resolve([]),
    srcFlags.deezer
      ? Promise.all(
          sampled.slice(0, 5).map((s) =>
            fetchDeezer(`/artist/${s.id}/related?limit=12`, { priority: 'normal' })
              .then((res) => ({ seed: s, data: res?.data || [] }))
              .catch(() => ({ seed: s, data: [] })),
          ),
        )
      : Promise.resolve([]),
    srcFlags.ytmusic
      ? Promise.all(
          sampled
            .slice(0, 2)
            .map((s) => fetchYtMusicSignals(s, db).then((r) => ({ seed: s, ...r }))),
        )
      : Promise.resolve([]),
    srcFlags.playlists
      ? Promise.all(
          sampled.slice(0, 2).map((s) => fetchPlaylistCooc(s, db).then((r) => ({ seed: s, ...r }))),
        )
      : Promise.resolve([]),
    srcFlags.musicmap
      ? Promise.all(
          sampled
            .slice(0, 2)
            .map((s) => fetchMusicMapNeighbors(s, db).then((nbrs) => ({ seed: s, nbrs }))),
        )
      : Promise.resolve([]),
    effChar === 'discovery'
      ? Promise.resolve([])
      : Promise.all(
          sampled.slice(0, 3).map((s) =>
            fetchArtistTopTracks(s.id, 25, { priority: 'normal' })
              .then((list) => ({ seed: s, data: list }))
              .catch(() => ({ seed: s, data: [] })),
          ),
        ),
    language === 'instrumental'
      ? Promise.all(
          sampled.slice(0, 3).map((s) =>
            fetchDeezer(
              `/search/track?q=${encodeURIComponent((s.name || 'ambient') + ' instrumental')}&limit=12`,
              {
                priority: 'normal',
              },
            )
              .then((res) => ({ seed: s, data: res?.data || [] }))
              .catch(() => ({ seed: s, data: [] })),
          ),
        )
      : Promise.resolve([]),
  ]);

  const seedSet = new Set(seedArtists.map((a) => a.id));
  const relAgg = new Map();
  const absorbNbr = (aid, via, srcTag, weight = 1) => {
    if (aid <= 0 || dislikedArtists.has(aid) || sessionSkippedSet.has(aid)) return;
    if (effChar === 'discovery' && seedSet.has(aid)) return;
    const cur = relAgg.get(aid) || {
      id: aid,
      overlap: 0,
      weight: 0,
      sources: new Set(),
      via: via || '',
    };
    cur.overlap++;
    cur.weight += weight;
    cur.sources.add(srcTag);
    relAgg.set(aid, cur);
  };
  for (const { seed, data } of relLists) {
    for (const raw of data) absorbNbr(Number(raw?.id || 0), seed.name, 'deezer', 1);
  }
  for (const { seed, neighbors } of ytLists) {
    for (const n of neighbors || [])
      absorbNbr(Number(n.artist_id || 0), seed.name, 'ytmusic', n.weight || 1);
  }
  for (const { seed, neighbors } of plLists) {
    for (const n of neighbors || [])
      absorbNbr(Number(n.artist_id || 0), seed.name, 'playlists', n.weight || 1);
  }
  for (const { seed, nbrs } of mmLists) {
    for (const n of nbrs || [])
      absorbNbr(Number(n.artist_id || 0), seed.name, 'musicmap', n.weight || 0.9);
  }

  const topNeighbors = [...relAgg.values()]
    .map((n) => ({
      ...n,
      jitterScore:
        n.overlap * 2 + n.weight + Math.max(0, n.sources.size - 1) * 1.85 + Math.random(),
    }))
    .sort((a, b) => b.jitterScore - a.jitterScore)
    .slice(0, effChar === 'discovery' ? 6 : 4);
  const nbrTops = await Promise.all(
    topNeighbors.map((n) =>
      fetchArtistTopTracks(n.id, 15, { priority: 'normal' })
        .then((list) => ({ n, data: list }))
        .catch(() => ({ n, data: [] })),
    ),
  );

  const candidates = [];
  const byId = new Map();
  const push = (t, score, srcTags, reason) => {
    if (!t?.id || exclude.has(t.id) || recentSet.has(t.id)) return;
    if (dislikedArtists.has(Number(t.artist_id))) return;
    if (effChar === 'discovery' && (likedSet.has(t.id) || seedSet.has(Number(t.artist_id)))) return;
    if (
      language === 'ru' &&
      !hasCyrillic(t.title) &&
      !hasCyrillic(t.artist) &&
      !RU_ARTIST_IDS.has(t.artist_id)
    )
      return;
    if (
      language === 'foreign' &&
      (hasCyrillic(t.title) || hasCyrillic(t.artist) || RU_ARTIST_IDS.has(t.artist_id))
    )
      return;
    const existing = byId.get(t.id);
    if (existing) {
      for (const st of srcTags) existing.sources.add(st);
      if (score > existing.baseScore) existing.baseScore = score;
      if (existing.sources.size >= 2) {
        existing.track.wave_reason = 'Рекомендовано сразу несколькими источниками';
      }
      return;
    }
    let moodAdj = 0;
    const titleLower = String(t.title || '').toLowerCase();
    if (effMood === 'sad' && SAD_HINTS.some((h) => titleLower.includes(h))) moodAdj += 2.0;
    if (effMood === 'work' && WORK_HINTS.some((h) => titleLower.includes(h))) moodAdj += 1.6;
    if (language === 'instrumental') moodAdj += isInstrumentalTrack(t) ? 4.0 : -4.2;

    const entry = {
      track: { ...t, wave_reason: reason },
      baseScore: score + moodAdj,
      sources: new Set(srcTags),
      jitter: Math.random() * 1.6,
    };
    byId.set(t.id, entry);
    candidates.push(entry);
  };

  if (effChar !== 'discovery') {
    for (const t of (userProfile?.forgottenFavorites || []).slice(0, 8)) {
      push(t, 2.8, ['library'], 'Давно не слушали');
    }
  }
  for (const { seed, data } of radioLists) {
    for (const raw of data) {
      push(
        normalizeDeezerTrack(raw),
        2.4,
        ['deezer'],
        seed.name ? `Похоже на ${seed.name}` : 'В стиле вашего вкуса',
      );
    }
  }
  for (const { seed, tracks } of ytLists) {
    for (const t of tracks || []) {
      push(t, 2.75, ['ytmusic'], seed.name ? `Микс по ${seed.name}` : 'Нейромикс YouTube Music');
    }
  }
  for (const { seed, tracks } of plLists) {
    for (const t of tracks || []) {
      push(
        t,
        2.55,
        ['playlists'],
        seed.name ? `В плейлистах с ${seed.name}` : 'Из плейлистов слушателей',
      );
    }
  }
  for (const { n, data } of nbrTops) {
    const srcArr = [...n.sources];
    for (const raw of data) {
      push(
        normalizeDeezerTrack(raw),
        2.1 + Math.min(3, n.overlap) * 0.5,
        srcArr,
        srcArr.length >= 2
          ? 'Совпадение по нескольким источникам'
          : n.overlap >= 2
            ? 'Совпадает с несколькими вашими артистами'
            : n.via
              ? `Рядом с ${n.via}`
              : 'Новое открытие',
      );
    }
  }
  for (const { seed, data } of seedTops) {
    data.forEach((raw, idx) => {
      push(
        normalizeDeezerTrack(raw),
        idx >= 4 ? 2.3 : 1.7,
        ['deezer'],
        seed.name ? `От ${seed.name}` : 'Из ваших артистов',
      );
    });
  }
  for (const { seed, data } of instLists) {
    for (const raw of data) {
      push(
        normalizeDeezerTrack(raw),
        2.8,
        ['deezer'],
        seed.name ? `Инструментал · ${seed.name}` : 'Инструментальная подборка',
      );
    }
  }

  for (const c of candidates) {
    c.score = c.baseScore + Math.max(0, c.sources.size - 1) * 1.45 + c.jitter;
  }
  candidates.sort((a, b) => b.score - a.score);
  const out = [];
  const artCount = new Map();
  const artLast = new Map();
  for (const c of candidates) {
    if (out.length >= 24) break;
    const aid = Number(c.track.artist_id || 0);
    if (aid > 0) {
      if ((artCount.get(aid) || 0) >= 2) continue;
      if (artLast.has(aid) && out.length - artLast.get(aid) < 5) continue;
      artCount.set(aid, (artCount.get(aid) || 0) + 1);
      artLast.set(aid, out.length);
    }
    out.push(c.track);
  }
  rememberWaveServed(out.map((t) => t.id));
  return {
    character: effChar,
    mood: effMood === 'any' && mood ? mood : effMood,
    language,
    sources: Object.entries(srcFlags)
      .filter(([, on]) => on)
      .map(([k]) => k),
    personalized: seedArtists.length > 0,
    basis_artists: sampled
      .map((s) => s.name)
      .filter(Boolean)
      .slice(0, 4),
    tracks: out,
  };
}

export async function getArtist(artistId) {
  const id = Number(artistId);
  if (!Number.isFinite(id) || id <= 0) {
    throw Object.assign(new Error('Invalid artist id'), { status: 400 });
  }
  const artistRequest = fetchDeezer(`/artist/${id}`, { priority: 'high' });
  const [artistRaw, topRaw, albumsRaw, relatedRaw, searchRaw] = await Promise.all([
    artistRequest,
    fetchDeezer(`/artist/${id}/top?limit=25`, { priority: 'high' }).catch(() => ({ data: [] })),
    fetchDeezer(`/artist/${id}/albums?limit=100`, { priority: 'normal' }).catch(() => ({
      data: [],
    })),
    fetchDeezer(`/artist/${id}/related?limit=10`, { priority: 'low' }).catch(() => ({ data: [] })),
    artistRequest
      .then((a) =>
        fetchDeezer('/search/track?q=' + encodeURIComponent(a.name) + '&limit=100', {
          priority: 'normal',
        }),
      )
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
    ? albumsRaw.data
        .map((a) =>
          normalizeDeezerAlbum({
            ...a,
            artist: a.artist?.name ? a.artist : { id: artist.id, name: artist.name },
          }),
        )
        .sort((a, b) => String(b.release_date || '').localeCompare(String(a.release_date || '')))
    : [];
  const related = Array.isArray(relatedRaw?.data) ? relatedRaw.data.map(normalizeDeezerArtist) : [];

  const found = (searchRaw.data || []).map(normalizeDeezerTrack);
  const belongs = (t) => t.artist_id === id || t.contributors.some((a) => a.id === id);
  // A name match alone is insufficient evidence of a guest appearance.
  const guests = found.filter((t) => !belongs(t)).slice(0, 5);
  const details = await Promise.all(guests.map((t) => getTrack(t.id).catch(() => null)));
  const confirmed = new Map(details.filter(Boolean).map((t) => [t.id, t]));
  const extraTracks = found
    .map((t) => confirmed.get(t.id) || t)
    .filter(belongs)
    .sort((a, b) => getTrackRank(b) - getTrackRank(a));
  const tracks = uniqueRecordings([...topTracks, ...extraTracks]);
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
  const raw = await fetchDeezer(`/album/${id}`, { priority: 'high' });
  const album = normalizeDeezerAlbum(raw);
  const albumMeta = {
    id: raw.id,
    title: raw.title,
    cover_xl: raw.cover_xl,
    cover_big: raw.cover_big,
    cover_medium: raw.cover_medium,
  };
  const tracks = Array.isArray(raw?.tracks?.data)
    ? raw.tracks.data.map((t, index) =>
        normalizeDeezerTrack({
          ...t,
          disk_number: t.disk_number ?? t.disc_number ?? 1,
          track_position: t.track_position ?? index + 1,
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
  const raw = await fetchDeezer(`/track/${numId}`, { priority: 'high' });
  return normalizeDeezerTrack(raw);
}
