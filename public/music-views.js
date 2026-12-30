import { artworkSize, getTrackArtists } from './ym-player-engine.js';
import { libraryMatcher } from './artist-search.js';
import { selectPillButton, syncTabPill } from './ym-tab-pill.js';
// Redesigned Catalog Search, Artist/Album/Playlist Detail Views, Listener Library, Mode Picker & Source Switcher.
import { iconMarkup } from './icons.js';
import { createQuickSearchPalette } from './quick-search.js';
import { WaveVisualizer } from './ym-wave.js';
import { openArtistPicker } from './artist-picker.js';
import { openExternalImportModal } from './external-import.js';
import { openCoverViewer } from './cover-viewer.js';

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function fmtDur(sec) {
  const n = Math.max(0, Math.round(Number(sec) || 0));
  const m = Math.floor(n / 60);
  const s = n % 60;
  return `${m}:${String(s).padStart(2, '0')}`;
}

function collectionDuration(tracks) {
  const seconds = Math.round(
    tracks.reduce((sum, t) => sum + Math.max(0, Number(t.duration_sec) || 0), 0),
  );
  if (!seconds) return '';
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (!hours && !minutes) return ' · ' + seconds + ' с';
  return (
    ' · ' + [hours ? hours + ' ч' : '', minutes ? minutes + ' мин' : ''].filter(Boolean).join(' ')
  );
}

function pluralTracks(n) {
  const mod100 = n % 100;
  const mod10 = n % 10;
  if (mod100 >= 11 && mod100 <= 14) return `${n} треков`;
  if (mod10 === 1) return `${n} трек`;
  if (mod10 >= 2 && mod10 <= 4) return `${n} трека`;
  return `${n} треков`;
}

export function normalizeCatalogSource(source) {
  const s = String(source || '').trim().toLowerCase();
  if (!s) return '';
  if (s === 'youtube' || s === 'ytmusic' || s === 'yt') return 'ytmusic';
  if (s === 'apple' || s === 'itunes' || s === 'it') return 'itunes';
  if (s === 'yandex' || s === 'ym') return 'yandex';
  if (s === 'soundcloud' || s === 'sc') return 'soundcloud';
  if (s === 'deezer' || s === 'dz') return 'deezer';
  if (s === 'local') return 'local';
  return s;
}

export function pluralMonthlyListeners(n) {
  const num = Math.max(0, Math.round(Number(n) || 0));
  const formatted = num.toLocaleString('ru-RU');
  const mod100 = num % 100;
  const mod10 = num % 10;
  const noun =
    mod100 >= 11 && mod100 <= 14
      ? 'слушателей'
      : mod10 === 1
        ? 'слушатель'
        : mod10 >= 2 && mod10 <= 4
          ? 'слушателя'
          : 'слушателей';
  return `${formatted} ${noun} за месяц`;
}

export function formatArtistStatsSubtitle(artist) {
  if (!artist || typeof artist !== 'object') return '';
  const src = String(artist.monthly_listeners_source || '').trim();
  const label = String(artist.monthly_listeners_label || '').trim();
  if (label) {
    if (src && !label.toLowerCase().includes(src.toLowerCase())) {
      return `${label} · ${src}`;
    }
    return label;
  }
  const count = Number(artist.monthly_listeners);
  if (Number.isSafeInteger(count) && count > 0) {
    return [pluralMonthlyListeners(count), src].filter(Boolean).join(' · ');
  }
  return '';
}

export function shouldShowTrackSourceChip(
  track,
  { primarySource = '', showSourceChip = null } = {},
) {
  if (!track || typeof track !== 'object') return '';
  const altSources = Array.isArray(track.alternate_sources) ? track.alternate_sources : [];
  if (altSources.length > 1) return 'multi';
  if (showSourceChip === true) return 'single';
  if (showSourceChip === false) return '';
  if (track.release_tier === 'unverified') return 'single';
  const trackSrc = normalizeCatalogSource(track.source);
  const pageSrc = normalizeCatalogSource(primarySource);
  if (!trackSrc || ['yandex', 'local', 'deezer', 'unknown'].includes(trackSrc)) {
    return '';
  }
  if (pageSrc && trackSrc === pageSrc) {
    return '';
  }
  return 'single';
}

export function trackDedupeKey(track) {
  if (!track || typeof track !== 'object') return '';
  const title = String(track.title || '')
    .toLowerCase()
    .replace(/ё/g, 'е')
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim();
  const ver = String(track.version_tag || '').toLowerCase().trim();
  const dur = Math.round((Number(track.duration_sec) || 0) / 3);
  return title ? `${title}|${ver}|${dur}` : '';
}

export function jobToMusicTrack(job) {
  return {
    id: job.id,
    source: 'local',
    deezer_id: 0,
    title: job.track || job.title || 'Без названия',
    artist: job.artist || (job.service === 'soundcloud' ? 'SoundCloud' : 'Локальный файл'),
    artist_id: 0,
    contributors: job.artist ? [{ id: 0, name: job.artist }] : [],
    album: job.album || '',
    album_id: 0,
    duration_sec: Number(job.duration || 0),
    cover_url: job.cover ? `/api/cover/${job.id}` : '',
    isrc: '',
    is_explicit: false,
    source_url: job.url || '',
    job_id: job.id,
    cached: true,
    _localJob: job,
  };
}

export function createMusicPlatformController({
  api,
  engine,
  getLocalJobs,
  onPlayTrack,
  onOpenPlaylistMenu,
  onOpenSongActions,
  onDownloadTrack,
  getDownloadOptions,
  onRefreshLocal,
  onToast,
  onSidebarPlaylistsChanged,
  onShowPage,
  onNavigateBack,
  onModeChanged,
  onLikesChanged,
  onLyricsOffsetsSynced,
  onOpenOriginal,
}) {
  const state = {
    mode: 'listener',
    searchSource: 'catalog', // 'catalog' | 'youtube' | 'soundcloud'
    catalogType: 'all', // 'all' | 'tracks' | 'artists' | 'albums'
    query: '',
    charts: null,
    homeGenre: 0,
    homeShowAllTracks: false,
    homeFeeds: new Map(),
    homeMix: null,
    homeMixKey: '',
    searchData: null,
    libraryTab: 'tracks', // 'tracks' | 'playlists' | 'albums' | 'artists' | 'history'
    libraryQuery: '',
    offlineOnly: false,
    favoritesQuery: '',
    favoritesOfflineOnly: false,
    favoritesSort: 'recent', // 'recent' | 'title' | 'artist' | 'duration'
    libraryHistoryExpanded: false,
    waveCharacter: 'balance', // 'familiar' | 'balance' | 'discovery'
    waveMood: 'any', // 'any' | 'calm' | 'energetic' | 'focus'
    waveLanguage: 'any', // 'any' | 'ru' | 'foreign'
    waveTunerOpen: false,
    waveSessionId: '',
    waveBasisArtists: [],
    wavePersonalized: false,
    waveSeedPlaylistId: '',
    waveSeedPlaylistTitle: '',
    waveSeedArtistId: 0,
    waveSeedArtistName: '',
    waveSessionLikedArtists: new Set(),
    waveSessionSkippedArtists: new Set(),
    waveLoading: false,
    playlistSort: 'custom', // 'custom' | 'added_desc' | 'added_asc' | 'title' | 'artist' | 'duration'
    playlistFilter: '',
    playlistSelectMode: false,
    playlistSelectedIds: new Set(),
    library: {
      favorites: [],
      savedTracks: [],
      playlists: [],
      savedAlbums: [],
      followedArtists: [],
      tasteArtists: [],
      history: [],
      searchHistory: [],
      dislikes: [],
      cachedIds: [],
      pinnedCacheIds: [],
    },
    offlineMode: localStorage.getItem('ym.offline_mode') === 'true',
    detail: null, // { kind: 'artist'|'album'|'playlist'|'catalog-playlist', id, data, backPage }
    activePlaylistId: '',
  };

  const trackRegistry = new Map();
  let libraryRequest = 0;
  let searchTimer = 0;
  let searchAbort = null;
  let homeFeedRequest = 0;
  let homeFeedAbort = null;
  let homeMixRequest = 0;
  let waveVisualizer = null;
  let artistSupplementsAbort = null;
  let artistTracksAbort = null;
  let artistTracksLiveQueue = [];

  function abortArtistSupplements() {
    artistSupplementsAbort?.abort();
    artistSupplementsAbort = null;
  }

  function abortArtistTracksLoad() {
    artistTracksAbort?.abort();
    artistTracksAbort = null;
  }

  function abortArtistBackgroundWork() {
    abortArtistSupplements();
    abortArtistTracksLoad();
  }

  window.addEventListener('cloud-tuning', () => {
    restoreTuning();
    syncWaveHeroUI();
    if (engine.context === 'wave' && engine.current && !state.offlineMode) changeWaveFilters();
  });
  restoreTuning();
  function restoreTuning() {
  try {
    const savedWave = JSON.parse(localStorage.getItem('wave-settings') || 'null');
    if (savedWave && typeof savedWave === 'object') {
      if (['familiar', 'balance', 'discovery'].includes(savedWave.character)) {
        state.waveCharacter = savedWave.character;
      }
      if (['any', 'calm', 'energetic', 'focus', 'sad', 'work'].includes(savedWave.mood)) {
        state.waveMood = savedWave.mood;
      }
      if (['any', 'ru', 'foreign', 'instrumental'].includes(savedWave.language)) {
        state.waveLanguage = savedWave.language;
      }
    }
  } catch {}

  }
  function saveWaveSettings() {
    try {
      localStorage.setItem(
        'wave-settings',
        JSON.stringify({
          character: state.waveCharacter,
          mood: state.waveMood,
          language: state.waveLanguage,
        }),
      );
    } catch {}
  }

  function getActiveWavePresetId() {
    if (state.waveLanguage !== 'any') return 'custom';
    if (state.waveCharacter === 'balance' && state.waveMood === 'any') return 'mix';
    if (state.waveCharacter === 'discovery' && state.waveMood === 'any') return 'discovery';
    if (state.waveCharacter === 'familiar' && state.waveMood === 'any') return 'familiar';
    if (state.waveCharacter === 'balance' && state.waveMood === 'calm') return 'calm';
    if (state.waveCharacter === 'balance' && state.waveMood === 'energetic') return 'energetic';
    if (state.waveCharacter === 'balance' && state.waveMood === 'focus') return 'focus';
    if (state.waveCharacter === 'balance' && state.waveMood === 'sad') return 'sad';
    if (state.waveCharacter === 'balance' && state.waveMood === 'work') return 'work';
    return 'custom';
  }

  function getWavePaletteKey() {
    if (state.waveMood && state.waveMood !== 'any') return state.waveMood;
    if (state.waveCharacter === 'discovery') return 'discovery';
    if (state.waveCharacter === 'familiar') return 'familiar';
    return 'balance';
  }

  function isWaveActive() {
    return engine.context === 'wave' || engine.context === 'wave-offline';
  }

  function waveFootnoteHtml() {
    const cur = engine.current;
    const playingWave = isWaveActive() && Boolean(cur);
    if (state.waveLoading) {
      return 'Подбираем свежие треки для вашей волны…';
    }
    if (playingWave) {
      const plPrefix = state.waveSeedPlaylistTitle
        ? `По плейлисту «${esc(state.waveSeedPlaylistTitle)}» · `
        : '';
      const reason = cur.wave_reason ? ` · ${esc(cur.wave_reason)}` : '';
      return `${plPrefix}<strong>${esc(cur.title)}</strong> — ${esc(cur.artist)}${reason}`;
    }
    const labels = [];
    if (state.waveCharacter === 'discovery') labels.push('Новое');
    else if (state.waveCharacter === 'familiar') labels.push('Знакомое');
    if (state.waveMood === 'calm') labels.push('Спокойно');
    else if (state.waveMood === 'energetic') labels.push('Бодро');
    else if (state.waveMood === 'focus') labels.push('Фокус');
    else if (state.waveMood === 'sad') labels.push('Грустно');
    else if (state.waveMood === 'work') labels.push('Для работы');
    if (state.waveLanguage === 'ru') labels.push('Русский');
    else if (state.waveLanguage === 'foreign') labels.push('Иностранный');
    else if (state.waveLanguage === 'instrumental') labels.push('Без слов');

    const basis = state.waveBasisArtists.length
      ? state.waveBasisArtists
      : (state.library.tasteArtists || [])
          .slice(0, 3)
          .map((a) => a.name)
          .filter(Boolean);

    if (labels.length && basis.length) {
      return `${esc(labels.join(' · '))} · на основе ${esc(basis.slice(0, 3).join(', '))}`;
    }
    if (labels.length) {
      return `Настройка потока: ${esc(labels.join(' · '))}`;
    }
    if (basis.length) {
      return `Подстраивается под ваш вкус · ${esc(basis.slice(0, 3).join(', '))}`;
    }
    if (state.library.favorites.length || state.library.history.length) {
      return 'Подстраивается под ваш вкус · каждый запуск — новые треки';
    }
    return 'Знакомимся с вашим вкусом · лайкайте треки или выберите исполнителей';
  }

  function syncWaveHeroUI() {
    if (!homeRoot) return;
    const hero = homeRoot.querySelector('.ym-wave-hero');
    if (!hero) return;
    hero.dataset.waveMood = state.waveMood || 'any';
    const playingWave = isWaveActive() && (engine.playing || (engine.loading && !engine.paused));
    const hasWaveTrack = isWaveActive() && Boolean(engine.current);

    const playBtn = hero.querySelector('#home-start-wave');
    if (playBtn) {
      playBtn.disabled = Boolean(state.waveLoading);
      playBtn.classList.toggle('is-paused', !playingWave);
      const glyph = playingWave ? 'pause' : 'play';
      if (playBtn.dataset.glyph !== glyph) {
        playBtn.dataset.glyph = glyph;
        playBtn.innerHTML = iconMarkup(glyph);
      }
      playBtn.setAttribute('aria-label', playingWave ? 'Пауза Моей волны' : 'Включить Мою волну');
    }

    const prevBtn = hero.querySelector('#wave-ctrl-prev');
    const nextBtn = hero.querySelector('#wave-ctrl-next');
    const dislikeBtn = hero.querySelector('#wave-ctrl-dislike');
    if (prevBtn) prevBtn.disabled = !hasWaveTrack;
    if (nextBtn) nextBtn.disabled = !hasWaveTrack;
    if (dislikeBtn) {
      dislikeBtn.hidden = !hasWaveTrack;
      dislikeBtn.disabled = !hasWaveTrack;
    }

    const footnote = hero.querySelector('#wave-hero-footnote');
    if (footnote) {
      const html = waveFootnoteHtml();
      if (footnote.innerHTML !== html) footnote.innerHTML = html;
    }

    const activePreset = getActiveWavePresetId();
    for (const chip of hero.querySelectorAll('[data-wave-preset]')) {
      const act = chip.dataset.wavePreset === activePreset;
      chip.classList.toggle('active', act);
      chip.setAttribute('aria-pressed', String(act));
    }
    const tuneBtn = hero.querySelector('#wave-tune-toggle');
    if (tuneBtn) {
      const isCustom =
        !['mix', 'discovery', 'familiar'].includes(activePreset) || state.waveLanguage !== 'any';
      tuneBtn.classList.toggle('has-custom', isCustom);
      tuneBtn.setAttribute('aria-expanded', String(state.waveTunerOpen));
    }
    const tuner = hero.querySelector('#wave-tuner-panel');
    if (tuner) {
      tuner.hidden = !state.waveTunerOpen;
      for (const b of tuner.querySelectorAll('[data-wave-tuner-preset]')) {
        const act = b.dataset.waveTunerPreset === activePreset;
        b.classList.toggle('active', act);
        b.setAttribute('aria-pressed', String(act));
      }
      for (const b of tuner.querySelectorAll('[data-wave-char]')) {
        const act = b.dataset.waveChar === state.waveCharacter;
        b.classList.toggle('active', act);
        b.setAttribute('aria-pressed', String(act));
      }
      for (const b of tuner.querySelectorAll('[data-wave-mood-axis]')) {
        const act = b.dataset.waveMoodAxis === state.waveMood;
        b.classList.toggle('active', act);
        b.setAttribute('aria-pressed', String(act));
      }
      for (const b of tuner.querySelectorAll('[data-wave-lang]')) {
        const act = b.dataset.waveLang === state.waveLanguage;
        b.classList.toggle('active', act);
        b.setAttribute('aria-pressed', String(act));
      }
    }
  }
  document.addEventListener('pointerdown', (e) => {
    if (!state.waveTunerOpen) return;
    const target = e.target instanceof Element ? e.target : null;
    if (target?.closest('#wave-tuner-panel, #wave-tune-toggle')) return;
    state.waveTunerOpen = false;
    syncWaveHeroUI();
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && state.waveTunerOpen && !homeRoot?.hidden) {
      state.waveTunerOpen = false;
      syncWaveHeroUI();
      homeRoot?.querySelector('#wave-tune-toggle')?.focus();
    }
  });

  document.addEventListener(
    'error',
    (event) => {
      const img = event.target;
      if (!(img instanceof HTMLImageElement)) return;
      const frame = img.parentElement;
      if (!frame?.matches('.music-track-cover,.top-result-art,.catalog-card-art,.detail-cover'))
        return;
      const glyph = frame.closest('[data-open-artist]') ? 'circle-user-round' : 'disc-3';
      img.insertAdjacentHTML('beforebegin', iconMarkup(glyph));
      img.remove();
    },
    true,
  );

  let homeRoot = null;
  let favoritesRoot = null;
  let catalogRoot = null;
  let detailRoot = null;
  let listenerLibraryRoot = null;

  function registerTracks(list = []) {
    for (const t of list) {
      if (t?.id) {
        const credits = checked.get(t.id);
        if (credits?.length && credits.length > (t.contributors?.length || 0))
          t.contributors = credits;
        trackRegistry.set(t.id, t);
      }
    }
    return list;
  }

  // Collections are replaced on refresh. Index each version once, even for long lists.
  const indexes = new WeakMap();
  function indexById(items) {
    if (!indexes.has(items)) indexes.set(items, new Map(items.map((item) => [item.id, item])));
    return indexes.get(items);
  }
  function cachedSet() {
    const ids = state.library.cachedIds;
    if (!indexes.has(ids)) indexes.set(ids, new Set(ids));
    return indexes.get(ids);
  }
  function pinnedCacheSet() {
    const ids = state.library.pinnedCacheIds || [];
    if (!indexes.has(ids)) indexes.set(ids, new Set(ids));
    return indexes.get(ids);
  }

  function getTrackStorageState(track) {
    if (!track) return 'library';
    const localId = track.job_id || (track.source === 'local' ? track.id : null);
    const job = localId && indexById(getLocalJobs()).get(localId);
    if (job && job.status === 'done' && !job.deletedAt && !job.missing) return 'downloaded';
    if (pinnedCacheSet().has(track.id)) return 'downloaded';
    if (cachedSet().has(track.id)) return 'cached';
    return 'library';
  }

  function isTrackDownloaded(track) {
    return getTrackStorageState(track) === 'downloaded';
  }

  function isTrackOffline(track) {
    const s = getTrackStorageState(track);
    return s === 'downloaded' || s === 'cached';
  }

  function dedupeCanonicalTracks(catalogTracks = [], localTracks = []) {
    const byId = new Map();
    const linkedJobIds = new Set();
    const localById = new Map();
    for (const lt of localTracks) {
      if (lt?.id) localById.set(lt.id, lt);
    }
    const result = [];
    for (const ct of catalogTracks) {
      if (!ct?.id || byId.has(ct.id)) continue;
      if (ct.job_id && linkedJobIds.has(ct.job_id)) continue;
      const linkedLocal = ct.job_id ? localById.get(ct.job_id) : null;
      const merged = linkedLocal
        ? {
            ...ct,
            job_id: linkedLocal.job_id || linkedLocal.id,
            is_favorite: Boolean(ct.is_favorite || linkedLocal.favorite || linkedLocal.is_favorite),
            cached: Boolean(ct.cached || linkedLocal.cached),
            duration_sec: ct.duration_sec || linkedLocal.duration_sec || 0,
            cover_url: ct.cover_url || linkedLocal.cover_url || '',
          }
        : ct;
      byId.set(merged.id, merged);
      if (merged.job_id) linkedJobIds.add(merged.job_id);
      result.push(merged);
    }
    for (const lt of localTracks) {
      if (!lt?.id || byId.has(lt.id) || linkedJobIds.has(lt.id)) continue;
      byId.set(lt.id, lt);
      result.push(lt);
    }
    return result;
  }

  function isOfflineModeEnabled() {
    return Boolean(state.offlineMode);
  }

  function setOfflineMode(enabled) {
    state.offlineMode = Boolean(enabled);
    localStorage.setItem('ym.offline_mode', String(state.offlineMode));
    document.body.classList.toggle('offline-mode', state.offlineMode);
    for (const btn of document.querySelectorAll('[data-offline-mode-toggle]')) {
      btn.classList.toggle('active', state.offlineMode);
      btn.setAttribute('aria-pressed', String(state.offlineMode));
    }
    onToast?.(
      state.offlineMode
        ? 'Офлайн-режим включён — играют только доступные локально треки'
        : 'Офлайн-режим выключен',
    );
    renderListenerLibrary();
    renderFavoritesPage();
  }

  function isSaved(track) {
    return indexById(state.library.savedTracks).has(track.id);
  }
  async function toggleSaved(track) {
    const saved = isSaved(track);
    const mode = state.mode;
    try {
      await api(
        '/api/music/saved/' + encodeURIComponent(track.id),
        saved
          ? { method: 'DELETE' }
          : {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ track }),
            },
      );
      if (mode !== state.mode) return;
      await refreshMusicLibrary();
      onToast?.(saved ? 'Трек убран из сохранённых' : 'Трек сохранён в библиотеке');
    } catch (error) {
      onToast?.(error.message);
    }
  }

  function isTrackLiked(track) {
    if (!track) return false;
    const localId = track.job_id || (track.source === 'local' ? track.id : null);
    const local = localId ? indexById(getLocalJobs()).get(localId) : null;
    if (track.source === 'local' || track._localJob) {
      return Boolean(local?.favorite || indexById(state.library.favorites).has(track.id));
    }
    return Boolean(indexById(state.library.favorites).has(track.id) || local?.favorite);
  }

  function playlistsForTrack(trackId) {
    if (!trackId) return [];
    const lists = state.library.playlists;
    if (!indexes.has(lists)) {
      const byTrack = new Map();
      for (const playlist of lists) {
        for (const track of playlist.tracks || []) {
          if (!track?.id) continue;
          if (!byTrack.has(track.id)) byTrack.set(track.id, []);
          const entries = byTrack.get(track.id);
          if (entries.at(-1) !== playlist) entries.push(playlist);
        }
      }
      indexes.set(lists, byTrack);
    }
    return indexes.get(lists).get(trackId) || [];
  }

  function syncRowPlaylists() {
    for (const btn of document.querySelectorAll('.music-row-btn[data-add-playlist]')) {
      const id = btn.dataset.addPlaylist;
      const inPlaylists = playlistsForTrack(id);
      const saved = indexById(state.library.savedTracks).has(id);
      const active = inPlaylists.length > 0 || saved;
      btn.classList.toggle('in-playlist', active);
      const glyph = inPlaylists.length > 0 ? 'check' : 'plus';
      if (btn.dataset.glyph !== glyph) {
        btn.dataset.glyph = glyph;
        btn.innerHTML = iconMarkup(glyph);
      }
      btn.title = inPlaylists.length
        ? `В плейлистах: ${inPlaylists.map((p) => p.title).join(', ')}`
        : saved
          ? 'Сохранено в библиотеке · добавить в плейлист'
          : 'В библиотеку или плейлист';
    }
  }

  async function refreshMusicLibrary() {
    try {
      const request = ++libraryRequest;
      const data = await api('/api/music/library');
      if (request !== libraryRequest) return;
      state.library = {
        favorites: data.favorites || [],
        savedTracks: data.savedTracks || [],
        playlists: data.playlists || [],
        savedAlbums: data.savedAlbums || [],
        followedArtists: data.followedArtists || [],
        tasteArtists: data.tasteArtists || [],
        history: data.history || [],
        searchHistory: data.searchHistory || [],
        dislikes: data.dislikes || [],
        cachedIds: data.cachedIds || [],
        pinnedCacheIds: data.pinnedCacheIds || [],
      };
      registerTracks([
        ...state.library.favorites,
        ...state.library.savedTracks,
        ...state.library.history,
        ...state.library.playlists.flatMap((p) => p.tracks || []),
      ]);
      if (data.lyricsOffsets && typeof data.lyricsOffsets === 'object') {
        onLyricsOffsetsSynced?.(data.lyricsOffsets);
      }
      onSidebarPlaylistsChanged?.(state.library.playlists, state.activePlaylistId);
      syncRowLikes();
      syncRowPlaylists();
      onLikesChanged?.();
      if (
        !state.query &&
        state.charts &&
        !catalogRoot?.querySelector('#catalog-search-input')?.value
      )
        void renderCatalogSearch();
      renderListenerLibrary();
      renderFavoritesPage();
      if (homeRoot && !homeRoot.hidden) void renderHomePage();
      if (state.detail?.kind === 'playlist') {
        const updated = state.library.playlists.find((p) => p.id === state.detail.id);
        if (updated && JSON.stringify(updated) !== JSON.stringify(state.detail.data)) {
          const finder = detailRoot?.querySelector('.playlist-finder');
          const focused = finder?.contains(document.activeElement) ? document.activeElement : null;
          const top = finder?.getBoundingClientRect().top;
          const visible = finder && top < innerHeight && finder.getBoundingClientRect().bottom > 0;
          state.detail.data = updated;
          renderDetail();
          if (finder) {
            detailRoot.querySelector('.playlist-finder').replaceWith(finder);
            detailRoot
              .querySelector('#detail-add-pl')
              .setAttribute('aria-expanded', String(!finder.hidden));
            const included = new Set(updated.tracks.map((t) => t.id));
            for (const button of finder.querySelectorAll('[data-quick-add]')) {
              const added = included.has(button.dataset.quickAdd);
              button.disabled = added;
              button.classList.toggle('active', added);
              button.innerHTML = added ? `${iconMarkup('check')}Добавлен` : '+ Добавить';
            }
            focused?.focus({ preventScroll: true });
            if (visible)
              document.querySelector('#workspace').scrollTop +=
                finder.getBoundingClientRect().top - top;
            syncPlayingRows();
          }
        }
      }
    } catch {
      // Backend might still be starting up
    }
  }

  async function toggleLike(track) {
    if (!track) return;
    try {
      const liked = isTrackLiked(track);
      const nextFav = !liked;
      const mode = state.mode;
      const linkedJobId = track.job_id || (track.source === 'local' ? track.id : null);
      const localJob = linkedJobId ? getLocalJobs().find((j) => j.id === linkedJobId) : null;
      const linkedCatalog =
        track.source === 'local'
          ? state.library.favorites.find((t) => t.job_id === track.id) ||
            state.library.savedTracks.find((t) => t.job_id === track.id)
          : track;

      if (localJob) {
        await api('/api/edit/' + encodeURIComponent(localJob.id), {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ favorite: nextFav }),
        });
        await onRefreshLocal?.();
      }
      if (linkedCatalog && linkedCatalog.source !== 'local') {
        if (!nextFav) {
          await api('/api/music/favorites/' + encodeURIComponent(linkedCatalog.id), {
            method: 'DELETE',
          });
          if (state.mode !== mode) return;
          libraryRequest++;
          state.library.favorites = state.library.favorites.filter(
            (t) => t.id !== linkedCatalog.id,
          );
        } else {
          await api('/api/music/favorites/' + encodeURIComponent(linkedCatalog.id), {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ track: linkedCatalog }),
          });
          if (state.mode !== mode) return;
          libraryRequest++;
          state.library.favorites = [
            { ...linkedCatalog, is_favorite: true },
            ...state.library.favorites.filter((t) => t.id !== linkedCatalog.id),
          ];
        }
      }
      syncRowLikes();
      onLikesChanged?.();
      if (nextFav && isWaveActive() && engine.current?.id === track.id) {
        waveVisualizer?.celebrate();
        if (track.artist_id > 0) state.waveSessionLikedArtists.add(Number(track.artist_id));
      }
      renderListenerLibrary();
      renderFavoritesPage();
      if (homeRoot && !homeRoot.hidden) void renderHomePage();
    } catch (error) {
      onToast?.(error?.message || 'Не удалось обновить «Любимое»');
    }
  }

  function syncRowLikes() {
    for (const btn of document.querySelectorAll('.music-row-btn[data-like-id]')) {
      const id = btn.dataset.likeId;
      const t = trackRegistry.get(id);
      const liked = t ? isTrackLiked(t) : false;
      btn.classList.toggle('liked', liked);
      btn.setAttribute('aria-pressed', String(liked));
    }
  }

  let lastActiveId = '';
  let lastPlaying = false;
  let lastWaveCtx = false;

  function isCollectionLoaded(tracks) {
    if (!engine.current?.id || isWaveActive() || !Array.isArray(tracks) || !tracks.length)
      return false;
    const curId = String(engine.current.id);
    const curJobId = String(engine.current.job_id || '');
    return tracks.some((t) => {
      if (!t?.id) return false;
      const tid = String(t.id);
      if (tid === curId || (curJobId && tid === curJobId)) return true;
      if (t.job_id && (String(t.job_id) === curId || (curJobId && String(t.job_id) === curJobId)))
        return true;
      return false;
    });
  }

  function isCollectionPlaying(tracks) {
    return isCollectionLoaded(tracks) && (engine.playing || (engine.loading && !engine.paused));
  }

  function setPlayPauseButtonState(btn, isPlayingNow) {
    if (!btn) return;
    const glyph = isPlayingNow ? 'pause' : 'play';
    if (btn.dataset.playGlyph === glyph) return;
    btn.dataset.playGlyph = glyph;
    btn.classList.toggle('is-playing-active', isPlayingNow);
    btn.setAttribute('aria-pressed', String(isPlayingNow));
    btn.innerHTML = `${iconMarkup(glyph)}${isPlayingNow ? 'Пауза' : 'Слушать'}`;
  }

  function getActiveDetailTracks() {
    if (!state.detail?.data) return [];
    const { kind, data } = state.detail;
    if (kind === 'playlist') {
      const allTracks = data.tracks || [];
      const pf = state.playlistFilter.trim().toLowerCase();
      const pMatch = libraryMatcher(pf);
      const filteredTracks = pf
        ? allTracks.filter((t) =>
            pMatch(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name)),
          )
        : allTracks;
      return state.playlistSort === 'custom'
        ? filteredTracks
        : sortPlaylistTracks(filteredTracks, state.playlistSort);
    }
    if (kind === 'artist') {
      return data.popularTracks?.length ? data.popularTracks : data.topTracks || [];
    }
    if (kind === 'artist-tracks') {
      const tracks = data.allTracks?.length ? data.allTracks : data.topTracks || [];
      const q = String(state.detail.query || '').trim();
      if (!q) return tracks;
      const matcher = libraryMatcher(q);
      return tracks.filter((t) =>
        matcher(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name)),
      );
    }
    if (kind === 'album' || kind === 'catalog-playlist') return data.tracks || [];
    return [];
  }

  function syncDetailPlayButton() {
    const detailBtn = detailRoot?.querySelector('#detail-play-all');
    if (detailBtn) {
      setPlayPauseButtonState(detailBtn, isCollectionPlaying(getActiveDetailTracks()));
    }
    const favBtn = favoritesRoot?.querySelector('#favorites-play-all');
    if (favBtn) {
      setPlayPauseButtonState(favBtn, isCollectionPlaying(displayedFavorites));
    }
  }

  function syncPlayingRows(event) {
    const activeId = String(engine.current?.id || '');
    const playing = engine.playing || (engine.loading && !engine.paused);
    const waveCtx = isWaveActive();
    if (
      event?.type === 'change' &&
      activeId === lastActiveId &&
      playing === lastPlaying &&
      waveCtx === lastWaveCtx
    ) {
      return;
    }
    lastActiveId = activeId;
    lastPlaying = playing;
    lastWaveCtx = waveCtx;
    const selector =
      '.music-track-row.is-playing' +
      (activeId ? `, .music-track-row[data-track-id="${CSS.escape(activeId)}"]` : '');
    for (const row of document.querySelectorAll(selector)) {
      const current = row.dataset.trackId === activeId;
      row.classList.toggle('is-playing', current);
      const overlay = row.querySelector('.cover-overlay');
      const glyph = current && playing ? 'pause' : 'play';
      if (overlay && overlay.dataset.glyph !== glyph) {
        overlay.dataset.glyph = glyph;
        overlay.innerHTML = iconMarkup(glyph);
      }
    }
    syncDetailPlayButton();
  }

  const prewarmSentAt = new Map();
  async function prepareTracks(tracks, { queue = false, native = false } = {}) {
    if (state.offlineMode) return;
    const now = Date.now();
    const remote = (tracks || [])
      .filter((t) => {
        if (!t || isTrackOffline(t) || !t.id) return false;
        const last = prewarmSentAt.get(t.id) || 0;
        return queue || now - last > 25_000;
      })
      .slice(0, 6);
    if (!remote.length && !queue) return;
    const fullIds = queue ? tracks.slice(native ? 1 : 0, 3).map((t) => t.id) : [];
    // The native secondary deck requests +1 and fills its cache itself.
    const batch = native ? remote.filter((t) => t.id !== tracks[0]?.id) : remote;
    for (const t of remote) prewarmSentAt.set(t.id, now);
    if (prewarmSentAt.size > 200) prewarmSentAt.clear();
    api('/api/music/prepare', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ tracks: batch, queue, fullIds }),
    }).catch(() => {});
  }

  async function togglePlaylistTrack(playlistId, track, intent = 'toggle') {
    const mode = state.mode;
    const pl = state.library.playlists.find((p) => p.id === playlistId);
    if (!pl || !track) return;
    const exists = (pl.tracks || []).some((t) => t.id === track.id);
    if (exists && intent === 'add') {
      onToast?.('Этот трек уже в плейлисте');
      return;
    }
    if (!exists && intent === 'remove') return;
    if (exists) {
      await api(
        `/api/music/playlists/${encodeURIComponent(playlistId)}/tracks/${encodeURIComponent(track.id)}`,
        { method: 'DELETE' },
      );
      if (mode !== state.mode) return;
      onToast?.(`Убрано из «${pl.title}»`, {
        undo: () => {
          if (state.mode !== mode) throw new Error('Вернитесь в исходный режим для отмены');
          return togglePlaylistTrack(playlistId, track, 'add');
        },
      });
    } else {
      await api(`/api/music/playlists/${encodeURIComponent(playlistId)}/tracks`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ track }),
      });
      if (mode !== state.mode) return;
      onToast?.(`Добавлено в «${pl.title}»`);
    }
    await refreshMusicLibrary();
  }

  async function createPlaylistWithTrack(title, track = null) {
    const clean = String(title || '').trim();
    if (!clean) return null;
    const mode = state.mode;
    const created = await api('/api/music/playlists', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ title: clean, tracks: track ? [track] : [] }),
    });
    if (mode !== state.mode) return null;
    await refreshMusicLibrary();
    onToast?.(track ? `Создан «${clean}» и трек добавлен` : `Плейлист «${clean}» создан`);
    return created;
  }

  function artistLinks(track) {
    const people = getTrackArtists(track);
    if (!people.length) return '<span>Неизвестный исполнитель</span>';
    return people
      .map((a) =>
        a.id > 0
          ? '<button type="button" data-open-artist="' +
            Number(a.id) +
            '">' +
            esc(a.name) +
            '</button>'
          : '<span>' + esc(a.name) + '</span>',
      )
      .join(', ');
  }

  // Fetch missing credits only for visible rows. Two concurrent lookups keep
  // metadata requests from competing with playback during a quick scroll.
  const creditQueue = new Set();
  const checked = new Map();
  let requests = 0;
  const visibleRows = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (entry.isIntersecting) creditQueue.add(entry.target);
      else creditQueue.delete(entry.target);
    }
    void fillCredits();
  });
  let creditRetryTimer = 0;
  async function fillCredits() {
    if (engine.loading) {
      if (!creditRetryTimer && creditQueue.size) {
        creditRetryTimer = setTimeout(() => {
          creditRetryTimer = 0;
          void fillCredits();
        }, 350);
      }
      return;
    }
    while (requests < 1 && creditQueue.size) {
      const row = creditQueue.values().next().value;
      creditQueue.delete(row);
      visibleRows.unobserve(row);
      const id = row.dataset.trackId;
      const t = trackRegistry.get(id);
      if (
        !row.isConnected ||
        !t ||
        checked.has(id) ||
        !/^(?:dz|ym):\d+$/.test(id) ||
        t.contributors?.length > 1
      )
        continue;
      checked.set(id, null);
      requests++;
      api('/api/catalog/track/' + encodeURIComponent(id))
        .then((full) => {
          if (!full.contributors?.length || full.id !== id) return;
          checked.set(id, full.contributors);
          const current = trackRegistry.get(id);
          if (!current) return;
          current.contributors = full.contributors;
          t.contributors = full.contributors;
          const links = artistLinks(full);
          for (const el of document.querySelectorAll(
            '[data-track-id="' + id + '"] .music-track-sub',
          ))
            el.innerHTML = links;
          if (engine.current?.id === id) {
            engine.current.contributors = full.contributors;
            engine.dispatchEvent(new Event('creditschange'));
          }
        })
        .catch(() => checked.delete(id))
        .finally(() => {
          requests--;
          void fillCredits();
        });
    }
  }

  function wireRails(container) {
    for (const rail of container.querySelectorAll('.music-rail')) {
      const head = rail.previousElementSibling;
      if (!head || head.querySelector('.rail-buttons')) continue;
      const controls = document.createElement('div');
      controls.className = 'rail-buttons';
      controls.innerHTML =
        '<button type="button" aria-label="Назад по списку">' +
        iconMarkup('chevron-left') +
        '</button><button type="button" aria-label="Вперёд по списку">' +
        iconMarkup('chevron-left') +
        '</button>';
      head.append(controls);
      const [prev, next] = controls.children;
      const sync = () => {
        const end = rail.scrollWidth - rail.clientWidth;
        controls.hidden = end < 2;
        prev.disabled = rail.scrollLeft < 2;
        next.disabled = rail.scrollLeft >= end - 2;
      };
      controls.onclick = (e) => {
        const button = e.target.closest('button');
        if (button)
          rail.scrollBy({
            left: (button === prev ? -1 : 1) * Math.max(160, rail.clientWidth - 140),
            behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth',
          });
      };
      rail.addEventListener('scroll', sync, { passive: true });
      new ResizeObserver(sync).observe(rail);
      sync();
    }
  }

  const historyDate = new Intl.DateTimeFormat('ru-RU', {
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
  });

  function activeCatalogSourcesParam() {
    try {
      const raw = (localStorage.getItem('catalog-sources') || '').trim();
      if (!raw) return '';
      const all = ['yandex', 'ytmusic', 'itunes', 'soundcloud'];
      if (raw.startsWith('{')) {
        const parsed = JSON.parse(raw);
        const enabled = all.filter((k) => parsed[k] !== false);
        return enabled.length && enabled.length < all.length ? enabled.join(',') : '';
      }
      const enabled = raw
        .split(',')
        .map((s) => s.trim().toLowerCase())
        .filter((k) => all.includes(k));
      return enabled.length && enabled.length < all.length ? [...new Set(enabled)].join(',') : '';
    } catch {
      return '';
    }
  }

  function sourceShortLabel(source, explicitLabel = '') {
    switch (String(source || '').toLowerCase()) {
      case 'yandex':
        return 'Яндекс';
      case 'youtube':
      case 'ytmusic':
        return 'YT Music';
      case 'itunes':
      case 'apple':
        return 'Apple Music';
      case 'soundcloud':
        return 'SoundCloud';
      case 'deezer':
        return 'Deezer';
      default:
        return explicitLabel || '';
    }
  }

  function getPlaylistCoverViewerSpec(playlist) {
    if (!playlist) return null;
    if (playlist.cover_url) {
      return {
        src: playlist.cover_url,
        previewSrc: artworkSize(playlist.cover_url, 250),
      };
    }
    const covers = [];
    const seen = new Set();
    for (const t of playlist.tracks || []) {
      if (t?.cover_url && !seen.has(t.cover_url)) {
        seen.add(t.cover_url);
        covers.push(t.cover_url);
        if (covers.length === 4) break;
      }
    }
    if (covers.length >= 4) return { collage: covers };
    if (covers[0]) return { src: covers[0], previewSrc: artworkSize(covers[0], 250) };
    return null;
  }

  function bindDetailCoverTrigger(coverEl, spec) {
    if (!coverEl || !spec || (!spec.src && !(spec.collage && spec.collage.length))) return;
    coverEl.classList.add('is-zoomable');
    coverEl.setAttribute('role', 'button');
    coverEl.setAttribute('tabindex', '0');
    coverEl.setAttribute('aria-label', 'Открыть обложку на весь экран');
    coverEl.title = 'Открыть обложку';
    if (!coverEl.querySelector('.detail-cover-zoom-hint')) {
      coverEl.insertAdjacentHTML(
        'beforeend',
        `<span class="detail-cover-zoom-hint" aria-hidden="true">${iconMarkup('maximize-2')}</span>`,
      );
    }
    const triggerOpen = (e) => {
      e.preventDefault();
      e.stopPropagation();
      openCoverViewer({ ...spec, triggerEl: coverEl });
    };
    coverEl.addEventListener('click', triggerOpen);
    coverEl.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') triggerOpen(e);
    });
  }

  function renderTrackRow(
    track,
    index,
    { compact = false, playlistId = '', history = false, primarySource = '', showSourceChip = null } = {},
  ) {
    registerTracks([track]);
    const liked = isTrackLiked(track);
    const storageState = getTrackStorageState(track);
    const missingFile = track.source === 'local' && storageState === 'library';
    const unplayable = track.playable === false;
    const playDisabled = missingFile || unplayable;
    const playDisabledTitle = missingFile
      ? 'Файл недоступен на этом устройстве'
      : 'Проигрывание недоступно в приложении — откройте оригинал';
    const playing = engine.current?.id === track.id;
    const cover = track.cover_url
      ? `<img src="${esc(artworkSize(track.cover_url, 56))}" alt="" loading="lazy" decoding="async" referrerpolicy="no-referrer" />`
      : iconMarkup('music-2');
    const artistHtml = artistLinks(track);

    const inPlaylists = playlistsForTrack(track.id);
    const inAnyCollection = inPlaylists.length > 0 || isSaved(track);
    const addGlyph = inPlaylists.length > 0 ? 'check' : 'plus';
    const addTitle = inPlaylists.length
      ? `В плейлистах: ${inPlaylists.map((p) => p.title).join(', ')}`
      : inAnyCollection
        ? 'Сохранено в библиотеке · добавить в плейлист'
        : 'В плейлист или библиотеку';
    const storageDot =
      storageState === 'downloaded'
        ? '<span class="offline-dot is-downloaded" title="Скачано на устройство"></span>'
        : storageState === 'cached'
          ? '<span class="offline-dot is-cached" title="Во временном кеше"></span>'
          : '';
    const versionBadge = track.version_tag
      ? `<span class="track-version-tag">${esc(track.version_tag)}</span>`
      : '';
    const altSources = Array.isArray(track.alternate_sources) ? track.alternate_sources : [];
    const srcShort = sourceShortLabel(track.source, track.source_label);
    const chipKind = shouldShowTrackSourceChip(track, { primarySource, showSourceChip });
    const sourceChip =
      chipKind === 'multi'
        ? `<button type="button" class="track-source-chip is-multi" data-open-alt-sources="${esc(track.id)}" title="Доступно в ${altSources.length} источниках — выберите нужный">${esc(srcShort || 'Источник')} +${altSources.length - 1}</button>`
        : chipKind === 'single' && srcShort
          ? `<span class="track-source-chip">${esc(srcShort)}</span>`
          : '';
    const unverifiedMeta =
      track.release_tier === 'unverified'
        ? [
            track.uploader ? `Загрузил: ${esc(track.uploader)}` : '',
            track.source_label ? esc(track.source_label) : '',
          ]
            .filter(Boolean)
            .join(' · ')
        : '';

    return `<div class="music-track-row${compact ? ' compact' : ''}${playing ? ' is-playing' : ''}${unplayable ? ' is-unplayable' : ''}" data-track-id="${esc(track.id)}" draggable="true">
      ${compact ? '' : `<span class="music-track-num">${index + 1}</span>`}
      <button type="button" class="music-track-cover" data-play-track="${esc(track.id)}" ${playDisabled ? `disabled title="${esc(playDisabledTitle)}"` : ''} aria-label="Слушать ${esc(track.title)}">
        ${cover}
        <span class="cover-overlay">${iconMarkup(unplayable ? 'circle-alert' : 'play')}</span>
      </button>
      <div class="music-track-main">
        <div class="music-track-title">
          <button type="button" data-play-track="${esc(track.id)}" ${playDisabled ? `disabled title="${esc(playDisabledTitle)}"` : ''}>${esc(track.title)}</button>
          ${versionBadge}
          ${track.is_explicit ? '<span class="explicit-tag" title="Explicit">E</span>' : ''}
          ${sourceChip}
          ${storageDot}
        </div>
        <div class="music-track-sub">${missingFile ? 'Нет файла на этом ПК · ' : ''}${artistHtml}${unverifiedMeta ? ` <span class="track-unverified-meta">· ${unverifiedMeta}</span>` : ''}</div>
      </div>
      ${
        compact
          ? ''
          : history && track.played_at
            ? `<time class="music-track-album" datetime="${new Date(track.played_at).toISOString()}">${esc(historyDate.format(track.played_at))}</time>`
            : track.album_id > 0
              ? `<button type="button" class="music-track-album" data-open-album="${track.album_id}">${esc(track.album)}</button>`
              : `<span class="music-track-album">${esc(track.album || '')}</span>`
      }
      <span class="music-track-dur">${fmtDur(track.duration_sec)}</span>
      <div class="music-track-actions">
        ${
          unplayable && track.source_url
            ? `<button type="button" class="music-row-btn" data-open-original="${esc(track.id)}" aria-label="Открыть исходную страницу" title="Открыть исходную страницу">${iconMarkup('arrow-up-right')}</button>`
            : ''
        }
        <button type="button" class="music-row-btn${liked ? ' liked' : ''}" data-like-id="${esc(track.id)}" aria-label="${liked ? 'Убрать из любимого' : 'В любимое'}" aria-pressed="${liked}" title="${liked ? 'Убрать из любимого' : 'В любимое'}">${iconMarkup('heart')}</button>
        <button type="button" class="music-row-btn${inAnyCollection ? ' in-playlist' : ''}" data-add-playlist="${esc(track.id)}" data-glyph="${addGlyph}" aria-label="Сохранить трек" title="${esc(addTitle)}">${iconMarkup(addGlyph)}</button>
        ${
          playlistId
            ? `<button type="button" class="music-row-btn" data-remove-from-playlist="${esc(playlistId)}" data-track-remove="${esc(track.id)}" aria-label="Убрать из плейлиста" title="Убрать из плейлиста">${iconMarkup('x')}</button>`
            : ''
        }
        <button type="button" class="music-row-btn" data-track-more="${esc(track.id)}" aria-label="Действия" title="Ещё">${iconMarkup('more')}</button>
      </div>
    </div>`;
  }

  engine.addEventListener('creditschange', () => {
    const cur = engine.current;
    if (!cur?.id || !Array.isArray(cur.contributors) || cur.contributors.length <= 1) return;
    const reg = trackRegistry.get(cur.id);
    if (reg) reg.contributors = cur.contributors;
    const links = artistLinks(cur);
    for (const el of document.querySelectorAll(
      `[data-track-id="${CSS.escape(cur.id)}"] .music-track-sub`,
    )) {
      el.innerHTML = links;
    }
  });

  function observeCredits(container) {
    for (const row of container.querySelectorAll(
      '.music-track-row[data-track-id^="dz:"], .music-track-row[data-track-id^="ym:"]',
    )) {
      const id = row.dataset.trackId;
      if (!checked.has(id) && !(trackRegistry.get(id)?.contributors?.length > 1))
        visibleRows.observe(row);
    }
  }

  function wireTrackContainer(container, queueList) {
    if (!container) return;
    wireRails(container);
    observeCredits(container);
    syncPlayingRows();

    // Pre-warm audio prefix into Rust RAM ring buffer on hover (> 60 ms) and Play mousedown
    let hoverTimer = null;
    let hoverTrackId = '';
    const resolveTrackEl = (target) =>
      target?.closest?.('[data-play-track], .music-track-row[data-track-id]');
    const trackIdFromEl = (el) => el?.dataset?.playTrack || el?.dataset?.trackId || '';
    container.onpointerover = (event) => {
      const el = resolveTrackEl(event.target);
      const tid = trackIdFromEl(el);
      if (!tid || tid === hoverTrackId) return;
      clearTimeout(hoverTimer);
      hoverTrackId = tid;
      hoverTimer = setTimeout(() => {
        const track = trackRegistry.get(tid);
        if (track) void prepareTracks([track]);
      }, 65);
    };
    container.onpointerout = (event) => {
      const el = resolveTrackEl(event.target);
      if (!el) return;
      if (event.relatedTarget && el.contains(event.relatedTarget)) return;
      clearTimeout(hoverTimer);
      hoverTimer = null;
      hoverTrackId = '';
    };
    container.onmousedown = (event) => {
      if (event.button !== 0) return;
      const playEl = event.target?.closest?.('[data-play-track]');
      if (!playEl) return;
      const track = trackRegistry.get(playEl.dataset.playTrack);
      if (track) void prepareTracks([track]);
    };

    container.onclick = (event) => {
      const quick = event.target.closest('[data-play-collection]');
      if (quick) {
        event.stopPropagation();
        void playCollection(quick);
        return;
      }
      const more = event.target.closest('[data-results-tab]');
      if (more) {
        catalogRoot.querySelector('[data-catalog-type="' + more.dataset.resultsTab + '"]')?.click();
        return;
      }
      const altBtn = event.target.closest('[data-open-alt-sources]');
      if (altBtn) {
        event.stopPropagation();
        const track = trackRegistry.get(altBtn.dataset.openAltSources);
        if (track) openAlternateSourcesPanel(track, altBtn);
        return;
      }
      const origBtn = event.target.closest('[data-open-original]');
      if (origBtn) {
        event.stopPropagation();
        const track = trackRegistry.get(origBtn.dataset.openOriginal);
        if (track) onOpenOriginal?.(track);
        return;
      }
      // A checkbox click must not fall through to the row's playback shortcut.
      if (event.target.closest('input,select,textarea')) return;
      const playBtn =
        event.target.closest('[data-play-track]') ||
        (!event.target.closest('button,a') &&
          event.target.closest('.music-track-row')?.querySelector('[data-play-track]'));
      if (playBtn) {
        event.stopPropagation();
        const track = trackRegistry.get(playBtn.dataset.playTrack);
        if (track?.playable === false) {
          onToast?.(
            track.source_url
              ? 'Проигрывание недоступно в приложении — откройте оригинал по кнопке справа'
              : 'Проигрывание этой записи сейчас недоступно',
          );
          return;
        }
        if (track && track.id === engine.current?.id) engine.toggle();
        else if (track) {
          if (state.offlineMode) {
            if (!isTrackOffline(track)) {
              onToast?.('Офлайн-режим: этот трек не скачан и не в кеше.');
              return;
            }
            const offlineQueue = (queueList?.length ? queueList : [track]).filter(isTrackOffline);
            onPlayTrack?.(track, offlineQueue.length ? offlineQueue : [track]);
          } else {
            onPlayTrack?.(track, queueList?.length ? queueList : [track]);
          }
        }
        return;
      }
      const likeBtn = event.target.closest('[data-like-id]');
      if (likeBtn) {
        event.stopPropagation();
        const track = trackRegistry.get(likeBtn.dataset.likeId);
        if (track) void toggleLike(track);
        return;
      }
      const addPlBtn = event.target.closest('[data-add-playlist]');
      if (addPlBtn) {
        event.stopPropagation();
        const track = trackRegistry.get(addPlBtn.dataset.addPlaylist);
        if (track) onOpenPlaylistMenu?.(addPlBtn, track);
        return;
      }
      const remBtn = event.target.closest('[data-remove-from-playlist]');
      if (remBtn) {
        event.stopPropagation();
        const track = trackRegistry.get(remBtn.dataset.trackRemove);
        if (track)
          void togglePlaylistTrack(remBtn.dataset.removeFromPlaylist, track, 'remove').catch(
            (err) => onToast?.(err.message),
          );
        return;
      }
      const moreBtn = event.target.closest('[data-track-more]');
      if (moreBtn) {
        event.stopPropagation();
        const track = trackRegistry.get(moreBtn.dataset.trackMore);
        if (track) onOpenSongActions?.(moreBtn, track);
        return;
      }
      const artistBtn = event.target.closest('[data-open-artist]');
      if (artistBtn) {
        event.stopPropagation();
        void openArtist(Number(artistBtn.dataset.openArtist));
        return;
      }
      const albumBtn = event.target.closest('[data-open-album]');
      if (albumBtn) {
        event.stopPropagation();
        void openAlbum(Number(albumBtn.dataset.openAlbum));
        return;
      }
      const plBtn = event.target.closest('[data-open-playlist]');
      if (plBtn) {
        event.stopPropagation();
        openPlaylist(plBtn.dataset.openPlaylist);
        return;
      }
      const catPlBtn = event.target.closest('[data-open-catalog-playlist]');
      if (catPlBtn) {
        event.stopPropagation();
        void openCatalogPlaylist(catPlBtn.dataset.openCatalogPlaylist);
        return;
      }
    };

    container.ondragstart = (event) => {
      const row = event.target.closest('.music-track-row[data-track-id]');
      if (!row) return;
      const track = trackRegistry.get(row.dataset.trackId);
      if (!track || !event.dataTransfer) return;
      event.dataTransfer.setData('application/x-yoump3-track', JSON.stringify(track));
      event.dataTransfer.effectAllowed = 'copy';
    };
  }

  // --- Redesigned Catalog Search ---
  async function loadCharts() {
    if (state.charts) {
      registerTracks(state.charts.tracks);
      return state.charts;
    }
    try {
      state.charts = await api('/api/catalog/charts');
      registerTracks(state.charts.tracks || []);
      return state.charts;
    } catch {
      return null;
    }
  }

  function findDeviceTracks(query) {
    const matches = libraryMatcher(query);
    const files = getLocalJobs().filter(
      (job) => job.status === 'done' && !job.deletedAt && !job.missing,
    );
    const cached = cachedSet();
    const seen = new Set(files.map((job) => job.id));
    const tracks = files
      .filter((job) => matches(job.track, job.title, job.artist, job.album))
      .map(jobToMusicTrack);
    for (const track of [
      ...state.library.savedTracks,
      ...state.library.favorites,
      ...state.library.history,
      ...state.library.playlists.flatMap((p) => p.tracks || []),
    ]) {
      if (!cached.has(track.id) || seen.has(track.id) || seen.has(track.job_id)) continue;
      if (
        matches(
          track.title,
          track.artist,
          track.album,
          ...getTrackArtists(track).map((a) => a.name),
        )
      ) {
        tracks.push(track);
        seen.add(track.id);
      }
    }
    return tracks;
  }

  function renderDeviceMatches(query) {
    catalogRoot?.querySelector('#device-matches')?.remove();
    const body = catalogRoot?.querySelector('#catalog-results-body');
    if (!body || !query || !['all', 'tracks'].includes(state.catalogType)) return;
    const tracks = findDeviceTracks(query);
    if (!tracks.length) return;
    const section = document.createElement('section');
    section.id = 'device-matches';
    body.before(section);
    let count = 3;
    const draw = () => {
      section.innerHTML = `<div class="music-section-head"><h2>На устройстве · ${tracks.length}</h2>
      ${tracks.length > 3 ? `<button type="button" class="pill-chip" data-more-device>${count >= tracks.length ? 'Свернуть' : 'Показать ещё'}</button>` : ''}</div>
      <div class="music-track-list">${tracks
        .slice(0, count)
        .map((t, i) => renderTrackRow(t, i))
        .join('')}</div>`;
      wireTrackContainer(section, tracks);
      section.querySelector('[data-more-device]')?.addEventListener('click', () => {
        count = count >= tracks.length ? 3 : count + 25;
        draw();
        section.querySelector('[data-more-device]')?.focus({ preventScroll: true });
      });
    };
    draw();
  }

  async function runCatalogSearch(query, { record = true } = {}) {
    const q = String(query || '').trim();
    searchAbort?.abort();
    state.query = q;
    renderDeviceMatches(q);
    state.searchData = null;
    if (!q) {
      await renderCatalogSearch();
      return;
    }
    searchAbort = new AbortController();
    const signal = searchAbort.signal;
    if (catalogRoot) {
      const body = catalogRoot.querySelector('#catalog-results-body');
      if (body) body.innerHTML = `<div class="music-empty-box"><p>Ищем «${esc(q)}»…</p></div>`;
    }
    try {
      const srcParam = activeCatalogSourcesParam();
      const res = await fetch(
        `/api/catalog/search?q=${encodeURIComponent(q)}&type=${encodeURIComponent(state.catalogType)}&record=${record ? '1' : '0'}${srcParam ? '&sources=' + encodeURIComponent(srcParam) : ''}`,
        { signal, headers: { 'X-YouMP3-Mode': state.mode } },
      );
      if (!res.ok) throw new Error('Не удалось выполнить поиск');
      const data = await res.json();
      if (signal.aborted) return;
      state.searchData = data;
      registerTracks(data.tracks || []);
      registerTracks(data.unverifiedTracks || []);
      // Immediately pre-warm Top-2 search results into RAM ring buffer
      const topTwo = [];
      if (data.topResult?.kind === 'track' && data.topResult.item) {
        registerTracks([data.topResult.item]);
        topTwo.push(data.topResult.item);
      }
      for (const t of data.tracks || []) {
        if (topTwo.length >= 2) break;
        if (!topTwo.some((x) => x.id === t.id)) topTwo.push(t);
      }
      if (topTwo.length) void prepareTracks(topTwo);
      if (record) void refreshMusicLibrary();
      await renderCatalogSearch();
    } catch (err) {
      if (signal.aborted) return;
      const body = catalogRoot?.querySelector('#catalog-results-body');
      if (body) {
        body.innerHTML = `<div class="music-empty-box">${iconMarkup('circle-alert')}<h3>Каталог недоступен</h3><p>${catalogRoot.querySelector('#device-matches') ? 'Можно слушать найденные на устройстве треки.' : 'Проверьте подключение к интернету.'}</p><button class="music-btn-secondary" data-retry-catalog type="button">Повторить поиск</button></div>`;
        body.querySelector('[data-retry-catalog]').onclick = () =>
          void runCatalogSearch(catalogRoot.querySelector('#catalog-search-input').value, {
            record,
          });
      }
    }
  }

  let latestCollection = 0;
  async function playCollection(button) {
    if (button.disabled) return;
    const request = ++latestCollection;
    const mode = state.mode;
    const kind = button.dataset.playCollection;
    const current = engine.current;
    button.disabled = true;
    button.setAttribute('aria-busy', 'true');
    try {
      const srcParam = kind === 'artist' ? activeCatalogSourcesParam() : '';
      const data = await api(
        '/api/catalog/' +
          kind +
          '/' +
          encodeURIComponent(button.dataset.collectionId) +
          (srcParam ? '?sources=' + encodeURIComponent(srcParam) : ''),
      );
      if (request !== latestCollection || state.mode !== mode || current !== engine.current) return;
      const list =
        (kind === 'artist' ? data.popularTracks || data.topTracks : data.tracks) || [];
      const tracks = state.offlineMode ? list.filter(isTrackOffline) : list;
      if (!tracks.length) return onToast?.('Нет доступных треков');
      registerTracks(tracks);
      await onPlayTrack?.(tracks[0], tracks);
    } catch (error) {
      if (request === latestCollection) onToast?.(error.message);
    } finally {
      button.disabled = false;
      button.removeAttribute('aria-busy');
    }
  }

  function quickPlay(kind, id, label, cls = 'card-quick-play') {
    return `<button type="button" class="${cls}" data-play-collection="${kind}" data-collection-id="${esc(id)}" aria-label="Слушать ${esc(label)}">${iconMarkup('play')}</button>`;
  }

  function renderTopResultCard(top) {
    if (!top?.item) return '';
    const { kind, item } = top;
    if (kind === 'artist') {
      return `<div class="top-result-card is-artist" data-open-artist="${item.id}">
        <div class="top-result-art">${item.picture_url ? `<img src="${esc(artworkSize(item.picture_url, 250))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('circle-user-round')}</div>
        <div class="top-result-info">
          <h3>${esc(item.name)}</h3>
          <p><span class="kind-badge">Артист</span></p>
        </div>
        ${quickPlay('artist', item.id, item.name, 'top-result-play')}
      </div>`;
    }
    if (kind === 'album') {
      return `<div class="top-result-card" data-open-album="${item.id}">
        <div class="top-result-art">${item.cover_url ? `<img src="${esc(artworkSize(item.cover_url, 250))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('disc-3')}</div>
        <div class="top-result-info">
          <h3>${esc(item.title)}</h3>
          <p><span class="kind-badge">Альбом</span><span>${esc(item.artist)}</span></p>
        </div>
        ${quickPlay('album', item.id, item.title, 'top-result-play')}
      </div>`;
    }
    registerTracks([item]);
    return `<div class="top-result-card" data-play-track="${esc(item.id)}">
      <div class="top-result-art">${item.cover_url ? `<img src="${esc(artworkSize(item.cover_url, 250))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('music-2')}</div>
      <div class="top-result-info">
        <h3>${esc(item.title)}</h3>
        <p><span class="kind-badge">Трек</span><span>${esc(item.artist)}</span></p>
      </div>
      <button type="button" class="top-result-play" data-play-track="${esc(item.id)}" aria-label="Слушать">${iconMarkup('play')}</button>
    </div>`;
  }

  function renderArtistCard(artist, { primarySource = '' } = {}) {
    const artSrc = normalizeCatalogSource(artist.source);
    const pageSrc = normalizeCatalogSource(primarySource);
    const srcTag =
      artSrc &&
      !['yandex', 'deezer', 'local', 'unknown'].includes(artSrc) &&
      (!pageSrc || artSrc !== pageSrc)
        ? sourceShortLabel(artist.source, artist.source_label)
        : '';
    return `<div class="collection-tile is-artist"><button type="button" class="catalog-card is-artist" data-open-artist="${esc(artist.id)}">
      <span class="catalog-card-art">${artist.picture_url ? `<img src="${esc(artworkSize(artist.picture_url, 250))}" alt="" loading="lazy" referrerpolicy="no-referrer" />` : iconMarkup('circle-user-round')}</span>
      <strong>${esc(artist.name)}</strong>
      ${srcTag ? `<span class="card-source-badge">${esc(srcTag)}</span>` : ''}
    </button>${quickPlay('artist', artist.id, artist.name)}</div>`;
  }

  function renderAlbumCard(album, { primarySource = '' } = {}) {
    const albSrc = normalizeCatalogSource(album.source);
    const pageSrc = normalizeCatalogSource(primarySource);
    const srcTag =
      albSrc &&
      !['yandex', 'deezer', 'local', 'unknown'].includes(albSrc) &&
      (!pageSrc || albSrc !== pageSrc)
        ? sourceShortLabel(album.source, album.source_label)
        : '';
    const subParts = [album.artist || album.release_date || 'Альбом', srcTag].filter(Boolean);
    return `<div class="collection-tile"><button type="button" class="catalog-card" data-open-album="${esc(album.id)}">
      <span class="catalog-card-art">${album.cover_url ? `<img src="${esc(artworkSize(album.cover_url, 250))}" alt="" loading="lazy" referrerpolicy="no-referrer" />` : iconMarkup('disc-3')}</span>
      <strong>${esc(album.title)}</strong>
      <span>${esc(subParts.join(' · '))}</span>
    </button>${quickPlay('album', album.id, album.title)}</div>`;
  }

  function renderCatalogPlaylistCard(pl) {
    const sub = [pl.nb_tracks ? pluralTracks(pl.nb_tracks) : '', pl.creator || '']
      .filter(Boolean)
      .join(' · ');
    return `<div class="collection-tile"><button type="button" class="catalog-card" data-open-catalog-playlist="${esc(pl.id)}">
      <span class="catalog-card-art">${pl.cover_url ? `<img src="${esc(artworkSize(pl.cover_url, 250))}" alt="" loading="lazy" referrerpolicy="no-referrer" />` : iconMarkup('list-music')}</span>
      <strong>${esc(pl.title)}</strong>
      <span>${esc(sub || 'Подборка')}</span>
    </button>${quickPlay('playlist', pl.id, pl.title)}</div>`;
  }

  function renderRecentTrackCard(track) {
    registerTracks([track]);
    return `<button type="button" class="catalog-card home-track-card" data-play-track="${esc(track.id)}">
      <span class="catalog-card-art">
        ${track.cover_url ? `<img src="${esc(artworkSize(track.cover_url, 250))}" alt="" loading="lazy" referrerpolicy="no-referrer" />` : iconMarkup('music-2')}
        <span class="card-play-badge">${iconMarkup('play')}</span>
      </span>
      <strong>${esc(track.title)}</strong>
      <span>${esc(track.artist || 'Неизвестный исполнитель')}</span>
    </button>`;
  }

  // --- Listener Home Page ---
  function timeGreeting() {
    const h = new Date().getHours();
    if (h >= 5 && h < 12) return 'Доброе утро';
    if (h >= 12 && h < 18) return 'Добрый день';
    if (h >= 18 && h < 23) return 'Добрый вечер';
    return 'Доброй ночи';
  }

  function getAllFavoriteTracks() {
    const localFavs = getLocalJobs()
      .filter((j) => j.status === 'done' && !j.deletedAt && j.favorite)
      .map(jobToMusicTrack);
    return dedupeCanonicalTracks(state.library.favorites, localFavs);
  }

  function homeTasteKey() {
    const lib = state.library;
    return JSON.stringify([
      state.mode, state.waveLanguage, state.waveCharacter, state.waveMood,
      lib.favorites.map((t) => t.id), lib.followedArtists.map((a) => a.artist_id),
      (lib.tasteArtists || []).map((a) => a.id), lib.dislikes.map((d) => d.item_key),
      lib.savedAlbums.map((a) => a.album_id),
      lib.playlists.map((p) => [p.id, p.updated_at, p.tracks?.length]),
      lib.history.filter((t) => ['played', 'completed'].includes(t.outcome)).slice(0, 12).map((t) => t.id),
    ]);
  }

  let homeKey;
  async function loadHomeFeed(genreId = state.homeGenre, force = false) {
    const gid = Number(genreId) || 0;
    const key = homeTasteKey();
    if (homeKey !== key) {
      homeKey = key;
      state.homeFeeds.clear();
      state.homeMixKey = '';
      state.homeMix = null;
      homeMixRequest++;
    }
    if (!force && state.homeFeeds.has(gid)) {
      const cached = state.homeFeeds.get(gid);
      registerTracks(cached.tracks || []);
      return cached;
    }
    homeFeedAbort?.abort();
    const controller = new AbortController();
    homeFeedAbort = controller;
    const req = ++homeFeedRequest;
    try {
      const data = await api(`/api/catalog/home?genre=${gid}${force ? '&refresh=1' : ''}`, {
        signal: controller.signal,
      });
      if (req !== homeFeedRequest || gid !== state.homeGenre || key !== homeTasteKey()) return null;
      state.homeFeeds.set(gid, data);
      registerTracks(data.tracks || []);
      return data;
    } catch (err) {
      if (err?.name === 'AbortError' || req !== homeFeedRequest || gid !== state.homeGenre) {
        return null;
      }
      return state.homeFeeds.get(gid) || null;
    }
  }

  function collectSeedArtistIds() {
    const ids = [];
    const seen = new Set();
    const push = (id) => {
      const n = Number(id);
      if (n > 0 && !seen.has(n)) {
        seen.add(n);
        ids.push(n);
      }
    };
    for (const a of state.library.tasteArtists || []) push(a.id);
    for (const a of state.library.followedArtists) push(a.artist_id);
    for (const t of state.library.favorites) push(t.artist_id);
    for (const t of state.library.history) {
      if (t.outcome === 'played' || t.outcome === 'completed') push(t.artist_id);
    }
    return ids.slice(0, 3);
  }

  async function ensureHomeMix() {
    const seeds = collectSeedArtistIds();
    const key = seeds.join(',');
    if (!key) {
      state.homeMix = null;
      state.homeMixKey = '';
      return null;
    }
    if (state.homeMixKey === key && state.homeMix) return state.homeMix;
    const req = ++homeMixRequest;
    try {
      const data = await api('/api/catalog/mix?artists=' + encodeURIComponent(key));
      if (req !== homeMixRequest) return null;
      state.homeMixKey = key;
      state.homeMix = data;
      registerTracks(data.tracks || []);
      return data;
    } catch {
      return null;
    }
  }

  async function renderHomePage({ forceRefresh = false } = {}) {
    if (!homeRoot) return;
    if (forceRefresh) {
      state.homeFeeds.clear();
      state.homeMixKey = '';
    }

    const hasCached = state.homeFeeds.has(state.homeGenre);
    if (!hasCached && !homeRoot.querySelector('.home-shell')) {
      homeRoot.innerHTML = `<div class="home-shell"><div class="home-header"><div><h1>${timeGreeting()}</h1></div></div><div class="music-empty-box"><p>Загружаем главную…</p></div></div>`;
    }

    state.homeGenre = 0;
    const requestedToken = homeFeedRequest + 1;
    const feed = await loadHomeFeed(0, forceRefresh);
    if (!homeRoot) return;
    if (feed === null && homeFeedAbort?.signal.aborted && homeFeedRequest !== requestedToken)
      return;

    const tracks = feed?.tracks || [];
    const forgottenFavorites = feed?.forgottenFavorites || [];
    const playlists = feed?.playlists || [];
    const albums = feed?.albums || [];
    const artists = feed?.artists || [];
    const isPersonalized = Boolean(feed?.personalized);
    const favs = getAllFavoriteTracks();

    // Quick Access tiles: ONLY user's own items (zero duplicate curated editorial playlists!)
    const quickTiles = [];
    quickTiles.push({
      kind: 'favorites',
      title: 'Любимое',
      sub: favs.length ? pluralTracks(favs.length) : 'Ваши лайки',
      count: favs.length,
    });
    for (const pl of state.library.playlists.slice(0, 3)) {
      quickTiles.push({
        kind: 'user-playlist',
        id: pl.id,
        title: pl.title,
        sub: pluralTracks(pl.tracks?.length || 0),
        cover: pl.cover_url || pl.tracks?.[0]?.cover_url || '',
        tracks: pl.tracks || [],
      });
    }
    for (const alb of state.library.savedAlbums.slice(0, 2)) {
      if (quickTiles.length >= 6) break;
      quickTiles.push({
        kind: 'user-album',
        id: alb.album_id,
        title: alb.title,
        sub: alb.artist || 'Альбом',
        cover: alb.cover_url || '',
      });
    }

    // Recent unique listening history
    const recentUnique = [];
    const seenHist = new Set();
    for (const h of state.library.history) {
      if (!h?.id || seenHist.has(h.id)) continue;
      seenHist.add(h.id);
      recentUnique.push(h);
      if (recentUnique.length >= 10) break;
    }

    const chartTitle = isPersonalized ? 'Подобрано для вас' : 'Популярно сейчас';
    const visibleTracks = state.homeShowAllTracks ? tracks : tracks.slice(0, 8);
    const mix = state.homeMix;

    const existingShell = homeRoot.querySelector('.home-shell');
    const existingHero = homeRoot.querySelector('.ym-wave-hero');
    const needsShellRebuild = !existingShell || !existingHero;

    const quickHtml = quickTiles
      .map((tile) => {
        if (tile.kind === 'favorites') {
          return `<div class="home-quick-card is-favorites" data-quick-open="favorites" role="button" tabindex="0">
            <span class="home-quick-art">${iconMarkup('heart')}</span>
            <span class="home-quick-info"><strong>${esc(tile.title)}</strong><small>${esc(tile.sub)}</small></span>
            ${tile.count ? `<button type="button" class="home-quick-play" data-quick-play="favorites" aria-label="Слушать любимое">${iconMarkup('play')}</button>` : ''}
          </div>`;
        }
        if (tile.kind === 'user-playlist') {
          return `<div class="home-quick-card" data-open-playlist="${esc(tile.id)}" role="button" tabindex="0">
            <span class="home-quick-art">${tile.cover ? `<img src="${esc(artworkSize(tile.cover, 56))}" alt="" loading="eager" decoding="async" fetchpriority="high" referrerpolicy="no-referrer" />` : iconMarkup('list-music')}</span>
            <span class="home-quick-info"><strong>${esc(tile.title)}</strong><small>${esc(tile.sub)}</small></span>
            ${tile.tracks.length ? `<button type="button" class="home-quick-play" data-quick-play-pl="${esc(tile.id)}" aria-label="Слушать ${esc(tile.title)}">${iconMarkup('play')}</button>` : ''}
          </div>`;
        }
        if (tile.kind === 'user-album') {
          return `<div class="home-quick-card" data-open-album="${esc(tile.id)}" role="button" tabindex="0">
            <span class="home-quick-art">${tile.cover ? `<img src="${esc(artworkSize(tile.cover, 56))}" alt="" loading="eager" decoding="async" fetchpriority="high" referrerpolicy="no-referrer" />` : iconMarkup('disc-3')}</span>
            <span class="home-quick-info"><strong>${esc(tile.title)}</strong><small>${esc(tile.sub)}</small></span>
            ${quickPlay('album', tile.id, tile.title, 'home-quick-play')}
          </div>`;
        }
        return `<div class="home-quick-card" data-open-catalog-playlist="${esc(tile.id)}" role="button" tabindex="0">
          <span class="home-quick-art">${tile.cover ? `<img src="${esc(artworkSize(tile.cover, 56))}" alt="" loading="eager" decoding="async" fetchpriority="high" referrerpolicy="no-referrer" />` : iconMarkup('list-music')}</span>
          <span class="home-quick-info"><strong>${esc(tile.title)}</strong><small>${esc(tile.sub)}</small></span>
        </div>`;
      })
      .join('');

    const feedBodyHtml = !feed
      ? `<div class="music-empty-box">${iconMarkup('circle-alert')}<h3>Не удалось загрузить подборки</h3><p>Проверьте подключение к интернету или откройте сохранённые треки в библиотеке.</p><button type="button" class="music-btn-secondary" id="home-retry-btn">Повторить</button></div>`
      : `
        ${
          recentUnique.length
            ? `<section class="home-section">
                <div class="music-section-head">
                  <h2>Недавно слушали</h2>
                </div>
                <div class="music-rail" id="home-recent-rail">${recentUnique.map(renderRecentTrackCard).join('')}</div>
              </section>`
            : ''
        }

        ${
          playlists.length
            ? `<section class="home-section">
                <div class="music-section-head">
                  <h2>${isPersonalized ? 'Подборки для вас' : 'Подборки и плейлисты'}</h2>
                </div>
                <div class="music-rail">${playlists.map(renderCatalogPlaylistCard).join('')}</div>
              </section>`
            : ''
        }

        ${
          forgottenFavorites.length
            ? `<section class="home-section">
                <div class="music-section-head">
                  <h2>Давно не слушали</h2>
                  <div class="home-section-actions">
                    <button type="button" class="pill-chip" id="home-play-forgotten">${iconMarkup('play')}Включить</button>
                  </div>
                </div>
                <div class="music-rail" id="home-forgotten-rail">${forgottenFavorites.map(renderRecentTrackCard).join('')}</div>
              </section>`
            : ''
        }

        ${
          tracks.length
            ? `<section class="home-section">
                <div class="music-section-head">
                  <h2>${esc(chartTitle)}</h2>
                  <div class="home-section-actions">
                    <button type="button" class="pill-chip" id="home-play-chart">${iconMarkup('play')}Слушать</button>
                    ${
                      tracks.length > 8
                        ? `<button type="button" class="pill-chip" id="home-toggle-chart">${state.homeShowAllTracks ? 'Свернуть' : `Все ${tracks.length}`}</button>`
                        : ''
                    }
                  </div>
                </div>
                <div class="music-track-list" id="home-chart-tracks">${visibleTracks
                  .map((t, i) => renderTrackRow(t, i))
                  .join('')}</div>
              </section>`
            : ''
        }

        ${
          mix?.tracks?.length
            ? `<section class="home-section" id="home-mix-section">
                <div class="music-section-head">
                  <h2>Похоже на ваши любимые</h2>
                  <button type="button" class="pill-chip" id="home-play-mix">${iconMarkup('play')}Включить микс</button>
                </div>
                <div class="music-track-list" id="home-mix-tracks">${mix.tracks
                  .slice(0, 6)
                  .map((t, i) => renderTrackRow(t, i))
                  .join('')}</div>
              </section>`
            : ''
        }

        ${
          albums.length
            ? `<section class="home-section">
                <div class="music-section-head"><h2>Альбомы и релизы</h2></div>
                <div class="music-rail">${albums.map(renderAlbumCard).join('')}</div>
              </section>`
            : ''
        }

        ${
          artists.length
            ? `<section class="home-section">
                <div class="music-section-head"><h2>${isPersonalized ? 'Исполнители для вас' : 'Популярные артисты'}</h2></div>
                <div class="music-rail">${artists.map(renderArtistCard).join('')}</div>
              </section>`
            : ''
        }
      `;

    if (needsShellRebuild) {
      waveVisualizer?.destroy();
      waveVisualizer = null;

      const wavePresets = [
        { id: 'mix', label: 'Моя волна', character: 'balance', mood: 'any' },
        { id: 'discovery', label: 'Новое', character: 'discovery', mood: 'any' },
        { id: 'familiar', label: 'Знакомое', character: 'familiar', mood: 'any' },
      ];
      const activePreset = getActiveWavePresetId();

      homeRoot.innerHTML = `<div class="home-shell">
        <div class="home-header">
          <div>
            <h1 id="home-greeting">${timeGreeting()}</h1>
          </div>
          <div class="home-header-actions">
            <button type="button" class="home-search-trigger" id="home-go-search">
              ${iconMarkup('search')}<span>Поиск треков, артистов…</span><kbd>Ctrl+K</kbd>
            </button>
            <button type="button" class="music-row-btn home-refresh-btn" id="home-refresh-btn" aria-label="Обновить главную" title="Обновить главную">${iconMarkup('refresh')}</button>
          </div>
        </div>

        <section class="ym-wave-hero" aria-label="Моя волна">
          <div class="ym-wave-bg" aria-hidden="true">
            <canvas class="ym-wave-canvas"></canvas>
          </div>
          <div class="ym-wave-main">
            <div class="ym-wave-title-row">
              <h2>Моя волна</h2>
            </div>
            <div class="ym-wave-controls">
              <div class="ym-wave-controls-left">
                <button type="button" class="ym-wave-ctrl-btn" id="wave-ctrl-prev" aria-label="Предыдущий трек" title="Предыдущий трек">${iconMarkup('previous')}</button>
              </div>
              <button type="button" class="ym-wave-play is-paused" id="home-start-wave" data-glyph="play" aria-label="Включить Мою волну">${iconMarkup('play')}</button>
              <div class="ym-wave-controls-right">
                <button type="button" class="ym-wave-ctrl-btn" id="wave-ctrl-next" aria-label="Следующий трек" title="Следующий трек">${iconMarkup('next')}</button>
                <button type="button" class="ym-wave-ctrl-btn is-dislike" id="wave-ctrl-dislike" aria-label="Не предлагать этот трек" title="Не моё — пропустить и не предлагать" hidden>${iconMarkup('close')}</button>
              </div>
            </div>
            <span class="ym-wave-footnote" id="wave-hero-footnote">${waveFootnoteHtml()}</span>

            <div class="ym-wave-presets" role="group" aria-label="Пресеты Моей волны">
              ${wavePresets
                .map(
                  (p) =>
                    `<button type="button" class="ym-wave-chip${activePreset === p.id ? ' active' : ''}" data-wave-preset="${p.id}" data-char="${p.character}" data-mood="${p.mood}" aria-pressed="${activePreset === p.id}">${esc(p.label)}</button>`,
                )
                .join('')}
              <button type="button" class="ym-wave-chip is-tune" id="wave-tune-toggle" aria-expanded="${state.waveTunerOpen}">
                ${iconMarkup('sliders-horizontal')}<span>Настроить</span>
              </button>
            </div>

            <div class="ym-wave-tuner" id="wave-tuner-panel"${state.waveTunerOpen ? '' : ' hidden'}>
              <div class="ym-wave-tuner-head">
                <strong>Настройка волны</strong>
                <div class="ym-wave-tuner-head-actions">
                  <button type="button" class="ym-wave-tuner-reset" id="wave-tuner-reset">Сбросить</button>
                  <button type="button" class="ym-wave-tuner-close" id="wave-tuner-close" aria-label="Закрыть настройки">${iconMarkup('close')}</button>
                </div>
              </div>
              <div class="ym-wave-axis">
                <span class="ym-wave-axis-label">Характер</span>
                <div class="ym-wave-axis-pills">
                  <button type="button" class="ym-wave-axis-btn" data-wave-char="familiar">Знакомое</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-char="balance">Баланс</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-char="discovery">Открытия</button>
                </div>
              </div>
              <div class="ym-wave-axis">
                <span class="ym-wave-axis-label">Настроение</span>
                <div class="ym-wave-axis-pills">
                  <button type="button" class="ym-wave-axis-btn" data-wave-mood-axis="any">Любое</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-mood-axis="calm">Спокойно</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-mood-axis="energetic">Бодро</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-mood-axis="focus">Фокус</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-mood-axis="sad">Грустно</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-mood-axis="work">Для работы</button>
                </div>
              </div>
              <div class="ym-wave-axis">
                <span class="ym-wave-axis-label">Язык</span>
                <div class="ym-wave-axis-pills">
                  <button type="button" class="ym-wave-axis-btn" data-wave-lang="any">Любой</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-lang="ru">Русский</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-lang="foreign">Иностранный</button>
                  <button type="button" class="ym-wave-axis-btn" data-wave-lang="instrumental">Без слов</button>
                </div>
              </div>
            </div>
          </div>
        </section>

        <section class="home-quick-grid" id="home-quick-grid" aria-label="Быстрый доступ">${quickHtml}</section>

        <div id="home-feed-body" class="home-feed-body">${feedBodyHtml}</div>
      </div>`;

      const canvas = homeRoot.querySelector('.ym-wave-canvas');
      if (canvas) {
        waveVisualizer = new WaveVisualizer(canvas, {
          isPlaying: () => Boolean(engine.playing),
          getAudio: () => ({ ...engine.visualAudio(), palette: engine.palette }),
          getMoodPaletteKey: () => getWavePaletteKey(),
        });
      }

      homeRoot.querySelector('#home-go-search')?.addEventListener('click', () => {
        quickSearch?.open();
      });
      homeRoot.querySelector('#home-start-wave')?.addEventListener('click', () => {
        if (isWaveActive() && engine.current) {
          engine.toggle();
          syncWaveHeroUI();
        } else {
          void startPersonalWave();
        }
      });
      homeRoot.querySelector('#wave-ctrl-prev')?.addEventListener('click', () => {
        if (isWaveActive()) engine.previous?.();
      });
      homeRoot.querySelector('#wave-ctrl-next')?.addEventListener('click', () => {
        if (isWaveActive()) engine.next?.(false, true);
      });
      homeRoot.querySelector('#wave-ctrl-dislike')?.addEventListener('click', () => {
        if (isWaveActive() && engine.current) void dislikeTrack(engine.current);
      });
      for (const pBtn of homeRoot.querySelectorAll(
        '[data-wave-preset], [data-wave-tuner-preset]',
      )) {
        pBtn.addEventListener('click', () => {
          state.waveCharacter = pBtn.dataset.char || 'balance';
          state.waveMood = pBtn.dataset.mood || 'any';
          state.waveLanguage = 'any';
          saveWaveSettings();
          syncWaveHeroUI();
          changeWaveFilters();
        });
      }
      homeRoot.querySelector('#wave-tune-toggle')?.addEventListener('click', (e) => {
        e.stopPropagation();
        state.waveTunerOpen = !state.waveTunerOpen;
        syncWaveHeroUI();
        if (state.waveTunerOpen) {
          const panel = homeRoot.querySelector('#wave-tuner-panel');
          requestAnimationFrame(() => {
            if (panel?.isConnected && !panel.hidden) {
              panel.scrollIntoView({
                block: 'nearest',
                behavior: matchMedia('(prefers-reduced-motion: reduce)').matches
                  ? 'instant'
                  : 'smooth',
              });
            }
          });
        }
      });
      homeRoot.querySelector('#wave-tuner-close')?.addEventListener('click', () => {
        state.waveTunerOpen = false;
        syncWaveHeroUI();
        homeRoot.querySelector('#wave-tune-toggle')?.focus();
      });
      for (const b of homeRoot.querySelectorAll('[data-wave-char]')) {
        b.addEventListener('click', () => {
          state.waveCharacter = b.dataset.waveChar;
          saveWaveSettings();
          syncWaveHeroUI();
          changeWaveFilters();
        });
      }
      for (const b of homeRoot.querySelectorAll('[data-wave-mood-axis]')) {
        b.addEventListener('click', () => {
          state.waveMood = b.dataset.waveMoodAxis;
          saveWaveSettings();
          syncWaveHeroUI();
          changeWaveFilters();
        });
      }
      for (const b of homeRoot.querySelectorAll('[data-wave-lang]')) {
        b.addEventListener('click', () => {
          state.waveLanguage = b.dataset.waveLang;
          saveWaveSettings();
          syncWaveHeroUI();
          changeWaveFilters();
        });
      }
      homeRoot.querySelector('#wave-tuner-reset')?.addEventListener('click', () => {
        state.waveCharacter = 'balance';
        state.waveMood = 'any';
        state.waveLanguage = 'any';
        saveWaveSettings();
        syncWaveHeroUI();
        changeWaveFilters();
      });
      homeRoot.querySelector('#home-refresh-btn')?.addEventListener('click', () => {
        void renderHomePage({ forceRefresh: true });
      });
      syncWaveHeroUI();
    } else {
      const greeting = homeRoot.querySelector('#home-greeting');
      if (greeting) greeting.textContent = timeGreeting();
      const quickGrid = homeRoot.querySelector('#home-quick-grid');
      if (quickGrid) quickGrid.innerHTML = quickHtml;
      const bodyEl = homeRoot.querySelector('#home-feed-body');
      if (bodyEl) bodyEl.innerHTML = feedBodyHtml;
      syncWaveHeroUI();
    }

    wireTrackContainer(homeRoot, tracks);
    const recentBox = homeRoot.querySelector('#home-recent-rail');
    if (recentBox && recentUnique.length) wireTrackContainer(recentBox, recentUnique);
    const forgottenBox = homeRoot.querySelector('#home-forgotten-rail');
    if (forgottenBox && forgottenFavorites.length)
      wireTrackContainer(forgottenBox, forgottenFavorites);
    const mixBox = homeRoot.querySelector('#home-mix-tracks');
    if (mixBox && mix?.tracks?.length) wireTrackContainer(mixBox, mix.tracks);

    homeRoot.querySelector('#home-play-forgotten')?.addEventListener('click', () => {
      if (forgottenFavorites[0]) onPlayTrack?.(forgottenFavorites[0], forgottenFavorites);
    });

    homeRoot.querySelector('#home-retry-btn')?.addEventListener('click', () => {
      void renderHomePage({ forceRefresh: true });
    });
    homeRoot.querySelector('#home-play-chart')?.addEventListener('click', () => {
      if (tracks[0]) onPlayTrack?.(tracks[0], tracks);
    });
    homeRoot.querySelector('#home-toggle-chart')?.addEventListener('click', () => {
      state.homeShowAllTracks = !state.homeShowAllTracks;
      void renderHomePage();
    });
    homeRoot.querySelector('#home-play-mix')?.addEventListener('click', () => {
      if (mix?.tracks?.[0]) onPlayTrack?.(mix.tracks[0], mix.tracks);
    });
    homeRoot.querySelector('[data-quick-open="favorites"]')?.addEventListener('click', (e) => {
      if (e.target.closest('[data-quick-play]')) return;
      onShowPage?.('favorites');
    });
    homeRoot.querySelector('[data-quick-play="favorites"]')?.addEventListener('click', (e) => {
      e.stopPropagation();
      const list = getAllFavoriteTracks();
      if (list[0]) onPlayTrack?.(list[0], list);
    });
    for (const btn of homeRoot.querySelectorAll('[data-quick-play-pl]')) {
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        const pl = state.library.playlists.find((p) => p.id === btn.dataset.quickPlayPl);
        if (pl?.tracks?.[0]) onPlayTrack?.(pl.tracks[0], pl.tracks);
      });
    }

    // Lazily load personal mix based on user's liked/followed artists without blocking initial paint
    if (state.homeGenre === 0) {
      const seeds = collectSeedArtistIds().join(',');
      if (seeds && seeds !== state.homeMixKey) {
        void ensureHomeMix().then((loaded) => {
          if (loaded?.tracks?.length && homeRoot && !homeRoot.hidden && state.homeGenre === 0) {
            void renderHomePage();
          }
        });
      }
    }
  }

  // --- Dedicated Favorites Page (Listener Mode) ---
  let displayedFavorites = [];
  function getFilteredFavorites(allFavs = getAllFavoriteTracks()) {
    const q = state.favoritesQuery.trim().toLowerCase();
    const matches = libraryMatcher(q);
    const filtered = allFavs.filter(
      (t) =>
        (!q || matches(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name))) &&
        (!state.favoritesOfflineOnly || isTrackOffline(t)),
    );
    const sort = state.favoritesSort || 'recent';
    if (sort === 'title') {
      filtered.sort((a, b) => String(a.title || '').localeCompare(String(b.title || ''), 'ru'));
    } else if (sort === 'artist') {
      filtered.sort((a, b) => String(a.artist || '').localeCompare(String(b.artist || ''), 'ru'));
    } else if (sort === 'duration') {
      filtered.sort((a, b) => Number(b.duration_sec || 0) - Number(a.duration_sec || 0));
    }
    return filtered;
  }

  function renderFavoritesPage() {
    if (!favoritesRoot) return;
    const allFavs = getAllFavoriteTracks();
    registerTracks(allFavs);
    const q = state.favoritesQuery.trim().toLowerCase();
    const filtered = getFilteredFavorites(allFavs);
    displayedFavorites = filtered;
    const isFiltered = Boolean(q || state.favoritesOfflineOnly);

    const existingSearch = favoritesRoot.querySelector('#favorites-search-input');
    const keepFocus = existingSearch && document.activeElement === existingSearch;
    const selStart = keepFocus ? existingSearch.selectionStart : null;
    const selEnd = keepFocus ? existingSearch.selectionEnd : null;

    if (!favoritesRoot.querySelector('.favorites-shell')) {
      favoritesRoot.innerHTML = `<div class="favorites-shell">
        <div class="detail-hero favorites-hero">
          <div class="detail-cover favorites-cover">${iconMarkup('heart')}</div>
          <div class="detail-meta">
            <span class="kind-badge" style="width:fit-content">Коллекция</span>
            <h1>Любимое</h1>
            <div class="detail-sub" id="favorites-meta-sub"></div>
            <div class="detail-actions">
              <button type="button" class="music-btn-primary" id="favorites-play-all">${iconMarkup('play')}Слушать</button>
              <button type="button" class="music-btn-secondary" id="favorites-shuffle-all">${iconMarkup('shuffle')}Перемешать</button>
            </div>
          </div>
        </div>
        <div class="favorites-toolbar">
          <div class="music-inline-search">
            ${iconMarkup('search')}
            <input id="favorites-search-input" spellcheck="false" type="search" placeholder="Найти в любимом…" aria-label="Поиск в любимом" />
          </div>
          <select id="favorites-sort-select" class="music-sort-select" aria-label="Сортировка любимых треков">
            <option value="recent">Недавно добавленные</option>
            <option value="title">По названию (А–Я)</option>
            <option value="artist">По исполнителю</option>
            <option value="duration">По длительности</option>
          </select>
          <button type="button" id="favorites-offline-toggle" class="pill-chip" aria-pressed="false" title="Показать только скачанные и кешированные треки">${iconMarkup('hard-drive')}Офлайн</button>
        </div>
        <div id="favorites-tracks-body"></div>
      </div>`;

      const searchInput = favoritesRoot.querySelector('#favorites-search-input');
      searchInput.addEventListener('input', () => {
        state.favoritesQuery = searchInput.value;
        renderFavoritesPage();
      });
      const offBtn = favoritesRoot.querySelector('#favorites-offline-toggle');
      offBtn.addEventListener('click', () => {
        state.favoritesOfflineOnly = !state.favoritesOfflineOnly;
        offBtn.classList.toggle('active', state.favoritesOfflineOnly);
        offBtn.setAttribute('aria-pressed', String(state.favoritesOfflineOnly));
        renderFavoritesPage();
      });
      const sortSel = favoritesRoot.querySelector('#favorites-sort-select');
      sortSel?.addEventListener('change', () => {
        state.favoritesSort = sortSel.value;
        renderFavoritesPage();
      });
      favoritesRoot.querySelector('#favorites-play-all').addEventListener('click', () => {
        const list = getFilteredFavorites();
        if (isCollectionLoaded(list)) {
          engine.toggle();
          syncDetailPlayButton();
        } else if (list[0]) {
          onPlayTrack?.(list[0], list);
        }
      });
      favoritesRoot.querySelector('#favorites-shuffle-all').addEventListener('click', () => {
        const list = [...getFilteredFavorites()];
        if (!list.length) return;
        for (let i = list.length - 1; i > 0; i--) {
          const j = Math.floor(Math.random() * (i + 1));
          [list[i], list[j]] = [list[j], list[i]];
        }
        onPlayTrack?.(list[0], list);
      });
    }

    favoritesRoot.querySelector('#favorites-meta-sub').textContent = isFiltered
      ? `${pluralTracks(filtered.length)} из ${allFavs.length}${collectionDuration(filtered)}`
      : pluralTracks(allFavs.length) + collectionDuration(allFavs);
    favoritesRoot.querySelector('#favorites-play-all').disabled = !filtered.length;
    favoritesRoot.querySelector('#favorites-shuffle-all').disabled = filtered.length < 2;
    const searchEl = favoritesRoot.querySelector('#favorites-search-input');
    if (searchEl && searchEl.value !== state.favoritesQuery) searchEl.value = state.favoritesQuery;
    const sortEl = favoritesRoot.querySelector('#favorites-sort-select');
    if (sortEl && sortEl.value !== state.favoritesSort) sortEl.value = state.favoritesSort;
    const offBtn = favoritesRoot.querySelector('#favorites-offline-toggle');
    if (offBtn) {
      offBtn.classList.toggle('active', state.favoritesOfflineOnly);
      offBtn.setAttribute('aria-pressed', String(state.favoritesOfflineOnly));
    }

    const body = favoritesRoot.querySelector('#favorites-tracks-body');
    if (!filtered.length) {
      stopBatch(body);
      body.innerHTML = `<div class="music-empty-box">${iconMarkup('heart')}<h3>${q || state.favoritesOfflineOnly ? 'Ничего не найдено' : 'Любимых треков пока нет'}</h3><p>${q ? 'Попробуйте изменить запрос.' : state.favoritesOfflineOnly ? 'Нет офлайн-треков среди любимых.' : 'Нажимайте на сердце у понравившихся песен — они соберутся здесь.'}</p></div>`;
    } else {
      showTrackBatches(body, filtered, [
        state.mode,
        q,
        state.favoritesSort,
        state.favoritesOfflineOnly,
      ]);
    }

    if (keepFocus && searchEl) {
      searchEl.focus({ preventScroll: true });
      if (selStart !== null && selEnd !== null) searchEl.setSelectionRange(selStart, selEnd);
    }
    syncDetailPlayButton();
  }

  async function renderCatalogSearch() {
    if (!catalogRoot) return;
    const body = catalogRoot.querySelector('#catalog-results-body');
    if (!body) return;

    if (!state.query) {
      const charts = await loadCharts();
      if (state.query) return;
      const history = (state.library.searchHistory || [])
        .map((item) => (typeof item === 'string' ? item : String(item?.query || '')).trim())
        .filter((q) => q && q !== '[object Object]');
      const historyHtml = history.length
        ? `<div class="search-history-section">
            <div class="music-section-head">
              <h2>Недавний поиск</h2>
              <button type="button" class="text-action-btn" id="clear-search-hist-btn">Очистить всё</button>
            </div>
            <div class="history-chips-row">
              ${history
                .map(
                  (q) =>
                    `<span class="search-history-pill"><button type="button" class="search-history-term" data-hist-query="${esc(q)}">${iconMarkup('clock')}<span>${esc(q)}</span></button><button type="button" class="search-history-del" data-hist-del="${esc(q)}" aria-label="Удалить «${esc(q)}»" title="Удалить из истории">${iconMarkup('close')}</button></span>`,
                )
                .join('')}
            </div>
          </div>`
        : '';

      const show = (type) => state.catalogType === 'all' || type === state.catalogType;
      const chartTracks = show('tracks') ? charts?.tracks?.slice(0, 8) || [] : [];
      const chartArtists = show('artists') ? charts?.artists?.slice(0, 10) || [] : [];
      const chartAlbums = show('albums') ? charts?.albums?.slice(0, 10) || [] : [];

      const nextHtml = `${historyHtml}
        ${
          chartTracks.length
            ? `<div><div class="music-section-head"><h2>Популярно сейчас</h2></div><div class="music-track-list">${chartTracks
                .map((t, i) => renderTrackRow(t, i))
                .join('')}</div></div>`
            : chartArtists.length || chartAlbums.length
              ? ''
              : `<div class="music-empty-box">${iconMarkup('search')}<h3>Найдите любимую музыку</h3><p>Введите название трека, альбома или имя исполнителя.</p></div>`
        }
        ${
          chartArtists.length
            ? `<div><div class="music-section-head"><h2>Артисты</h2></div><div class="music-rail">${chartArtists.map(renderArtistCard).join('')}</div></div>`
            : ''
        }
        ${
          chartAlbums.length
            ? `<div><div class="music-section-head"><h2>Альбомы</h2></div><div class="music-rail">${chartAlbums.map(renderAlbumCard).join('')}</div></div>`
            : ''
        }`;

      if (body.dataset.emptyRenderedSig === nextHtml) {
        syncPlayingRows();
        syncRowLikes();
        syncRowPlaylists();
        return;
      }
      body.dataset.emptyRenderedSig = nextHtml;
      body.innerHTML = nextHtml;

      wireTrackContainer(body, chartTracks);
      body.querySelector('#clear-search-hist-btn')?.addEventListener('click', async () => {
        await api('/api/music/search-history', { method: 'DELETE' });
        await refreshMusicLibrary();
        await renderCatalogSearch();
      });
      for (const btn of body.querySelectorAll('[data-hist-query]')) {
        btn.addEventListener('click', () => {
          const input = catalogRoot.querySelector('#catalog-search-input');
          if (input) input.value = btn.dataset.histQuery;
          catalogRoot.querySelector('#catalog-search-clear').hidden = false;
          void runCatalogSearch(btn.dataset.histQuery);
        });
      }
      for (const btn of body.querySelectorAll('[data-hist-del]')) {
        btn.addEventListener('click', async () => {
          await api('/api/music/search-history?q=' + encodeURIComponent(btn.dataset.histDel), {
            method: 'DELETE',
          });
          await refreshMusicLibrary();
          await renderCatalogSearch();
        });
      }
      return;
    }

    delete body.dataset.emptyRenderedSig;
    const d = state.searchData;
    if (!d) return;
    const tracks = d.tracks || [];
    const unverified = d.unverifiedTracks || [];
    const artists = d.artists || [];
    const albums = d.albums || [];

    if (!tracks.length && !unverified.length && !artists.length && !albums.length) {
      if (catalogRoot.querySelector('#device-matches')) {
        body.replaceChildren();
        return;
      }
      body.innerHTML = `<div class="music-empty-box">${iconMarkup('music-2')}<h3>Ничего не найдено</h3><p>Попробуйте написать имя исполнителя по-русски или введите часть названия песни.</p></div>`;
      return;
    }

    const unverifiedSectionHtml =
      unverified.length && ['all', 'tracks'].includes(state.catalogType)
        ? `<section class="unverified-search-section" id="catalog-unverified-section">
            <div class="music-section-head">
              <h2>Загрузки пользователей и непроверенные записи <span class="track-total">${unverified.length}</span></h2>
            </div>
            <p class="hint unverified-section-hint">Показываются отдельно от официального каталога с указанием источника и автора загрузки.</p>
            <div class="music-track-list" id="catalog-unverified-list">${unverified
              .map((t, i) => renderTrackRow(t, i))
              .join('')}</div>
          </section>`
        : '';

    let html = '';
    if (state.catalogType === 'all') {
      const top4 = tracks.slice(0, 4);
      if (d.topResult || top4.length) {
        html += `<div class="search-hero-grid">
          <div>
            <div class="music-section-head"><h2>Лучший результат</h2></div>
            ${renderTopResultCard(d.topResult || (tracks[0] ? { kind: 'track', item: tracks[0] } : null))}
          </div>
          <div>
            <div class="music-section-head"><h2>Треки</h2>${resultLink('tracks', 'Все треки')}</div>
            <div class="music-track-list">${top4.map((t, i) => renderTrackRow(t, i, { compact: true })).join('')}</div>
          </div>
        </div>`;
      }
      if (artists.length) {
        html += `<div><div class="music-section-head"><h2>Артисты</h2>${resultLink('artists', 'Показать всех')}</div><div class="music-rail">${artists.map(renderArtistCard).join('')}</div></div>`;
      }
      if (albums.length) {
        html += `<div><div class="music-section-head"><h2>Альбомы</h2>${resultLink('albums', 'Все альбомы')}</div><div class="music-rail">${albums.map(renderAlbumCard).join('')}</div></div>`;
      }
      html += unverifiedSectionHtml;
    } else if (state.catalogType === 'tracks') {
      html =
        (tracks.length
          ? `<div class="music-track-list" id="catalog-official-list">${tracks.map((t, i) => renderTrackRow(t, i)).join('')}</div>`
          : '') + unverifiedSectionHtml;
    } else if (state.catalogType === 'artists') {
      html = `<div class="music-grid">${artists.map(renderArtistCard).join('')}</div>`;
    } else if (state.catalogType === 'albums') {
      html = `<div class="music-grid">${albums.map(renderAlbumCard).join('')}</div>`;
    }

    body.innerHTML =
      (d.correctedQuery
        ? `<div class="music-section-head"><span>Поиск в другой раскладке · <strong>${esc(d.correctedQuery)}</strong></span><button type="button" class="pill-chip" data-use-correction>Заменить запрос</button></div>`
        : '') + html;
    body.querySelector('[data-use-correction]')?.addEventListener('click', () => {
      const input = catalogRoot.querySelector('#catalog-search-input');
      input.value = d.correctedQuery;
      input.focus();
      void runCatalogSearch(input.value);
    });
    wireTrackContainer(body, tracks);
    const unverifiedBox = body.querySelector('#catalog-unverified-list');
    if (unverifiedBox && unverified.length) wireTrackContainer(unverifiedBox, unverified);
    if (state.catalogType === 'tracks' && (tracks.length || unverified.length)) continueTracks(body, d);
  }

  function resultLink(type, label) {
    return `<button class="results-link" type="button" data-results-tab="${type}">${iconMarkup('arrow')}${label}</button>`;
  }

  function continueTracks(body, data) {
    const list = body.querySelector('#catalog-official-list') || body.querySelector('.music-track-list');
    const signal = searchAbort?.signal;
    const more = document.createElement('button');
    more.type = 'button';
    more.className = 'more-tracks';
    more.textContent = 'Показать ещё';
    const unverifiedSec = body.querySelector('#catalog-unverified-section');
    if (unverifiedSec) unverifiedSec.before(more);
    else body.append(more);
    const query = data.correctedQuery || state.query;
    const mode = state.mode;
    const active = () =>
      more.isConnected && !signal?.aborted && data === state.searchData && mode === state.mode;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) void load();
      },
      { rootMargin: '0px 0px 240px' },
    );
    signal?.addEventListener('abort', () => observer.disconnect(), { once: true });
    async function load() {
      if (!active() || more.disabled) return;
      observer.disconnect();
      more.disabled = true;
      more.textContent = 'Загрузка…';
      const index = data.nextIndex ?? 25;
      try {
        const srcParam = activeCatalogSourcesParam();
        const result = await fetch(
          '/api/catalog/search?type=tracks&record=0&index=' +
            index +
            '&q=' +
            encodeURIComponent(query) +
            (srcParam ? '&sources=' + encodeURIComponent(srcParam) : ''),
          { signal, headers: { 'X-YouMP3-Mode': mode } },
        );
        if (!result.ok) throw new Error();
        const page = await result.json();
        if (!active()) return;
        const ids = new Set((data.tracks || []).map((t) => t.id));
        if (list) {
          for (const track of page.tracks || []) {
            if (!track.id || ids.has(track.id)) continue;
            ids.add(track.id);
            list.insertAdjacentHTML('beforeend', renderTrackRow(track, data.tracks.length));
            data.tracks.push(track);
          }
        }
        if (Array.isArray(page.unverifiedTracks) && page.unverifiedTracks.length) {
          data.unverifiedTracks = data.unverifiedTracks || [];
          const uIds = new Set(data.unverifiedTracks.map((t) => t.id));
          let uList = body.querySelector('#catalog-unverified-list');
          for (const track of page.unverifiedTracks) {
            if (!track.id || uIds.has(track.id)) continue;
            uIds.add(track.id);
            if (!uList) {
              body.insertAdjacentHTML(
                'beforeend',
                `<section class="unverified-search-section" id="catalog-unverified-section">
                  <div class="music-section-head"><h2>Загрузки пользователей и непроверенные записи <span class="track-total">0</span></h2></div>
                  <p class="hint unverified-section-hint">Показываются отдельно от официального каталога с указанием источника и автора загрузки.</p>
                  <div class="music-track-list" id="catalog-unverified-list"></div>
                </section>`,
              );
              uList = body.querySelector('#catalog-unverified-list');
            }
            uList.insertAdjacentHTML('beforeend', renderTrackRow(track, data.unverifiedTracks.length));
            data.unverifiedTracks.push(track);
          }
          const uTotal = body.querySelector('#catalog-unverified-section .track-total');
          if (uTotal) uTotal.textContent = String(data.unverifiedTracks.length);
          if (uList) wireTrackContainer(uList, data.unverifiedTracks);
        }
        data.nextIndex = page.nextIndex > index ? page.nextIndex : null;
        if (data.nextIndex === null) return more.remove();
        more.textContent = 'Показать ещё';
        observer.observe(more);
      } catch {
        more.textContent = 'Не удалось загрузить. Повторить';
      } finally {
        more.disabled = false;
      }
    }
    more.onclick = load;
    if (data.nextIndex === null) more.remove();
    else observer.observe(more);
  }

  // --- Detail Pages: Artist, Album, Playlist ---
  const detailStack = [];
  function rememberDetail() {
    if (!detailRoot.hidden && state.detail?.data) {
      detailStack.push({ detail: state.detail, scroll: detailRoot.parentElement.scrollTop });
      if (detailStack.length > 12) detailStack.shift();
    } else {
      detailStack.length = 0;
      const page = document.body.dataset.page;
      state.returnPage = ['home', 'favorites', 'library', 'discover'].includes(page)
        ? page
        : 'home';
    }
  }
  function backFromDetail() {
    abortArtistBackgroundWork();
    if (typeof onNavigateBack === 'function' && onNavigateBack()) {
      return;
    }
    const previous = detailStack.pop();
    if (!previous) {
      state.detail = null;
      onShowPage?.(state.returnPage || (state.mode === 'listener' ? 'home' : 'discover'));
      return;
    }
    state.detail = previous.detail;
    state.activePlaylistId = state.detail.kind === 'playlist' ? state.detail.id : '';
    onSidebarPlaylistsChanged?.(state.library.playlists, state.activePlaylistId);
    renderDetail();
    detailRoot.parentElement.scrollTop = previous.scroll;
  }

  function getDetailSnapshot() {
    if (!state.detail) return null;
    return {
      kind: state.detail.kind,
      id: state.detail.id,
      data: state.detail.data,
      query: state.detail.query || '',
    };
  }

  function restoreDetailSnapshot(snap) {
    abortArtistBackgroundWork();
    if (!snap) {
      state.detail = null;
      state.activePlaylistId = '';
      onSidebarPlaylistsChanged?.(state.library.playlists, '');
      return;
    }
    state.detail = { ...snap };
    state.activePlaylistId = snap.kind === 'playlist' ? snap.id : '';
    onSidebarPlaylistsChanged?.(state.library.playlists, state.activePlaylistId);
    if (snap.data) {
      renderDetail();
      if (snap.kind === 'artist' && snap.data.supplementsStatus === 'idle' && !snap.data.offline) {
        void loadArtistSupplements(snap.data);
      } else if (
        snap.kind === 'artist-tracks' &&
        !snap.data.tracksAutoLoaded &&
        !snap.data.tracksLoading &&
        !snap.data.offline
      ) {
        void autoLoadArtistTracks(snap.data);
      }
    } else if (snap.kind === 'artist') {
      void openArtist(snap.id);
    } else if (snap.kind === 'album') {
      void openAlbum(snap.id);
    } else if (snap.kind === 'catalog-playlist') {
      void openCatalogPlaylist(snap.id);
    } else if (snap.kind === 'playlist') {
      const pl = state.library.playlists.find((p) => p.id === snap.id);
      if (pl) {
        state.detail.data = pl;
        renderDetail();
      }
    }
  }

  function renderArtistSupplementsSlot(artistData) {
    if (!detailRoot || state.detail?.kind !== 'artist' || state.detail.data !== artistData) return;
    const slot = detailRoot.querySelector('#artist-supplements-slot');
    if (!slot) return;
    const exclusiveTracks = artistData.exclusiveTracks || [];
    if (!exclusiveTracks.length) {
      slot.innerHTML = '';
      return;
    }
    const hasSoundCloud = exclusiveTracks.some(
      (t) => normalizeCatalogSource(t.source) === 'soundcloud',
    );
    const heading = hasSoundCloud
      ? 'Дополнительно на SoundCloud и других площадках'
      : 'Дополнительно на других площадках';
    slot.innerHTML = `<section class="artist-supplements-section">
      <div class="music-section-head">
        <h2>${heading} <span class="track-total">${exclusiveTracks.length}</span></h2>
      </div>
      <p class="hint unverified-section-hint">Подтверждённые публикации артиста, которых нет в основном каталоге.</p>
      <div class="music-track-list" id="detail-exclusive-tracks">${exclusiveTracks
        .map((t, i) => renderTrackRow(t, i, { showSourceChip: true }))
        .join('')}</div>
    </section>`;
    const exclBox = slot.querySelector('#detail-exclusive-tracks');
    if (exclBox) wireTrackContainer(exclBox, exclusiveTracks);
  }

  async function loadArtistSupplements(artistData) {
    if (!artistData?.id || artistData.offline) return;
    if (artistData.supplementsStatus === 'done' || artistData.supplementsStatus === 'loading') {
      return;
    }
    abortArtistSupplements();
    const controller = new AbortController();
    artistSupplementsAbort = controller;
    artistData.supplementsStatus = 'loading';
    const srcParam = activeCatalogSourcesParam();
    try {
      const res = await api(
        `/api/catalog/artist/${encodeURIComponent(artistData.id)}/supplements${srcParam ? '?sources=' + encodeURIComponent(srcParam) : ''}`,
        { signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      const incoming = Array.isArray(res?.exclusiveTracks) ? res.exclusiveTracks : [];
      artistData.exclusiveTracks = incoming;
      artistData.linkedSources = Array.isArray(res?.linkedSources) ? res.linkedSources : [];
      artistData.supplementsSources = res?.sources || null;
      artistData.supplementsStatus = 'done';
      registerTracks(incoming);
      renderArtistSupplementsSlot(artistData);
    } catch (err) {
      if (err?.name === 'AbortError' || controller.signal.aborted) {
        artistData.supplementsStatus = 'idle';
        return;
      }
      artistData.supplementsStatus = 'error';
    } finally {
      if (artistSupplementsAbort === controller) artistSupplementsAbort = null;
    }
  }

  async function openArtist(artistId) {
    if (!artistId) return;
    abortArtistBackgroundWork();
    rememberDetail();
    state.activePlaylistId = '';
    onSidebarPlaylistsChanged?.(state.library.playlists, '');
    state.detail = { kind: 'artist', id: artistId, data: null };
    onShowPage?.('detail');
    renderDetailLoading();
    try {
      const srcParam = activeCatalogSourcesParam();
      const data = await api(
        `/api/catalog/artist/${artistId}${srcParam ? '?sources=' + encodeURIComponent(srcParam) : ''}`,
      );
      if (state.detail?.kind !== 'artist' || state.detail.id !== artistId) return;
      const popularTracks = Array.isArray(data.popularTracks)
        ? data.popularTracks
        : data.topTracks || [];
      const allTracks =
        Array.isArray(data.allTracks) && data.allTracks.length
          ? data.allTracks
          : data.topTracks || popularTracks;
      const tracksMeta = data.tracksMeta || {
        total: null,
        page: 0,
        perPage: allTracks.length,
        hasMore: false,
        nextPage: null,
        cursor: null,
        strategy: 'complete',
      };
      const artistData = {
        ...data.artist,
        popularTracks,
        topTracks: popularTracks.length ? popularTracks : data.topTracks || [],
        allTracks: [...allTracks],
        tracksMeta: { ...tracksMeta },
        tracksAutoLoaded: !tracksMeta.hasMore && tracksMeta.strategy !== 'albums_fallback',
        tracksLoading: false,
        tracksLoadError: null,
        exclusiveTracks: data.exclusiveTracks || [],
        linkedSources: data.linkedSources || [],
        supplementsStatus: 'idle',
        requestedArtistId: Number(data.requestedArtistId || artistId),
        canonicalArtistId: Number(data.canonicalArtistId || data.artist?.id || artistId),
        linkedArtistIds: Array.isArray(data.linkedArtistIds)
          ? data.linkedArtistIds.map(Number)
          : [Number(data.artist?.id || artistId)],
        offline: Boolean(data.offline),
        albums: data.albums || [],
        related: data.related || [],
      };
      state.detail = {
        kind: 'artist',
        id: artistData.id || artistId,
        data: artistData,
      };
      registerTracks(artistData.popularTracks);
      registerTracks(artistData.allTracks);
      registerTracks(artistData.exclusiveTracks);
      renderDetail();
      if (!artistData.offline) {
        void loadArtistSupplements(artistData);
      }
    } catch (err) {
      if (state.detail?.kind === 'artist' && state.detail.id === artistId)
        renderDetailError(err.message);
    }
  }

  async function openAlbum(albumId) {
    if (!albumId) return;
    abortArtistBackgroundWork();
    rememberDetail();
    state.activePlaylistId = '';
    onSidebarPlaylistsChanged?.(state.library.playlists, '');
    state.detail = { kind: 'album', id: albumId, data: null };
    onShowPage?.('detail');
    renderDetailLoading();
    try {
      const data = await api(`/api/catalog/album/${albumId}`);
      if (state.detail?.kind !== 'album' || state.detail.id !== albumId) return;
      state.detail = { kind: 'album', id: albumId, data: { ...data.album, tracks: data.tracks } };
      registerTracks(data.tracks || []);
      renderDetail();
    } catch (err) {
      if (state.detail?.kind === 'album' && state.detail.id === albumId)
        renderDetailError(err.message);
    }
  }

  async function openCatalogPlaylist(playlistId) {
    const id = String(playlistId || '').trim();
    if (!id) return;
    abortArtistBackgroundWork();
    rememberDetail();
    state.activePlaylistId = '';
    onSidebarPlaylistsChanged?.(state.library.playlists, '');
    state.detail = { kind: 'catalog-playlist', id, data: null };
    onShowPage?.('detail');
    renderDetailLoading();
    try {
      const data = await api(`/api/catalog/playlist/${encodeURIComponent(id)}`);
      if (state.detail?.kind !== 'catalog-playlist' || state.detail.id !== id) return;
      state.detail = {
        kind: 'catalog-playlist',
        id,
        data: { ...data.playlist, tracks: data.tracks },
      };
      registerTracks(data.tracks || []);
      renderDetail();
    } catch (err) {
      if (state.detail?.kind === 'catalog-playlist' && state.detail.id === id)
        renderDetailError(err.message);
    }
  }

  function openArtistAllTracks(artistData) {
    if (!artistData) return;
    abortArtistTracksLoad();
    rememberDetail();
    if (!Array.isArray(artistData.allTracks) || !artistData.allTracks.length) {
      artistData.allTracks = [...(artistData.topTracks || [])];
    }
    state.detail = {
      kind: 'artist-tracks',
      id: artistData.id,
      data: artistData,
      query: '',
    };
    onShowPage?.('detail');
    renderDetail();
    if (!artistData.tracksAutoLoaded && !artistData.tracksLoading && !artistData.offline) {
      void autoLoadArtistTracks(artistData);
    }
  }

  function openPlaylist(playlistId) {
    const pl = state.library.playlists.find((p) => p.id === playlistId);
    if (!pl) return;
    abortArtistBackgroundWork();
    detailStack.length = 0;
    state.activePlaylistId = playlistId;
    onSidebarPlaylistsChanged?.(state.library.playlists, playlistId);
    state.detail = { kind: 'playlist', id: playlistId, data: pl };
    onShowPage?.('detail');
    renderDetail();
  }

  function renderDetailLoading() {
    if (!detailRoot) return;
    detailRoot.innerHTML = `<div class="detail-back-bar"><button type="button" class="detail-back-btn" id="detail-back">${iconMarkup('chevron-left')}Назад</button></div><div class="music-empty-box"><p>Загружаем…</p></div>`;
    detailRoot.querySelector('#detail-back')?.addEventListener('click', backFromDetail);
  }

  function renderDetailError(msg) {
    if (!detailRoot) return;
    detailRoot.innerHTML = `<div class="detail-back-bar"><button type="button" class="detail-back-btn" id="detail-back">${iconMarkup('chevron-left')}Назад</button></div><div class="music-empty-box">${iconMarkup('circle-alert')}<h3>Не удалось открыть</h3><p>${esc(msg)}</p></div>`;
    detailRoot.querySelector('#detail-back')?.addEventListener('click', backFromDetail);
  }

  function updateArtistTracksLoader(data) {
    if (!detailRoot || state.detail?.kind !== 'artist-tracks' || state.detail.data !== data) return;
    const box = detailRoot.querySelector('#artist-tracks-loader');
    if (!box) return;
    if (data.tracksLoading) {
      const loaded = (data.allTracks || []).length;
      const total = Number(data.tracksMeta?.total || 0);
      const progress = total > loaded ? ` (${loaded} из ${total})` : loaded ? ` (${loaded})` : '';
      box.hidden = false;
      box.innerHTML = `<span class="artist-tracks-spinner" aria-hidden="true"></span><span>Загружаем остальные треки${esc(progress)}…</span>`;
      return;
    }
    if (data.tracksLoadError) {
      box.hidden = false;
      box.innerHTML = `<span class="artist-tracks-err">Не удалось догрузить все треки.</span><button type="button" class="pill-chip" id="artist-tracks-retry">Повторить</button>`;
      box.querySelector('#artist-tracks-retry')?.addEventListener('click', () => {
        data.tracksLoadError = null;
        void autoLoadArtistTracks(data);
      });
      return;
    }
    box.hidden = true;
    box.innerHTML = '';
  }

  function appendArtistAllTracksRows(data, addedTracks) {
    if (!detailRoot || state.detail?.kind !== 'artist-tracks' || state.detail.data !== data) return;
    const allTracks = data.allTracks || [];
    const subEl = detailRoot.querySelector('#artist-tracks-sub');
    if (subEl) {
      subEl.textContent = pluralTracks(allTracks.length) + collectionDuration(allTracks);
    }
    if (!addedTracks.length) return;

    const query = String(state.detail.query || '').trim();
    const matcher = query ? libraryMatcher(query) : null;
    const matching = matcher
      ? addedTracks.filter((t) =>
          matcher(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name)),
        )
      : addedTracks;

    const tracksEl = detailRoot.querySelector('#detail-tracks');
    if (tracksEl && matching.length) {
      const emptyBox = tracksEl.querySelector('.music-empty-box');
      if (emptyBox) emptyBox.remove();
      const startIndex = artistTracksLiveQueue.length;
      const html = matching
        .map((t, offset) =>
          renderTrackRow(t, startIndex + offset, { primarySource: data.source || '' }),
        )
        .join('');
      tracksEl.insertAdjacentHTML('beforeend', html);
      artistTracksLiveQueue.push(...matching);
      observeCredits(tracksEl);
      syncPlayingRows();
    }

    const playAll = detailRoot.querySelector('#detail-play-all');
    if (playAll) playAll.disabled = !artistTracksLiveQueue.length;
    const shuffleAll = detailRoot.querySelector('#detail-shuffle-all');
    if (shuffleAll) shuffleAll.disabled = artistTracksLiveQueue.length < 2;
  }

  // Automatically paginate remaining artist tracks without re-rendering the page, losing scroll/filter, or interrupting playback.
  async function autoLoadArtistTracks(data) {
    if (!data || data.tracksLoading || data.tracksAutoLoaded || data.offline) return;
    abortArtistTracksLoad();
    const controller = new AbortController();
    artistTracksAbort = controller;
    const signal = controller.signal;

    data.tracksLoading = true;
    data.tracksLoadError = null;
    updateArtistTracksLoader(data);

    const seen = new Set();
    const rememberTrack = (t) => {
      if (!t) return;
      if (t.id) seen.add(String(t.id));
      if (t.isrc) seen.add('isrc:' + String(t.isrc).toUpperCase());
      const dk = trackDedupeKey(t);
      if (dk) seen.add('k:' + dk);
    };
    const isKnownTrack = (t) => {
      if (!t || !t.id) return true;
      if (seen.has(String(t.id))) return true;
      if (t.isrc && seen.has('isrc:' + String(t.isrc).toUpperCase())) return true;
      const dk = trackDedupeKey(t);
      if (dk && seen.has('k:' + dk)) return true;
      return false;
    };
    for (const t of data.allTracks || []) rememberTrack(t);

    const meta = (data.tracksMeta = {
      total: null,
      page: 0,
      perPage: 50,
      hasMore: false,
      nextPage: null,
      cursor: null,
      strategy: 'complete',
      ...(data.tracksMeta || {}),
    });

    try {
      if (meta.strategy === 'albums_fallback') {
        // Bounded fallback ONLY when provider exposes no paginated artist tracks endpoint.
        const albums = (data.albums || []).slice(0, 24);
        let idx = Number(data.releaseIndex || 0);
        const CONCURRENCY = 2;
        while (idx < albums.length) {
          if (signal.aborted || state.detail?.kind !== 'artist-tracks' || state.detail.data !== data) {
            return;
          }
          const batch = albums.slice(idx, idx + CONCURRENCY);
          const releases = await Promise.all(
            batch.map((a) =>
              api('/api/catalog/album/' + encodeURIComponent(a.id), { signal }).catch(() => null),
            ),
          );
          if (signal.aborted || state.detail?.kind !== 'artist-tracks' || state.detail.data !== data) {
            return;
          }
          const added = [];
          for (const rel of releases) {
            if (!rel?.tracks) continue;
            for (const tr of rel.tracks) {
              if (isKnownTrack(tr)) continue;
              const matchesArtist =
                Number(tr.artist_id) === Number(data.id) ||
                getTrackArtists(tr).some((a) => Number(a.id) === Number(data.id));
              if (!matchesArtist) continue;
              rememberTrack(tr);
              data.allTracks.push(tr);
              added.push(tr);
            }
          }
          idx += batch.length;
          data.releaseIndex = idx;
          if (added.length) {
            registerTracks(added);
            appendArtistAllTracksRows(data, added);
          }
          updateArtistTracksLoader(data);
        }
        data.tracksAutoLoaded = true;
        meta.hasMore = false;
        return;
      }

      const MAX_PAGES = 40;
      const visitedSteps = new Set();
      let steps = 0;

      while (meta.hasMore && steps < MAX_PAGES) {
        if (signal.aborted || state.detail?.kind !== 'artist-tracks' || state.detail.data !== data) {
          return;
        }
        const reqPage = meta.nextPage != null ? Number(meta.nextPage) : Number(meta.page || 0) + 1;
        const reqCursor = meta.cursor ? String(meta.cursor) : '';
        const stepKey = reqCursor ? `c:${reqCursor}` : `p:${reqPage}`;
        if (visitedSteps.has(stepKey)) {
          meta.hasMore = false;
          data.tracksAutoLoaded = true;
          break;
        }
        visitedSteps.add(stepKey);
        steps++;

        const qs = new URLSearchParams({ page: String(reqPage), page_size: '50' });
        if (reqCursor) qs.set('cursor', reqCursor);
        const res = await api(
          `/api/catalog/artist/${encodeURIComponent(data.id)}/tracks?${qs.toString()}`,
          { signal },
        );
        if (signal.aborted || state.detail?.kind !== 'artist-tracks' || state.detail.data !== data) {
          return;
        }

        const incoming = Array.isArray(res?.tracks) ? res.tracks : [];
        const added = [];
        for (const tr of incoming) {
          if (isKnownTrack(tr)) continue;
          rememberTrack(tr);
          data.allTracks.push(tr);
          added.push(tr);
        }
        if (added.length) {
          registerTracks(added);
          appendArtistAllTracksRows(data, added);
        }

        meta.page = Number(res?.page ?? reqPage);
        if (res?.total != null) meta.total = Number(res.total);
        const nextPage = res?.nextPage != null ? Number(res.nextPage) : null;
        const nextCursor = res?.nextCursor ? String(res.nextCursor) : null;
        const more = Boolean(res?.hasMore) && (nextPage != null || Boolean(nextCursor));
        meta.hasMore = more;
        meta.nextPage = nextPage;
        meta.cursor = nextCursor;

        if (!more || (!incoming.length && !nextCursor)) {
          meta.hasMore = false;
          data.tracksAutoLoaded = true;
          break;
        }
        updateArtistTracksLoader(data);
      }

      if (steps >= MAX_PAGES || !meta.hasMore) {
        meta.hasMore = false;
        data.tracksAutoLoaded = true;
      }
    } catch (err) {
      if (err?.name === 'AbortError' || signal.aborted) return;
      data.tracksLoadError = err?.message || 'Ошибка загрузки';
    } finally {
      data.tracksLoading = false;
      if (artistTracksAbort === controller) artistTracksAbort = null;
      updateArtistTracksLoader(data);
    }
  }

  function wirePlaylistOrder(container, playlist) {
    const tracks = playlist.tracks;
    if (tracks.length < 2) return;
    const mode = state.mode;
    const indexOfRow = (row) => (row ? Number(row.dataset.playlistIndex) : -1);
    let busy = false;
    const clearMark = () =>
      container.querySelectorAll('[data-move-edge]').forEach((el) => el.removeAttribute('data-move-edge'));

    async function move(from, to, keyboard = false) {
      if (
        busy ||
        mode !== state.mode ||
        !container.isConnected ||
        from === to ||
        from < 0 ||
        to < 0 ||
        !tracks[from] ||
        !tracks[to]
      )
        return;
      busy = true;
      container.setAttribute('aria-busy', 'true');
      const trackId = tracks[from].id;
      const targetId = tracks[to].id;

      // Optimistic DOM reorder for instant visual feedback
      const fromRow = container.querySelector(`.music-track-row[data-playlist-index="${from}"]`);
      const toRow = container.querySelector(`.music-track-row[data-playlist-index="${to}"]`);
      if (fromRow && toRow && fromRow !== toRow) {
        if (to > from) toRow.after(fromRow);
        else toRow.before(fromRow);
      }

      try {
        await api(`/api/music/playlists/${encodeURIComponent(playlist.id)}/tracks`, {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ trackId, targetId }),
        });
        if (mode !== state.mode) return;
        const batch = batches.get(container);
        if (batch) batch.shown = Math.max(batch.shown, to + 1);
        await refreshMusicLibrary();
        if (state.detail?.id !== playlist.id) return;
        const row = detailRoot.querySelector(
          `#playlist-tracks-box [data-track-id="${CSS.escape(trackId)}"]`,
        );
        if (keyboard) row?.querySelector('[data-play-track]')?.focus({ preventScroll: true });
        row?.scrollIntoView({ block: 'nearest' });
      } catch (error) {
        if (mode === state.mode) {
          onToast?.(error.message);
          await refreshMusicLibrary();
        }
      } finally {
        busy = false;
        container.removeAttribute('aria-busy');
      }
    }

    container.addEventListener('click', (event) => {
      const button = event.target.closest('[data-pl-move-up], [data-pl-move-down]');
      if (!button) return;
      const from = indexOfRow(button.closest('.music-track-row'));
      void move(from, from + (button.hasAttribute('data-pl-move-up') ? -1 : 1), event.detail === 0);
    });
    container.addEventListener('keydown', (event) => {
      if (!event.altKey || !['ArrowUp', 'ArrowDown'].includes(event.key)) return;
      const from = indexOfRow(event.target.closest('.music-track-row'));
      if (from < 0) return;
      event.preventDefault();
      void move(from, from + (event.key === 'ArrowUp' ? -1 : 1), true);
    });

    // Queue-identical smooth pointer-events drag & drop (works reliably in Tauri v2 WebView2)
    let dragState = null;
    let suppressClickUntil = 0;
    const scroller =
      container.closest('#workspace') ||
      container.closest('.workspace') ||
      document.scrollingElement;

    container.addEventListener(
      'click',
      (event) => {
        if (performance.now() < suppressClickUntil) {
          event.preventDefault();
          event.stopPropagation();
        }
      },
      true,
    );

    const cleanupDrag = (resetTransforms = true) => {
      if (!dragState) return;
      const drag = dragState;
      dragState = null;
      if (drag.rafId) cancelAnimationFrame(drag.rafId);
      if (drag.captured && container.hasPointerCapture?.(drag.pointerId)) {
        try {
          container.releasePointerCapture(drag.pointerId);
        } catch {}
      }
      container.classList.remove('is-reordering');
      document.body.classList.remove('is-reordering-playlist');
      if (resetTransforms) {
        for (const r of drag.rows) {
          r.classList.remove('is-dragging', 'is-shifting', 'is-settling');
          r.style.transform = '';
          r.style.zIndex = '';
        }
      }
    };

    const updateDragPositions = () => {
      const drag = dragState;
      if (!drag || !drag.active) return;
      const scrollDelta = (scroller ? scroller.scrollTop : 0) - drag.startScrollTop;
      const rawDy = drag.clientY - drag.startY + scrollDelta;
      const minDy = -drag.origPos * drag.stepHeight - 6;
      const maxDy = (drag.rows.length - 1 - drag.origPos) * drag.stepHeight + 6;
      const dy = Math.max(minDy, Math.min(maxDy, rawDy));
      drag.row.style.transform = `translate3d(0, ${dy}px, 0) scale(1.015)`;

      const offsetSlots = Math.round(dy / drag.stepHeight);
      const targetPos = Math.max(0, Math.min(drag.rows.length - 1, drag.origPos + offsetSlots));
      if (targetPos !== drag.targetPos) {
        drag.targetPos = targetPos;
        drag.rows.forEach((r, idx) => {
          if (idx === drag.origPos) return;
          let shift = 0;
          if (targetPos > drag.origPos && idx > drag.origPos && idx <= targetPos) {
            shift = -drag.stepHeight;
          } else if (targetPos < drag.origPos && idx >= targetPos && idx < drag.origPos) {
            shift = drag.stepHeight;
          }
          r.style.transform = shift ? `translate3d(0, ${shift}px, 0)` : '';
        });
      }
    };

    const autoScrollStep = () => {
      const drag = dragState;
      if (!drag || !drag.active || !scroller) return;
      const rect = scroller.getBoundingClientRect?.() || { top: 0, bottom: window.innerHeight };
      const edge = 52;
      let delta = 0;
      if (drag.clientY < rect.top + edge) {
        delta = -Math.ceil(((rect.top + edge - drag.clientY) / edge) * 11);
      } else if (drag.clientY > rect.bottom - edge) {
        delta = Math.ceil(((drag.clientY - (rect.bottom - edge)) / edge) * 11);
      }
      if (delta !== 0) {
        const before = scroller.scrollTop;
        scroller.scrollTop += delta;
        if (scroller.scrollTop !== before) {
          updateDragPositions();
        }
        drag.rafId = requestAnimationFrame(autoScrollStep);
      } else {
        drag.rafId = 0;
      }
    };

    const activateDrag = (drag) => {
      drag.active = true;
      suppressClickUntil = performance.now() + 420;
      try {
        container.setPointerCapture(drag.pointerId);
        drag.captured = true;
      } catch {}
      container.classList.add('is-reordering');
      document.body.classList.add('is-reordering-playlist');
      drag.row.classList.add('is-dragging');
      for (const r of drag.rows) {
        if (r !== drag.row) r.classList.add('is-shifting');
      }
    };

    container.addEventListener('pointerdown', (event) => {
      if (busy || event.button !== 0 || !event.isPrimary) return;
      const row = event.target.closest('.music-track-row[data-playlist-index]');
      if (!row || !container.contains(row)) return;
      const isHandle = Boolean(event.target.closest('.pl-drag-handle'));
      if (
        !isHandle &&
        event.target.closest(
          'button, a, input, select, textarea, [data-play-track], [data-like-track], [data-track-more], [data-pl-move-up], [data-pl-move-down]',
        )
      ) {
        return;
      }
      const rows = [...container.querySelectorAll('.music-track-row[data-playlist-index]')];
      const origPos = rows.indexOf(row);
      if (origPos < 0 || rows.length < 2) return;
      const firstRect = rows[0].getBoundingClientRect();
      const secondRect = rows[1].getBoundingClientRect();
      const stepHeight = Math.max(
        48,
        Math.round(secondRect.top - firstRect.top) || Math.round(row.offsetHeight),
      );
      dragState = {
        pointerId: event.pointerId,
        row,
        rows,
        origPos,
        targetPos: origPos,
        from: indexOfRow(row),
        startY: event.clientY,
        clientY: event.clientY,
        startScrollTop: scroller ? scroller.scrollTop : 0,
        stepHeight,
        active: false,
        captured: false,
        rafId: 0,
      };
      if (isHandle) {
        event.preventDefault();
        activateDrag(dragState);
      }
    });

    container.addEventListener('pointermove', (event) => {
      const drag = dragState;
      if (!drag || event.pointerId !== drag.pointerId) return;
      drag.clientY = event.clientY;
      if (!drag.active) {
        if (Math.abs(event.clientY - drag.startY) < 6) return;
        activateDrag(drag);
      }
      event.preventDefault();
      updateDragPositions();
      if (!drag.rafId && scroller) {
        const rect = scroller.getBoundingClientRect?.() || { top: 0, bottom: window.innerHeight };
        if (drag.clientY < rect.top + 52 || drag.clientY > rect.bottom - 52) {
          drag.rafId = requestAnimationFrame(autoScrollStep);
        }
      }
    });

    const finishDrag = (event, cancelled = false) => {
      const drag = dragState;
      if (!drag || event.pointerId !== drag.pointerId) return;
      if (!drag.active) {
        cleanupDrag(true);
        return;
      }
      suppressClickUntil = performance.now() + 380;
      const { from, origPos, targetPos, row, stepHeight, rows } = drag;
      const to =
        !cancelled && targetPos !== origPos ? indexOfRow(rows[targetPos]) : from;
      if (drag.rafId) {
        cancelAnimationFrame(drag.rafId);
        drag.rafId = 0;
      }
      if (drag.captured && container.hasPointerCapture?.(drag.pointerId)) {
        try {
          container.releasePointerCapture(drag.pointerId);
        } catch {}
        drag.captured = false;
      }
      const snapY = cancelled ? 0 : (targetPos - origPos) * stepHeight;
      row.classList.add('is-settling');
      row.style.transform = `translate3d(0, ${snapY}px, 0) scale(1)`;
      const snapshot = drag;
      window.setTimeout(() => {
        if (dragState === snapshot) cleanupDrag(true);
        else {
          for (const r of rows) {
            r.classList.remove('is-dragging', 'is-shifting', 'is-settling');
            r.style.transform = '';
            r.style.zIndex = '';
          }
        }
        if (!cancelled && to !== from && to >= 0 && from >= 0) {
          // Immediately re-number visible rows before server sync for zero flicker
          const allRows = [...container.querySelectorAll('.music-track-row[data-playlist-index]')];
          const fromEl = allRows[origPos];
          const toEl = allRows[targetPos];
          if (fromEl && toEl && fromEl !== toEl) {
            if (targetPos > origPos) toEl.after(fromEl);
            else toEl.before(fromEl);
          }
          const updated = [...container.querySelectorAll('.music-track-row[data-playlist-index]')];
          updated.forEach((el, idx) => {
            el.dataset.playlistIndex = String(idx);
            const num = el.querySelector('.pl-num-text');
            if (num) num.textContent = String(idx + 1);
          });
          void move(from, to);
        }
      }, 150);
    };

    container.addEventListener('pointerup', (event) => finishDrag(event, false));
    container.addEventListener('pointercancel', (event) => finishDrag(event, true));
    container.addEventListener('lostpointercapture', (event) => finishDrag(event, false));
  }

  const albumBatches = new Map();
  function updateAlbumProgress(batch) {
    if (
      state.mode !== batch.mode ||
      state.detail?.kind !== 'album' ||
      state.detail.data?.id !== batch.id
    )
      return;
    const button = detailRoot.querySelector('#detail-download-album');
    const status = detailRoot.querySelector('#album-download-status');
    if (!button || !status) return;
    const { running, stop, added, duplicates, failed, processed, total } = batch;
    button.disabled = running && stop;
    button.textContent = running
      ? stop
        ? 'Останавливаем…'
        : 'Остановить добавление'
      : failed.length
        ? 'Повторить ошибки'
        : 'Скачать альбом';
    status.hidden = false;
    const summary = [];
    if (running) summary.push(`Обработано ${processed} из ${total}`);
    else if (stop && processed < total) summary.push(`Остановлено на ${processed} из ${total}`);
    summary.push(`В очередь добавлено ${added}`);
    if (duplicates) summary.push(`уже есть ${duplicates}`);
    if (failed.length) summary.push(`ошибок ${failed.length}`);
    status.textContent =
      summary.join(' · ') + (failed.length && !running ? ' — ' + failed[0].reason : '');
  }

  async function queueAlbum(album) {
    const previous = albumBatches.get(album.id);
    if (previous?.running) {
      previous.stop = true;
      updateAlbumProgress(previous);
      return;
    }
    const tracks = previous?.failed.length
      ? previous.failed.map((entry) => entry.track)
      : album.tracks;
    if (!tracks?.length) return;
    const batch = {
      id: album.id,
      mode: state.mode,
      running: true,
      stop: false,
      added: 0,
      duplicates: 0,
      processed: 0,
      total: tracks.length,
      failed: [],
    };
    const options = getDownloadOptions();
    albumBatches.set(album.id, batch);
    updateAlbumProgress(batch);
    for (const track of tracks) {
      if (batch.stop || batch.mode !== state.mode) break;
      try {
        const result = await onDownloadTrack(track, { silent: true, options });
        if (result.error) batch.failed.push({ track, reason: result.error });
        else if (result.duplicate) batch.duplicates++;
        else batch.added++;
      } catch (error) {
        batch.failed.push({ track, reason: error.message });
      }
      batch.processed++;
      if (albumBatches.get(album.id) !== batch) return;
      updateAlbumProgress(batch);
    }
    batch.running = false;
    if (batch.mode !== state.mode || albumBatches.get(album.id) !== batch) return;
    updateAlbumProgress(batch);
    if (!batch.failed.length) albumBatches.delete(album.id);
    if (state.detail?.data?.id !== album.id || detailRoot.hidden)
      onToast?.(
        `«${album.title}» · в очередь добавлено ${batch.added}, уже есть ${batch.duplicates}, ошибок ${batch.failed.length}`,
      );
    await onRefreshLocal?.();
  }

  function renderDetail() {
    const previousPlaylist = stopBatch(detailRoot?.querySelector('#playlist-tracks-box'));
    if (!detailRoot || !state.detail?.data) return;
    const { kind, data } = state.detail;

    if (kind === 'artist') {
      const matchIds = new Set(
        [
          Number(data.id),
          Number(data.requestedArtistId || 0),
          ...(data.linkedArtistIds || []).map(Number),
        ].filter((n) => n > 0),
      );
      const matchedFollowed = state.library.followedArtists.filter((a) =>
        matchIds.has(Number(a.artist_id)),
      );
      const following = matchedFollowed.length > 0;
      const popularTracks = data.popularTracks?.length
        ? data.popularTracks
        : data.topTracks || [];
      const allTracksCount = Number(data.tracksMeta?.total || data.allTracks?.length || 0);
      const primarySource = data.source || '';
      const subtitle = formatArtistStatsSubtitle(data);
      const canOpenAll =
        allTracksCount > popularTracks.length ||
        Boolean(data.tracksMeta?.hasMore) ||
        (data.albums?.length || 0) > 0 ||
        popularTracks.length > 0;
      const allTracksBtnLabel =
        allTracksCount > popularTracks.length ? `Все треки · ${allTracksCount}` : 'Все треки';
      detailRoot.innerHTML = `<div class="detail-back-bar"><button type="button" class="detail-back-btn" id="detail-back">${iconMarkup('chevron-left')}Назад</button></div>
        <div class="detail-hero is-artist">
          <div class="detail-cover">${data.picture_url ? `<img src="${esc(artworkSize(data.picture_url, 250))}" alt="" decoding="async" fetchpriority="high" referrerpolicy="no-referrer" />` : iconMarkup('circle-user-round')}</div>
          <div class="detail-meta">
            <span class="kind-badge" style="width:fit-content">Исполнитель</span>
            <h1>${esc(data.name)}</h1>
            ${subtitle ? '<div class="detail-sub">' + esc(subtitle) + '</div>' : ''}
            <div class="detail-actions">
              <button type="button" class="music-btn-primary" id="detail-play-all">${iconMarkup('play')}Слушать</button>
              <button type="button" class="music-btn-secondary" id="detail-artist-wave">${iconMarkup('sparkles')}Волна по артисту</button>
              <button type="button" class="music-btn-secondary${following ? ' is-saved' : ''}" id="detail-follow">${iconMarkup(following ? 'check' : 'plus')}${following ? 'В медиатеке' : 'Подписаться'}</button>
            </div>
          </div>
        </div>
        ${popularTracks.length ? `<div class="music-section-head"><h2>Популярные треки <span class="track-total">${popularTracks.length}</span></h2>${canOpenAll ? `<button type="button" class="pill-chip" id="artist-more">${esc(allTracksBtnLabel)}</button>` : ''}</div><div class="music-track-list" id="detail-tracks">${popularTracks.map((t, i) => renderTrackRow(t, i, { primarySource })).join('')}</div>` : '<p class="hint">Треки не найдены. Проверьте релизы ниже.</p>'}
        <div id="artist-supplements-slot"></div>
        ${data.albums?.length ? `<div style="margin-top:24px"><div class="music-section-head"><h2>Дискография</h2></div><div class="music-rail">${data.albums.map((al) => renderAlbumCard(al, { primarySource })).join('')}</div></div>` : ''}
        ${data.related?.length ? `<div style="margin-top:24px"><div class="music-section-head"><h2>Похожие исполнители</h2></div><div class="music-rail">${data.related.map((ar) => renderArtistCard(ar, { primarySource })).join('')}</div></div>` : ''}`;

      if (data.picture_url) {
        bindDetailCoverTrigger(detailRoot.querySelector('.detail-cover'), {
          src: data.picture_url,
          previewSrc: artworkSize(data.picture_url, 250),
          title: data.name,
          subtitle: subtitle || 'Исполнитель',
        });
      }
      const playAll = detailRoot.querySelector('#detail-play-all');
      playAll.disabled = !popularTracks.length;
      detailRoot.querySelector('#artist-more')?.addEventListener('click', () => {
        openArtistAllTracks(data);
      });
      detailRoot.querySelector('#detail-back')?.addEventListener('click', backFromDetail);
      detailRoot.querySelector('#detail-play-all')?.addEventListener('click', () => {
        if (isCollectionLoaded(popularTracks)) {
          engine.toggle();
          syncDetailPlayButton();
        } else if (popularTracks[0]) {
          onPlayTrack?.(popularTracks[0], popularTracks);
        }
      });
      detailRoot.querySelector('#detail-artist-wave')?.addEventListener('click', () => {
        void startPersonalWave({ seedArtistId: Number(data.id || 0) });
      });
      detailRoot.querySelector('#detail-follow')?.addEventListener('click', async (ev) => {
        const btn = ev.currentTarget;
        btn.disabled = true;
        try {
          if (following) {
            for (const entry of matchedFollowed) {
              await api(`/api/music/artists/${entry.artist_id}`, { method: 'DELETE' });
            }
            onToast?.('Исполнитель убран из медиатеки');
          } else {
            await api(`/api/music/artists/${data.id}`, {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({
                artist: { id: data.id, name: data.name, picture_url: data.picture_url },
              }),
            });
            onToast?.('Исполнитель добавлен в медиатеку');
          }
          await refreshMusicLibrary();
          renderDetail();
        } catch (err) {
          btn.disabled = false;
          onToast?.(err?.message || 'Не удалось обновить подписку');
        }
      });
      wireTrackContainer(detailRoot, popularTracks);
      renderArtistSupplementsSlot(data);
      return;
    }

    if (kind === 'artist-tracks') {
      const tracks = data.allTracks?.length ? data.allTracks : data.topTracks || [];
      const primarySource = data.source || '';
      const query = String(state.detail.query || '').trim();
      const matcher = libraryMatcher(query);
      const filtered = query
        ? tracks.filter((t) =>
            matcher(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name)),
          )
        : tracks;
      artistTracksLiveQueue = [...filtered];
      const prevInput = detailRoot.querySelector('#artist-tracks-filter');
      const keepFocus = prevInput && document.activeElement === prevInput;
      const selStart = keepFocus ? prevInput.selectionStart : null;
      const selEnd = keepFocus ? prevInput.selectionEnd : null;

      detailRoot.innerHTML = `<div class="detail-back-bar"><button type="button" class="detail-back-btn" id="detail-back">${iconMarkup('chevron-left')}Назад к исполнителю</button></div>
        <div class="detail-hero is-artist artist-tracks-hero">
          <div class="detail-cover">${data.picture_url ? `<img src="${esc(artworkSize(data.picture_url, 250))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('circle-user-round')}</div>
          <div class="detail-meta">
            <span class="kind-badge" style="width:fit-content">Все треки</span>
            <h1>${esc(data.name)}</h1>
            <div class="detail-sub" id="artist-tracks-sub">${pluralTracks(tracks.length)}${collectionDuration(tracks)}</div>
            <div class="detail-actions">
              <button type="button" class="music-btn-primary" id="detail-play-all"${filtered.length ? '' : ' disabled'}>${iconMarkup('play')}Слушать</button>
              <button type="button" class="music-btn-secondary" id="detail-shuffle-all"${filtered.length > 1 ? '' : ' disabled'}>${iconMarkup('shuffle')}Перемешать</button>
            </div>
          </div>
        </div>
        <div class="favorites-toolbar" style="margin-bottom:14px">
          <div class="music-inline-search">
            ${iconMarkup('search')}
            <input id="artist-tracks-filter" spellcheck="false" type="search" placeholder="Найти трек у ${esc(data.name)}…" aria-label="Фильтр треков исполнителя" value="${esc(state.detail.query || '')}" />
          </div>
        </div>
        <div class="music-track-list" id="detail-tracks">
          ${filtered.length ? filtered.map((t, i) => renderTrackRow(t, i, { primarySource })).join('') : `<div class="music-empty-box">${iconMarkup('music-2')}<h3>Совпадений нет</h3><p>Попробуйте изменить запрос.</p></div>`}
        </div>
        <div class="artist-tracks-loader" id="artist-tracks-loader" role="status" hidden></div>`;

      detailRoot.querySelector('#detail-back')?.addEventListener('click', backFromDetail);
      if (data.picture_url) {
        bindDetailCoverTrigger(detailRoot.querySelector('.detail-cover'), {
          src: data.picture_url,
          previewSrc: artworkSize(data.picture_url, 250),
          title: data.name,
          subtitle: 'Исполнитель',
        });
      }
      detailRoot.querySelector('#detail-play-all')?.addEventListener('click', () => {
        const list = artistTracksLiveQueue;
        if (isCollectionLoaded(list)) {
          engine.toggle();
          syncDetailPlayButton();
        } else if (list[0]) {
          onPlayTrack?.(list[0], [...list]);
        }
      });
      detailRoot.querySelector('#detail-shuffle-all')?.addEventListener('click', () => {
        const copy = [...artistTracksLiveQueue];
        for (let i = copy.length - 1; i > 0; i--) {
          const j = Math.floor(Math.random() * (i + 1));
          [copy[i], copy[j]] = [copy[j], copy[i]];
        }
        if (copy[0]) onPlayTrack?.(copy[0], copy);
      });
      const filterEl = detailRoot.querySelector('#artist-tracks-filter');
      filterEl?.addEventListener('input', () => {
        state.detail.query = filterEl.value;
        const tracksEl = detailRoot.querySelector('#detail-tracks');
        if (!tracksEl) return;
        const all = data.allTracks?.length ? data.allTracks : data.topTracks || [];
        const q = String(state.detail.query || '').trim();
        const m = q ? libraryMatcher(q) : null;
        const nextFiltered = m
          ? all.filter((t) => m(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name)))
          : all;
        artistTracksLiveQueue.length = 0;
        artistTracksLiveQueue.push(...nextFiltered);
        tracksEl.innerHTML = nextFiltered.length
          ? nextFiltered.map((t, i) => renderTrackRow(t, i, { primarySource })).join('')
          : `<div class="music-empty-box">${iconMarkup('music-2')}<h3>Совпадений нет</h3><p>Попробуйте изменить запрос.</p></div>`;
        observeCredits(tracksEl);
        syncPlayingRows();
        const playAllBtn = detailRoot.querySelector('#detail-play-all');
        if (playAllBtn) playAllBtn.disabled = !nextFiltered.length;
        const shuffleBtn = detailRoot.querySelector('#detail-shuffle-all');
        if (shuffleBtn) shuffleBtn.disabled = nextFiltered.length < 2;
      });
      if (keepFocus && filterEl) {
        filterEl.focus({ preventScroll: true });
        if (selStart !== null && selEnd !== null) filterEl.setSelectionRange(selStart, selEnd);
      }
      wireTrackContainer(detailRoot, artistTracksLiveQueue);
      updateArtistTracksLoader(data);
      return;
    }

    if (kind === 'album') {
      const saved = state.library.savedAlbums.some((a) => Number(a.album_id) === Number(data.id));
      const tracks = data.tracks || [];
      const primarySource = data.source || '';
      detailRoot.innerHTML = `<div class="detail-back-bar"><button type="button" class="detail-back-btn" id="detail-back">${iconMarkup('chevron-left')}Назад</button></div>
        <div class="detail-hero">
          <div class="detail-cover">${data.cover_url ? `<img src="${esc(artworkSize(data.cover_url, 250))}" alt="" decoding="async" fetchpriority="high" referrerpolicy="no-referrer" />` : iconMarkup('disc-3')}</div>
          <div class="detail-meta">
            <span class="kind-badge" style="width:fit-content">Альбом</span>
            <h1>${esc(data.title)}</h1>
            <div class="detail-sub">${data.artist_id ? `<button type="button" class="music-track-album" data-open-artist="${data.artist_id}">${esc(data.artist)}</button>` : esc(data.artist)}${data.release_date ? ' · ' + esc(data.release_date.slice(0, 4)) : ''} · ${pluralTracks(tracks.length)}${collectionDuration(tracks)}</div>
            <div class="detail-actions">
              <button type="button" class="music-btn-primary" id="detail-play-all"${tracks.length ? '' : ' disabled'}>${iconMarkup('play')}Слушать</button>
              <button type="button" class="music-btn-secondary${saved ? ' is-saved' : ''}" id="detail-save-album" aria-pressed="${saved}">${iconMarkup(saved ? 'check' : 'plus')}${saved ? 'В библиотеке' : 'Сохранить альбом'}</button>
              <button type="button" class="music-btn-secondary" id="detail-download-album"${tracks.length ? '' : ' disabled'}>${iconMarkup('download')}Скачать альбом</button>
            </div>
            <div class="detail-sub" id="album-download-status" role="status" hidden></div>
          </div>
        </div>
        <div class="music-track-list">${tracks.map((t, i) => renderTrackRow(t, i, { primarySource })).join('')}</div>`;

      detailRoot.querySelector('#detail-back')?.addEventListener('click', backFromDetail);
      if (data.cover_url) {
        bindDetailCoverTrigger(detailRoot.querySelector('.detail-cover'), {
          src: data.cover_url,
          previewSrc: artworkSize(data.cover_url, 250),
          title: data.title,
          subtitle: [data.artist, data.release_date ? data.release_date.slice(0, 4) : '']
            .filter(Boolean)
            .join(' · '),
        });
      }
      detailRoot.querySelector('#detail-play-all')?.addEventListener('click', () => {
        if (isCollectionLoaded(tracks)) {
          engine.toggle();
          syncDetailPlayButton();
        } else if (tracks[0]) {
          onPlayTrack?.(tracks[0], tracks);
        }
      });
      detailRoot.querySelector('#detail-save-album')?.addEventListener('click', async (ev) => {
        const btn = ev.currentTarget;
        btn.disabled = true;
        const currentlySaved = state.library.savedAlbums.some(
          (a) => Number(a.album_id) === Number(data.id),
        );
        try {
          if (currentlySaved) {
            await api(`/api/music/albums/${data.id}`, { method: 'DELETE' });
            state.library.savedAlbums = state.library.savedAlbums.filter(
              (a) => Number(a.album_id) !== Number(data.id),
            );
            onToast?.('Альбом убран из библиотеки');
          } else {
            const savedRecord = await api(`/api/music/albums/${data.id}`, {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({
                album: {
                  id: data.id,
                  title: data.title,
                  artist: data.artist,
                  artist_id: data.artist_id,
                  cover_url: data.cover_url,
                  release_date: data.release_date,
                },
                tracks,
              }),
            });
            state.library.savedAlbums = [
              savedRecord,
              ...state.library.savedAlbums.filter((a) => Number(a.album_id) !== Number(data.id)),
            ];
            onToast?.('Альбом сохранён в библиотеке → Альбомы');
          }
          await refreshMusicLibrary();
          if (state.detail?.kind === 'album' && Number(state.detail.id) === Number(data.id)) {
            renderDetail();
          }
        } catch (err) {
          btn.disabled = false;
          onToast?.(err?.message || 'Не удалось сохранить альбом');
        }
      });
      const batch = albumBatches.get(data.id);
      if (batch) updateAlbumProgress(batch);
      detailRoot
        .querySelector('#detail-download-album')
        ?.addEventListener('click', () => void queueAlbum(data));
      wireTrackContainer(detailRoot, tracks);
      return;
    }

    if (kind === 'catalog-playlist') {
      const tracks = data.tracks || [];
      const cover = data.cover_url || tracks[0]?.cover_url || '';
      detailRoot.innerHTML = `<div class="detail-back-bar"><button type="button" class="detail-back-btn" id="detail-back">${iconMarkup('chevron-left')}Назад</button></div>
        <div class="detail-hero">
          <div class="detail-cover">${cover ? `<img src="${esc(artworkSize(cover, 250))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('list-music')}</div>
          <div class="detail-meta">
            <span class="kind-badge" style="width:fit-content">Подборка</span>
            <h1>${esc(data.title)}</h1>
            <div class="detail-sub">${esc(data.creator || 'Подборка')} · ${pluralTracks(tracks.length)}${collectionDuration(tracks)}${data.description ? ' · ' + esc(data.description) : ''}</div>
            <div class="detail-actions">
              <button type="button" class="music-btn-primary" id="detail-play-all"${tracks.length ? '' : ' disabled'}>${iconMarkup('play')}Слушать</button>
              <button type="button" class="music-btn-secondary" id="detail-shuffle-pl"${tracks.length > 1 ? '' : ' disabled'}>${iconMarkup('shuffle')}Перемешать</button>
              <button type="button" class="music-btn-secondary" id="detail-clone-pl"${tracks.length ? '' : ' disabled'}>${iconMarkup('plus')}Сохранить в плейлисты</button>
            </div>
          </div>
        </div>
        <div class="music-track-list">${tracks.length ? tracks.map((t, i) => renderTrackRow(t, i)).join('') : `<div class="music-empty-box">${iconMarkup('music-2')}<h3>В подборке пока нет треков</h3></div>`}</div>`;

      detailRoot.querySelector('#detail-back')?.addEventListener('click', backFromDetail);
      if (cover) {
        bindDetailCoverTrigger(detailRoot.querySelector('.detail-cover'), {
          src: cover,
          previewSrc: artworkSize(cover, 250),
          title: data.title,
          subtitle: data.creator || 'Подборка',
        });
      }
      detailRoot.querySelector('#detail-play-all')?.addEventListener('click', () => {
        if (isCollectionLoaded(tracks)) {
          engine.toggle();
          syncDetailPlayButton();
        } else if (tracks[0]) {
          onPlayTrack?.(tracks[0], tracks);
        }
      });
      detailRoot.querySelector('#detail-shuffle-pl')?.addEventListener('click', () => {
        const copy = [...tracks];
        for (let i = copy.length - 1; i > 0; i--) {
          const j = Math.floor(Math.random() * (i + 1));
          [copy[i], copy[j]] = [copy[j], copy[i]];
        }
        if (copy[0]) onPlayTrack?.(copy[0], copy);
      });
      detailRoot.querySelector('#detail-clone-pl')?.addEventListener('click', async (ev) => {
        const btn = ev.currentTarget;
        btn.disabled = true;
        try {
          const created = await api('/api/music/playlists', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
              title: data.title,
              description: data.description || `Подборка · ${data.creator || ''}`.trim(),
              cover_url: cover,
              tracks: tracks.slice(0, 100),
            }),
          });
          await refreshMusicLibrary();
          onToast?.(`Плейлист «${data.title}» сохранён в вашу коллекцию`);
          if (created?.id) openPlaylist(created.id);
        } catch (err) {
          btn.disabled = false;
          onToast?.(err.message || 'Не удалось сохранить плейлист');
        }
      });
      wireTrackContainer(detailRoot, tracks);
      return;
    }

    if (kind === 'playlist') {
      if (state.selectionPlaylist !== data.id || state.selectionMode !== state.mode) {
        state.selectionPlaylist = data.id;
        state.selectionMode = state.mode;
        state.playlistSelectMode = false;
        state.playlistSelectedIds = new Set();
        state.playlistFilter = '';
        state.playlistSort = 'custom';
      }
      const allTracks = data.tracks || [];
      if (state.playlistSelectedIds.size) {
        const ids = new Set(allTracks.map((t) => t.id));
        for (const id of state.playlistSelectedIds)
          if (!ids.has(id)) state.playlistSelectedIds.delete(id);
      }
      const pf = state.playlistFilter.trim().toLowerCase();
      const pMatch = libraryMatcher(pf);
      const filteredTracks = pf
        ? allTracks.filter((t) =>
            pMatch(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name)),
          )
        : allTracks;
      const tracks =
        state.playlistSort === 'custom'
          ? filteredTracks
          : sortPlaylistTracks(filteredTracks, state.playlistSort);
      const canReorder = state.playlistSort === 'custom' && !pf && !state.playlistSelectMode;
      const isSorted = !pf && state.playlistSort !== 'custom' && tracks.length > 1;
      const selectedIds = state.playlistSelectedIds;

      const isPlayingNow = isCollectionPlaying(tracks);
      detailRoot.innerHTML = `<div class="detail-back-bar"><button type="button" class="detail-back-btn" id="detail-back">${iconMarkup('chevron-left')}К библиотеке</button></div>
        <div class="detail-hero">
          <div class="detail-cover">${renderPlaylistCoverArt(data, 250)}</div>
          <div class="detail-meta">
            <span class="kind-badge" style="width:fit-content">Плейлист</span>
            <h1>${esc(data.title)}</h1>
            <div class="detail-sub">${pf ? `${pluralTracks(tracks.length)} из ${allTracks.length}` : pluralTracks(allTracks.length)}${collectionDuration(tracks)}${data.description ? ' · ' + esc(data.description) : ''}</div>
            <div class="detail-actions">
              <button type="button" class="music-btn-primary${isPlayingNow ? ' is-playing-active' : ''}" id="detail-play-all" data-play-glyph="${isPlayingNow ? 'pause' : 'play'}" aria-pressed="${isPlayingNow}"${tracks.length ? '' : ' disabled'}>${iconMarkup(isPlayingNow ? 'pause' : 'play')}${isPlayingNow ? 'Пауза' : 'Слушать'}</button>
              <button type="button" class="music-btn-secondary" id="detail-playlist-wave"${allTracks.length ? '' : ' disabled'} title="Моя волна по плейлисту">${iconMarkup('sparkles')}<span>Волна</span></button>
              <button type="button" class="music-btn-secondary" id="detail-add-pl" aria-controls="playlist-finder" aria-expanded="${!allTracks.length}">${iconMarkup('plus')}Добавить треки</button>
              <button type="button" class="music-btn-secondary" id="detail-edit-pl" aria-label="Редактировать плейлист" title="Редактировать название, описание и обложку">${iconMarkup('edit')}<span>Изменить</span></button>
              <button type="button" class="music-btn-secondary" id="detail-more-pl" aria-label="Ещё действия с плейлистом" title="Ещё действия">${iconMarkup('more')}</button>
            </div>
          </div>
        </div>
        <section class="playlist-finder" id="playlist-finder"${allTracks.length ? ' hidden' : ''}>
          <div class="finder-head"><h3>Добавить в плейлист</h3><button type="button" class="music-row-btn" data-close-finder aria-label="Свернуть поиск">${iconMarkup('close')}</button></div>
          <div class="catalog-input-wrap playlist-finder-input">
            ${iconMarkup('search')}
            <input type="search" id="playlist-quick-find" placeholder="На устройстве и в каталоге…" aria-label="Найти трек для плейлиста" />
          </div>
          <div id="playlist-quick-results" class="music-track-list"></div>
        </section>
        ${
          allTracks.length
            ? `<div class="playlist-manage-bar">
                <div class="music-inline-search">
                  ${iconMarkup('search')}
                  <input type="search" id="playlist-filter-input" spellcheck="false" value="${esc(state.playlistFilter)}" placeholder="Найти в плейлисте…" aria-label="Поиск в плейлисте" />
                </div>
                <select id="playlist-sort-select" class="music-sort-select" aria-label="Сортировка плейлиста">
                  <option value="custom"${state.playlistSort === 'custom' ? ' selected' : ''}>Мой порядок</option>
                  <option value="added_desc"${state.playlistSort === 'added_desc' ? ' selected' : ''}>Сначала новые</option>
                  <option value="added_asc"${state.playlistSort === 'added_asc' ? ' selected' : ''}>Сначала старые</option>
                  <option value="title"${state.playlistSort === 'title' ? ' selected' : ''}>По названию (А–Я)</option>
                  <option value="artist"${state.playlistSort === 'artist' ? ' selected' : ''}>По исполнителю</option>
                  <option value="duration"${state.playlistSort === 'duration' ? ' selected' : ''}>По длительности</option>
                </select>
                ${isSorted ? `<button type="button" class="pill-chip active" id="playlist-save-order">${iconMarkup('check')}Закрепить порядок</button>` : ''}
                ${allTracks.length > 1 ? `<button type="button" class="pill-chip${state.playlistSelectMode ? ' active' : ''}" id="playlist-select-toggle">${state.playlistSelectMode ? 'Готово' : 'Выбрать'}</button>` : ''}
              </div>`
            : ''
        }
        ${
          state.playlistSelectMode
            ? `<div class="playlist-batch-bar" ${selectedIds.size ? '' : 'hidden'}>
                <span>Выбрано: <strong>${selectedIds.size}</strong></span>
                <button type="button" class="pill-chip" id="pl-batch-like">${iconMarkup('heart')}В «Любимое»</button>
                <button type="button" class="pill-chip" id="pl-batch-copy">${iconMarkup('list-plus')}В плейлист…</button>
                <button type="button" class="pill-chip" id="pl-batch-remove">${iconMarkup('trash')}Убрать</button>
                <button type="button" class="pill-chip" id="pl-batch-clear">Снять выбор</button>
              </div>`
            : ''
        }
        ${canReorder && tracks.length > 1 ? '<p class="order-hint">Перетащите трек за ⋮⋮ на новое место, используйте стрелки или Alt + ↑ / ↓</p>' : ''}
        <div class="music-track-list${state.playlistSelectMode ? ' is-select-mode' : ''}" id="playlist-tracks-box">
          ${
            tracks.length
              ? ''
              : pf
                ? `<div class="music-empty-box">${iconMarkup('search')}<h3>Совпадений нет</h3><p>Попробуйте изменить фильтр.</p></div>`
                : `<div class="music-empty-box">${iconMarkup('music-2')}<h3>Плейлист пока пуст</h3><p>Нажмите «Добавить треки» или перетащите песню на плейлист в боковом меню.</p></div>`
          }
        </div>`;

      const playlistCoverSpec = getPlaylistCoverViewerSpec(data);
      if (playlistCoverSpec) {
        bindDetailCoverTrigger(detailRoot.querySelector('.detail-cover'), {
          ...playlistCoverSpec,
          title: data.title,
          subtitle: `Плейлист · ${pluralTracks(allTracks.length)}`,
        });
      }
      detailRoot.querySelector('#detail-back')?.addEventListener('click', () => {
        state.activePlaylistId = '';
        state.playlistSelectMode = false;
        state.playlistSelectedIds.clear();
        state.playlistFilter = '';
        state.playlistSort = 'custom';
        onSidebarPlaylistsChanged?.(state.library.playlists, '');
        onShowPage?.('library');
      });
      detailRoot.querySelector('#detail-play-all')?.addEventListener('click', () => {
        if (isCollectionLoaded(tracks)) {
          engine.toggle();
          syncDetailPlayButton();
        } else if (tracks[0]) {
          onPlayTrack?.(tracks[0], tracks);
        }
      });
      detailRoot.querySelector('#detail-edit-pl')?.addEventListener('click', async () => {
        const edited = await openPlaylistEditorDialog(
          detailRoot.querySelector('#detail-edit-pl'),
          data,
        );
        if (!edited) return;
        await api(`/api/music/playlists/${encodeURIComponent(data.id)}`, {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ title: edited.title, description: edited.description }),
        });
        if (edited.coverDataUrl) {
          await api(`/api/music/playlists/${encodeURIComponent(data.id)}/cover`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ dataUrl: edited.coverDataUrl }),
          }).catch(() => {});
        } else if (edited.clearCover) {
          await api(`/api/music/playlists/${encodeURIComponent(data.id)}/cover`, {
            method: 'DELETE',
          }).catch(() => {});
        }
        await refreshMusicLibrary();
        onToast?.('Плейлист обновлён');
      });
      const confirmDeletePlaylist = async (anchor) => {
        const accepted = await new Promise((resolve) => {
          const panel = showPanel(
            anchor,
            'playlist-name-panel',
            '<header><h2>Удалить плейлист?</h2><button class="music-row-btn" data-dismiss aria-label="Закрыть">' +
              iconMarkup('close') +
              '</button></header>' +
              '<p>Плейлист «' +
              esc(data.title) +
              '» будет удалён. Аудиофайлы останутся на месте.</p><button class="music-btn-primary" data-confirm>Удалить</button>',
            () => resolve(false),
          );
          panel.querySelector('[data-confirm]').onclick = () => {
            resolve(true);
            panel.hidePopover();
          };
        });
        if (!accepted || state.detail?.data !== data) return;
        await api(`/api/music/playlists/${encodeURIComponent(data.id)}`, { method: 'DELETE' });
        state.activePlaylistId = '';
        await refreshMusicLibrary();
        onShowPage?.('library');
        onToast?.('Плейлист удалён');
      };

      const duplicateCurrentPlaylist = async () => {
        try {
          const dup = await api(`/api/music/playlists/${encodeURIComponent(data.id)}/duplicate`, {
            method: 'POST',
          });
          await refreshMusicLibrary();
          onToast?.(`Создана копия «${dup.title}»`);
          if (dup?.id) openPlaylist(dup.id);
        } catch (err) {
          onToast?.(err.message || 'Не удалось дублировать плейлист');
        }
      };

      detailRoot.querySelector('#detail-playlist-wave')?.addEventListener('click', () => {
        void startPersonalWave({ seedPlaylistId: data.id, seedPlaylistTitle: data.title });
      });

      detailRoot.querySelector('#detail-more-pl')?.addEventListener('click', (event) => {
        const anchor = event.currentTarget;
        const hasTracks = tracks.length > 0;
        const panel = showPanel(
          anchor,
          'playlist-more-menu',
          `<div class="action-list">
            ${playlistCoverSpec ? `<button type="button" data-pl-act="open-cover">${iconMarkup('image')}<span>Открыть обложку</span></button>` : ''}
            <button type="button" data-pl-act="wave"${allTracks.length ? '' : ' disabled'}>${iconMarkup('sparkles')}<span>Моя волна по плейлисту</span></button>
            <button type="button" data-pl-act="play-next"${hasTracks ? '' : ' disabled'}>${iconMarkup('next')}<span>Играть следующим</span></button>
            <button type="button" data-pl-act="queue-end"${hasTracks ? '' : ' disabled'}>${iconMarkup('list-plus')}<span>Добавить в конец очереди</span></button>
            <button type="button" data-pl-act="copy-to"${hasTracks ? '' : ' disabled'}>${iconMarkup('folder-plus')}<span>В плейлист или Любимое</span></button>
            <div class="menu-sep"></div>
            <button type="button" data-pl-act="export-txt"${allTracks.length ? '' : ' disabled'}>${iconMarkup('download')}<span>Экспортировать в TXT</span></button>
            <button type="button" data-pl-act="duplicate">${iconMarkup('copy')}<span>Дублировать плейлист</span></button>
            <button type="button" class="danger-text" data-pl-act="delete">${iconMarkup('trash')}<span>Удалить плейлист</span></button>
          </div>`,
        );
        panel.onclick = (e) => {
          const btn = e.target.closest('[data-pl-act]');
          if (!btn || btn.disabled) return;
          const act = btn.dataset.plAct;
          panel.hidePopover();
          if (act === 'open-cover' && playlistCoverSpec) {
            openCoverViewer({
              ...playlistCoverSpec,
              title: data.title,
              subtitle: `Плейлист · ${pluralTracks(allTracks.length)}`,
              triggerEl: anchor,
            });
          } else if (act === 'wave') {
            void startPersonalWave({ seedPlaylistId: data.id, seedPlaylistTitle: data.title });
          } else if (act === 'play-next') {
            const added = engine.enqueueTracks?.(tracks, true) || 0;
            onToast?.(
              added
                ? `Добавлено в очередь далее: ${pluralTracks(added)}`
                : 'Треки уже стоят следующими в очереди',
            );
          } else if (act === 'queue-end') {
            const added = engine.enqueueTracks?.(tracks, false) || 0;
            onToast?.(
              added
                ? `Добавлено в конец очереди: ${pluralTracks(added)}`
                : 'Треки уже находятся в очереди',
            );
          } else if (act === 'copy-to') {
            openCopyTracksToPlaylistPanel(anchor, tracks, data.id);
          } else if (act === 'export-txt') {
            exportTracksToTxt(data.title, allTracks);
          } else if (act === 'duplicate') {
            void duplicateCurrentPlaylist();
          } else if (act === 'delete') {
            void confirmDeletePlaylist(anchor);
          }
        };
      });
      const filterInput = detailRoot.querySelector('#playlist-filter-input');
      filterInput?.addEventListener('input', () => {
        const pos = filterInput.selectionStart;
        state.playlistFilter = filterInput.value;
        renderDetail();
        const nextInput = detailRoot.querySelector('#playlist-filter-input');
        if (nextInput) {
          nextInput.focus({ preventScroll: true });
          if (pos !== null) nextInput.setSelectionRange(pos, pos);
        }
      });
      detailRoot.querySelector('#playlist-sort-select')?.addEventListener('change', (e) => {
        state.playlistSort = e.currentTarget.value;
        renderDetail();
      });
      detailRoot.querySelector('#playlist-save-order')?.addEventListener('click', async () => {
        try {
          await api(`/api/music/playlists/${encodeURIComponent(data.id)}/tracks/order`, {
            method: 'PUT',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ trackIds: tracks.map((t) => t.id) }),
          });
          if (state.mode !== mode || state.detail?.id !== data.id) return;
          state.playlistSort = 'custom';
          renderDetail();
          await refreshMusicLibrary();
          onToast?.('Порядок треков закреплён');
        } catch (err) {
          onToast?.(err.message || 'Не удалось сохранить порядок');
        }
      });
      detailRoot.querySelector('#playlist-select-toggle')?.addEventListener('click', () => {
        state.playlistSelectMode = !state.playlistSelectMode;
        if (!state.playlistSelectMode) state.playlistSelectedIds.clear();
        renderDetail();
      });
      const selectionBar = detailRoot.querySelector('.playlist-batch-bar');
      function syncSelection() {
        if (!selectionBar) return;
        selectionBar.hidden = !selectedIds.size;
        selectionBar.querySelector('strong').textContent = String(selectedIds.size);
      }
      detailRoot.querySelector('#pl-batch-clear')?.addEventListener('click', () => {
        selectedIds.clear();
        for (const cb of detailRoot.querySelectorAll('[data-pl-check]:checked')) cb.checked = false;
        syncSelection();
        detailRoot.querySelector('#playlist-select-toggle')?.focus({ preventScroll: true });
      });
      detailRoot.querySelector('#pl-batch-like')?.addEventListener('click', async () => {
        const selectedTracks = allTracks.filter((t) => state.playlistSelectedIds.has(t.id));
        if (!selectedTracks.length) return;
        const added = await addTracksToFavorites(selectedTracks);
        if (state.mode !== mode || state.detail?.id !== data.id || state.detail.kind !== 'playlist')
          return;
        selectedIds.clear();
        state.playlistSelectMode = false;
        renderDetail();
        await refreshMusicLibrary();
        onToast?.(
          added
            ? `Добавлено в «Любимое»: ${pluralTracks(added)}`
            : 'Все выбранные треки уже в «Любимом»',
        );
      });
      detailRoot.querySelector('#pl-batch-copy')?.addEventListener('click', (e) => {
        const selectedTracks = allTracks.filter((t) => state.playlistSelectedIds.has(t.id));
        if (!selectedTracks.length) return;
        openCopyTracksToPlaylistPanel(e.currentTarget, selectedTracks, data.id, () => {
          state.playlistSelectedIds.clear();
          state.playlistSelectMode = false;
          renderDetail();
        });
      });
      detailRoot.querySelector('#pl-batch-remove')?.addEventListener('click', async (event) => {
        const toRemove = [...selectedIds];
        if (!toRemove.length) return;
        const button = event.currentTarget;
        button.disabled = true;
        let removed = 0;
        for (const tid of toRemove) {
          if (
            state.mode !== mode ||
            state.detail?.id !== data.id ||
            state.detail.kind !== 'playlist'
          )
            break;
          try {
            await api(
              `/api/music/playlists/${encodeURIComponent(data.id)}/tracks/${encodeURIComponent(tid)}`,
              { method: 'DELETE' },
            );
            selectedIds.delete(tid);
            removed++;
          } catch {
            // Keep failed tracks selected for retry.
          }
        }
        button.disabled = false;
        if (state.mode !== mode) return;
        if (state.detail?.id === data.id && state.detail.kind === 'playlist') {
          state.playlistSelectMode = selectedIds.size > 0;
          renderDetail();
        }
        await refreshMusicLibrary();
        const failed = toRemove.length - removed;
        onToast?.(`Удалено треков: ${removed}` + (failed ? `. Не удалено: ${failed}` : ''));
      });
      detailRoot.querySelector('#playlist-tracks-box')?.addEventListener('change', (event) => {
        const cb = event.target.closest('[data-pl-check]');
        if (!cb) return;
        if (cb.checked) selectedIds.add(cb.dataset.plCheck);
        else selectedIds.delete(cb.dataset.plCheck);
        syncSelection();
      });
      const playlistRows = detailRoot.querySelector('#playlist-tracks-box');
      function playlistRow(t, i) {
        const rowHtml = renderTrackRow(t, i, { playlistId: data.id });
        if (state.playlistSelectMode) {
          const checkedAttr = selectedIds.has(t.id) ? ' checked' : '';
          return rowHtml
            .replace('data-track-id=', `data-batch-row="1" data-track-id=`)
            .replace(
              `<span class="music-track-num">${i + 1}</span>`,
              `<input type="checkbox" class="pl-row-check" data-pl-check="${esc(t.id)}"${checkedAttr} aria-label="Выбрать ${esc(t.title)}" />`,
            );
        }
        if (canReorder && tracks.length > 1) {
          return rowHtml
            .replace('draggable="true"', 'draggable="false"')
            .replace(
              `<span class="music-track-num">${i + 1}</span>`,
              `<span class="pl-drag-num"><span class="pl-drag-handle" title="Перетащить">⋮⋮</span><span class="pl-num-text">${i + 1}</span></span>`,
            )
            .replace(
              '<button type="button" class="music-row-btn" data-track-more=',
              `<button type="button" class="music-row-btn pl-move-btn" data-pl-move-up="${i}"${i === 0 ? ' disabled' : ''} aria-label="Выше" title="Выше">↑</button><button type="button" class="music-row-btn pl-move-btn" data-pl-move-down="${i}"${i === tracks.length - 1 ? ' disabled' : ''} aria-label="Ниже" title="Ниже">↓</button><button type="button" class="music-row-btn" data-track-more=`,
            );
        }
        return rowHtml;
      }
      if (tracks.length) {
        if (previousPlaylist) batches.set(playlistRows, previousPlaylist);
        showTrackBatches(playlistRows, tracks, [state.mode, data.id, pf, state.playlistSort], {
          render: playlistRow,
        });
      }
      if (canReorder) wirePlaylistOrder(playlistRows, data);

      const finder = detailRoot.querySelector('.playlist-finder');
      const toggleFinder = (open) => {
        const panel = detailRoot.querySelector('.playlist-finder');
        const trigger = detailRoot.querySelector('#detail-add-pl');
        panel.hidden = !open;
        trigger.setAttribute('aria-expanded', String(open));
        if (open) {
          const input = panel.querySelector('input');
          input.focus({ preventScroll: true });
          input.select();
          panel.scrollIntoView({ block: 'start' });
        } else {
          trigger.focus({ preventScroll: true });
          trigger.closest('.detail-hero').scrollIntoView({ block: 'nearest' });
        }
      };
      detailRoot.querySelector('#detail-add-pl').onclick = () => toggleFinder(true);
      finder.querySelector('[data-close-finder]').onclick = () => toggleFinder(false);
      finder.onkeydown = (event) => {
        if (event.key === 'Escape' && !finder.querySelector('input').value) toggleFinder(false);
      };
      const quickInput = detailRoot.querySelector('#playlist-quick-find');
      const quickResults = detailRoot.querySelector('#playlist-quick-results');
      let qTimer = 0;
      let searchRequest;
      const mode = state.mode;
      function quickGroup(title, tracks) {
        if (!tracks.length) return;
        registerTracks(tracks);
        const group = document.createElement('section');
        const included = new Set(state.detail.data.tracks.map((t) => t.id));
        group.innerHTML =
          `<h4>${esc(title)}</h4>` +
          tracks
            .map((t) => {
              const already = included.has(t.id);
              const artists = getTrackArtists(t)
                .map((a) => a.name)
                .join(', ');
              return `<div class="music-track-row compact" data-track-id="${esc(t.id)}">
            <button type="button" class="music-track-cover" data-play-track="${esc(t.id)}" aria-label="Слушать ${esc(t.title)}">${t.cover_url ? `<img src="${esc(artworkSize(t.cover_url, 56))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('music-2')}<span class="cover-overlay">${iconMarkup('play')}</span></button>
            <div class="music-track-main">
              <div class="music-track-title"><button type="button" data-play-track="${esc(t.id)}">${esc(t.title)}</button></div>
              <div class="music-track-sub"><span>${esc(artists)}</span></div>
            </div>
            <span class="music-track-dur">${fmtDur(t.duration_sec)}</span>
            <button type="button" class="pill-chip${already ? ' active' : ''}" data-quick-add="${esc(t.id)}"${already ? ' disabled' : ''}>${already ? `${iconMarkup('check')}Добавлен` : '+ Добавить'}</button>
          </div>`;
            })
            .join('');
        group.onclick = async (ev) => {
          if (mode !== state.mode || state.detail?.id !== data.id) return;
          const add = ev.target.closest('[data-quick-add]');
          if (add && !add.disabled) {
            const tr = tracks.find((t) => t.id === add.dataset.quickAdd);
            if (!tr) return;
            add.disabled = true;
            try {
              await togglePlaylistTrack(data.id, tr, 'add');
            } catch (error) {
              add.disabled = false;
              onToast?.(error.message);
            }
            return;
          }
          const button = ev.target.closest('[data-play-track]');
          const selected = tracks.find((t) => t.id === button?.dataset.playTrack);
          if (selected?.id && selected.id === engine.current?.id) engine.toggle();
          else if (selected) onPlayTrack?.(selected, tracks);
        };
        quickResults.append(group);
        syncPlayingRows();
      }
      quickInput.addEventListener('input', () => {
        clearTimeout(qTimer);
        searchRequest?.abort();
        quickResults.replaceChildren();
        const q = quickInput.value.trim();
        if (!q) return;
        const device = findDeviceTracks(q).slice(0, 8);
        quickGroup('На устройстве', device);
        const status = document.createElement('p');
        status.className = 'muted';
        status.setAttribute('role', 'status');
        quickResults.append(status);
        if (q.length < 2) {
          status.textContent = 'Для поиска в каталоге введите ещё один символ.';
          return;
        }
        status.textContent = 'Поиск в каталоге…';
        searchRequest = new AbortController();
        const { signal } = searchRequest;
        const valid = () =>
          !signal.aborted &&
          mode === state.mode &&
          quickInput.isConnected &&
          state.detail?.id === data.id;
        qTimer = setTimeout(async () => {
          if (!valid()) return;
          try {
            const srcParam = activeCatalogSourcesParam();
            const res = await api(
              `/api/catalog/search?q=${encodeURIComponent(q)}&type=tracks&record=0${srcParam ? '&sources=' + encodeURIComponent(srcParam) : ''}`,
              { signal },
            );
            if (!valid()) return;
            const localIds = new Set(device.map((t) => t.id));
            const found = (res.tracks || [])
              .filter((t) => !localIds.has(t.id) && !localIds.has(t.job_id))
              .slice(0, 8);
            if (!found.length && !device.length)
              status.textContent = 'Ничего не найдено. Попробуйте другое название.';
            else status.remove();
            quickGroup('Каталог', found);
          } catch {
            if (valid())
              status.textContent = device.length
                ? 'Каталог недоступен. Можно добавить треки с устройства.'
                : 'Поиск недоступен. Проверьте подключение и повторите запрос.';
          }
        }, 280);
      });
    }
  }

  // --- Redesigned Listener Library View ---
  function getMergedAllTracks() {
    const localTracks = getLocalJobs()
      .filter((j) => j.status === 'done' && !j.deletedAt)
      .map(jobToMusicTrack);
    return dedupeCanonicalTracks(state.library.savedTracks, localTracks);
  }

  function historyPaused() {
    return localStorage.getItem('history-paused-' + state.mode) === 'true';
  }

  function renderHistoryTools(body) {
    const previous = listenerLibraryRoot.querySelector('[data-history-tools]');
    if (state.libraryTab !== 'history') {
      previous?.remove();
      return;
    }
    const bar = previous || document.createElement('div');
    if (!previous) {
      bar.className = 'music-section-head history-tools';
      bar.dataset.historyTools = '';
      bar.innerHTML = `<span role="status"></span>
        <button type="button" class="pill-chip" data-history-pause></button>
        <button type="button" class="pill-chip" data-history-clear>Очистить</button>`;
      body.before(bar);
      bar.querySelector('[data-history-pause]').onclick = () => {
        localStorage.setItem('history-paused-' + state.mode, String(!historyPaused()));
        renderHistoryTools(body);
      };
      bar.querySelector('[data-history-clear]').onclick = (event) => {
        const mode = state.mode;
        const panel = showPanel(
          event.currentTarget,
          'playlist-name-panel history-confirm',
          `<header><h2>Очистить историю?</h2><button class="music-row-btn" data-dismiss aria-label="Закрыть">${iconMarkup('close')}</button></header>
          <p>Удалятся все записи о прослушивании. Треки, плейлисты и история поиска останутся.</p>
          <button type="button" class="music-btn-primary" data-confirm>Очистить историю</button>`,
        );
        panel.querySelector('[data-confirm]').onclick = async (e) => {
          if (mode !== state.mode) return;
          const btn = e.currentTarget;
          btn.disabled = true;
          try {
            await api('/api/music/history', { method: 'DELETE' });
            if (mode !== state.mode) return;
            if (panel.matches(':popover-open')) panel.hidePopover();
            await refreshMusicLibrary();
            onToast?.('История прослушиваний очищена');
          } catch (error) {
            btn.disabled = false;
            onToast?.(error.message);
          }
        };
      };
    }
    const paused = historyPaused();
    bar.querySelector('[role=status]').textContent = paused
      ? 'Запись истории на паузе'
      : 'Последние прослушивания';
    bar.querySelector('[data-history-pause]').textContent = paused
      ? 'Возобновить'
      : 'Приостановить';
    bar.querySelector('[data-history-clear]').disabled = !state.library.history.length;
  }

  const trackBatch = 60;
  const batches = new WeakMap();
  function stopBatch(body) {
    if (!body) return;
    const previous = batches.get(body);
    previous?.observer?.disconnect();
    if (previous) previous.observer = undefined;
    batches.delete(body);
    return previous;
  }

  function showTrackBatches(body, list, filters, options = {}, initial = trackBatch) {
    const previous = stopBatch(body);
    const key = JSON.stringify(filters);
    const batch = { key, shown: 0 };
    batches.set(body, batch);
    body.innerHTML =
      '<div class="music-track-list"></div><button type="button" class="pill-chip lib-more-btn" data-library-more></button>';
    const rows = body.firstElementChild;
    const more = body.lastElementChild;
    function append(count) {
      if (!more.isConnected || batches.get(body) !== batch) return;
      const start = batch.shown;
      const fragment = document.createElement('template');
      const chunk = list.slice(start, start + count);
      const render = options.render || renderTrackRow;
      fragment.innerHTML = chunk.map((track, i) => render(track, start + i, options)).join('');
      if (options.render) {
        let index = start;
        for (const row of fragment.content.children) row.dataset.playlistIndex = String(index++);
      }
      batch.shown += chunk.length;
      if (start) observeCredits(fragment.content);
      rows.append(fragment.content);
      if (start) syncPlayingRows();
      if (batch.shown === list.length) {
        batch.observer?.disconnect();
        more.remove();
      } else {
        more.textContent = `Показать ещё · ${batch.shown} из ${list.length}`;
      }
    }
    append(previous?.key === key ? Math.max(initial, previous.shown) : initial);
    wireTrackContainer(body, list);
    if (batch.shown === list.length) return;
    more.onclick = () => {
      const first = batch.shown;
      append(trackBatch);
      rows.children[first]?.querySelector('[data-play-track]')?.focus({ preventScroll: true });
    };
    batch.observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting) && document.activeElement !== more)
          append(trackBatch);
      },
      { rootMargin: '350px 0px' },
    );
    batch.observer.observe(more);
  }

  function renderPlaylistCoverArt(playlist, size = 250) {
    if (playlist?.cover_url) {
      return `<img src="${esc(artworkSize(playlist.cover_url, size))}" alt="" loading="lazy" decoding="async" referrerpolicy="no-referrer" />`;
    }
    const covers = [];
    const seen = new Set();
    for (const t of playlist?.tracks || []) {
      if (t?.cover_url && !seen.has(t.cover_url)) {
        seen.add(t.cover_url);
        covers.push(t.cover_url);
        if (covers.length === 4) break;
      }
    }
    if (covers.length >= 4) {
      const tileSize = size >= 140 ? 250 : 120;
      return `<span class="playlist-collage-2x2">${covers
        .map(
          (c) =>
            `<img src="${esc(artworkSize(c, tileSize))}" alt="" loading="lazy" decoding="async" referrerpolicy="no-referrer" />`,
        )
        .join('')}</span>`;
    }
    if (covers[0]) {
      return `<img src="${esc(artworkSize(covers[0], size))}" alt="" loading="lazy" decoding="async" referrerpolicy="no-referrer" />`;
    }
    return iconMarkup('list-music');
  }

  function sortPlaylistTracks(tracks, sortKey) {
    const copy = [...tracks];
    if (sortKey === 'added_desc') {
      copy.sort(
        (a, b) =>
          Number(b.playlist_added_at || b.added_at || 0) -
          Number(a.playlist_added_at || a.added_at || 0),
      );
    } else if (sortKey === 'added_asc') {
      copy.sort(
        (a, b) =>
          Number(a.playlist_added_at || a.added_at || 0) -
          Number(b.playlist_added_at || b.added_at || 0),
      );
    } else if (sortKey === 'title') {
      copy.sort((a, b) => String(a.title || '').localeCompare(String(b.title || ''), 'ru'));
    } else if (sortKey === 'artist') {
      copy.sort((a, b) => String(a.artist || '').localeCompare(String(b.artist || ''), 'ru'));
    } else if (sortKey === 'duration') {
      copy.sort((a, b) => Number(b.duration_sec || 0) - Number(a.duration_sec || 0));
    }
    return copy;
  }

  const playlistDrafts = new Map();
  function openPlaylistEditorDialog(anchor, existing = null) {
    return new Promise((resolve) => {
      const mode = state.mode;
      const draft = existing || playlistDrafts.get(mode) || {};
      let result = null;
      let coverDataUrl = draft.coverDataUrl || null;
      let clearCover = false;
      const isEdit = Boolean(existing?.id);
      const panel = showPanel(
        anchor,
        'playlist-name-panel playlist-editor-panel',
        `<form>
          <header>
            <h2>${isEdit ? 'Редактировать плейлист' : 'Новый плейлист'}</h2>
            <button type="button" class="music-row-btn" data-dismiss aria-label="Закрыть">${iconMarkup('close')}</button>
          </header>
          <div class="pl-editor-body">
            <div class="pl-editor-fields">
              <label class="pl-field-label" for="pl-name-input">Название</label>
              <input id="pl-name-input" type="text" maxlength="100" required placeholder="Например: Ночной драйв" />
            </div>
            <div class="pl-editor-cover-col">
              <button type="button" class="pl-editor-cover-preview" id="pl-editor-preview" aria-label="Выбрать обложку">${isEdit ? renderPlaylistCoverArt(existing, 250) : iconMarkup('plus') + 'Обложка'}</button>
              <input id="pl-editor-cover-file" type="file" accept="image/jpeg,image/png,image/webp" hidden />
              <button type="button" class="pill-chip" id="pl-editor-cover-clear" ${existing?.cover_url || coverDataUrl ? '' : 'hidden'}>Сбросить</button>
            </div>
          </div>
          <textarea id="pl-desc-input" aria-label="Описание" rows="3" maxlength="300" placeholder="Описание · необязательно" ${draft.description ? '' : 'hidden'}></textarea>
          <div class="pl-editor-footer">
            <button type="button" data-description ${draft.description ? 'hidden' : ''}>${iconMarkup('plus')}Добавить описание</button>
            <small data-count></small>
            <button type="submit" class="music-btn-primary">${isEdit ? 'Сохранить' : 'Создать'}</button>
          </div>
        </form>`,
        () => {
          if (!isEdit) {
            if (result) playlistDrafts.delete(mode);
            else
              playlistDrafts.set(mode, {
                title: titleInput.value,
                description: descInput.value,
                coverDataUrl,
              });
          }
          resolve(result);
        },
      );
      const titleInput = panel.querySelector('#pl-name-input');
      const descInput = panel.querySelector('#pl-desc-input');
      const fileInput = panel.querySelector('#pl-editor-cover-file');
      const preview = panel.querySelector('#pl-editor-preview');
      const clearBtn = panel.querySelector('#pl-editor-cover-clear');
      titleInput.value = draft.title || '';
      descInput.value = draft.description || '';
      const submit = panel.querySelector('[type=submit]');
      const describe = panel.querySelector('[data-description]');
      const update = () => {
        submit.disabled = !titleInput.value.trim();
        panel.querySelector('[data-count]').textContent = descInput.hidden
          ? ''
          : descInput.value.length + ' / 300';
      };
      describe.onclick = () => {
        describe.hidden = true;
        descInput.hidden = false;
        update();
        descInput.focus();
      };
      titleInput.oninput = descInput.oninput = update;
      preview.onclick = () => fileInput.click();
      if (coverDataUrl) preview.innerHTML = `<img src="${coverDataUrl}" alt="" />`;
      update();

      clearBtn?.addEventListener('click', () => {
        coverDataUrl = null;
        clearCover = true;
        preview.innerHTML = existing
          ? renderPlaylistCoverArt({ ...existing, cover_url: '' }, 250)
          : iconMarkup('plus') + 'Обложка';
        fileInput.value = '';
        clearBtn.hidden = true;
      });

      fileInput?.addEventListener('change', async () => {
        const file = fileInput.files?.[0];
        if (!file) return;
        try {
          const bmp = await createImageBitmap(file);
          const size = 512;
          const canvas = document.createElement('canvas');
          canvas.width = size;
          canvas.height = size;
          const ctx = canvas.getContext('2d');
          const minSide = Math.min(bmp.width, bmp.height);
          const sx = (bmp.width - minSide) / 2;
          const sy = (bmp.height - minSide) / 2;
          ctx.drawImage(bmp, sx, sy, minSide, minSide, 0, 0, size, size);
          bmp.close?.();
          coverDataUrl = canvas.toDataURL('image/webp', 0.86);
          if (!coverDataUrl.startsWith('data:image/webp')) {
            coverDataUrl = canvas.toDataURL('image/jpeg', 0.88);
          }
          clearCover = false;
          preview.innerHTML = `<img src="${coverDataUrl}" alt="" />`;
          if (clearBtn) clearBtn.hidden = false;
        } catch {
          onToast?.('Не удалось прочитать изображение');
        }
      });

      panel.querySelector('form').onsubmit = (e) => {
        e.preventDefault();
        const title = titleInput.value.trim();
        if (!title) return;
        result = {
          title,
          description: descInput.value.trim(),
          coverDataUrl,
          clearCover,
        };
        panel.hidePopover();
      };
      titleInput.focus();
      titleInput.select();
    });
  }

  function renderListenerLibrary() {
    if (!listenerLibraryRoot) return;
    const body = listenerLibraryRoot.querySelector('#listener-library-body');
    if (!body) return;

    const q = state.libraryQuery.trim().toLowerCase();
    const matches = libraryMatcher(q);
    const matchText = (t) =>
      !q || matches(t.title, t.artist, t.album, ...getTrackArtists(t).map((a) => a.name));
    const filterTracks = (list) =>
      list.filter((t) => matchText(t) && (!state.offlineOnly || isTrackOffline(t)));

    const seenHist = new Set();
    const uniqueHistory = state.library.history.filter((t) => {
      if (!t?.id || seenHist.has(t.id)) return false;
      seenHist.add(t.id);
      return true;
    });

    const filteredPlaylists = state.library.playlists.filter(
      (p) => !q || matches(p.title, p.description),
    );
    const filteredFavs = filterTracks(getAllFavoriteTracks());
    const filteredAlbums = state.library.savedAlbums.filter(
      (a) => !q || matches(a.title, a.artist),
    );
    const filteredArtists = state.library.followedArtists.filter((a) => !q || matches(a.name));
    const filteredHistory = filterTracks(uniqueHistory);
    const filteredSaved = filterTracks(getMergedAllTracks());

    const favPreview = filteredFavs.slice(0, 6);
    const histPreview = filteredHistory.slice(0, 8);

    const paused = historyPaused();

    const sections = [];

    if (!q || filteredPlaylists.length) {
      sections.push(`<section class="lib-section">
        <div class="music-section-head">
          <h2>Плейлисты <span class="lib-count">${state.library.playlists.length}</span></h2>
        </div>
        <div class="music-rail lib-playlists-rail">
          ${
            !q
              ? `<button type="button" class="catalog-card lib-new-pl-card" id="lib-new-playlist-card">
                  <span class="catalog-card-art">${iconMarkup('plus')}</span>
                  <strong>Создать плейлист</strong>
                  <span>Новая подборка</span>
                </button>`
              : ''
          }
          ${filteredPlaylists
            .map(
              (
                p,
              ) => `<div class="catalog-card lib-playlist-card" data-open-playlist="${esc(p.id)}" role="button" tabindex="0">
                <span class="catalog-card-art">${renderPlaylistCoverArt(p, 250)}
                  ${p.tracks?.length ? `<button type="button" class="card-quick-play" data-lib-play-pl="${esc(p.id)}" aria-label="Слушать ${esc(p.title)}">${iconMarkup('play')}</button>` : ''}
                </span>
                <strong>${esc(p.title)}</strong>
                <span>${pluralTracks(p.tracks?.length || 0)}</span>
              </div>`,
            )
            .join('')}
        </div>
      </section>`);
    }

    if (filteredFavs.length || !q) {
      sections.push(`<section class="lib-section">
        <div class="music-section-head">
          <h2>Любимые треки</h2>
          <div class="home-section-actions">
            ${favPreview.length ? `<button type="button" class="pill-chip" id="lib-play-favs">${iconMarkup('play')}Слушать</button>` : ''}
            <button type="button" class="pill-chip" id="lib-open-all-favs">Все любимые (${filteredFavs.length}) →</button>
          </div>
        </div>
        ${
          favPreview.length
            ? `<div class="music-track-list lib-fav-list">${favPreview
                .map((t, i) => renderTrackRow(t, i, { compact: true }))
                .join('')}</div>`
            : `<div class="lib-inline-empty">${iconMarkup('heart')}<span>${state.offlineOnly ? 'Нет офлайн-треков среди любимых.' : 'Нажимайте на сердце у понравившихся песен — они появятся здесь.'}</span></div>`
        }
      </section>`);
    }

    if (filteredAlbums.length || !q) {
      sections.push(`<section class="lib-section">
        <div class="music-section-head">
          <h2>Альбомы <span class="lib-count">${filteredAlbums.length}</span></h2>
        </div>
        ${
          filteredAlbums.length
            ? `<div class="music-rail">${filteredAlbums
                .map((a) =>
                  renderAlbumCard({
                    id: a.album_id,
                    title: a.title,
                    artist: [a.artist, a.release_date ? a.release_date.slice(0, 4) : '']
                      .filter(Boolean)
                      .join(' · '),
                    cover_url: a.cover_url,
                    release_date: a.release_date,
                  }),
                )
                .join('')}</div>`
            : `<div class="lib-inline-empty">${iconMarkup('disc-3')}<span>Откройте любой альбом и нажмите «Сохранить альбом».</span></div>`
        }
      </section>`);
    }

    if (filteredArtists.length || !q) {
      sections.push(`<section class="lib-section">
        <div class="music-section-head">
          <h2>Артисты <span class="lib-count">${filteredArtists.length}</span></h2>
        </div>
        ${
          filteredArtists.length
            ? `<div class="music-rail">${filteredArtists
                .map((a) =>
                  renderArtistCard({ id: a.artist_id, name: a.name, picture_url: a.picture_url }),
                )
                .join('')}</div>`
            : `<div class="lib-inline-empty">${iconMarkup('circle-user-round')}<span>Подпишитесь на любимых исполнителей на их странице.</span></div>`
        }
      </section>`);
    }

    if (filteredHistory.length || !q) {
      sections.push(`<section class="lib-section">
        <div class="music-section-head">
          <h2>История прослушивания</h2>
          <div class="home-section-actions">
            <button type="button" class="pill-chip${paused ? ' active' : ''}" id="lib-history-pause">${paused ? 'Возобновить' : 'Пауза записи'}</button>
            <button type="button" class="pill-chip" id="lib-history-clear"${!state.library.history.length ? ' disabled' : ''}>Очистить</button>
          </div>
        </div>
        ${
          histPreview.length
            ? `<div class="lib-history-list"></div>
              ${
                filteredHistory.length > 8
                  ? `<button type="button" class="pill-chip lib-more-btn" id="lib-history-more">${state.libraryHistoryExpanded ? 'Свернуть' : `Показать ещё (${filteredHistory.length - histPreview.length})`}</button>`
                  : ''
              }`
            : `<div class="lib-inline-empty">${iconMarkup('history')}<span>${paused ? 'Запись истории на паузе.' : 'Здесь появятся недавно прослушанные треки.'}</span></div>`
        }
      </section>`);
    }

    if (filteredSaved.length) {
      sections.push(`<section class="lib-section">
        <div class="music-section-head">
          <h2>Сохранённые и локальные файлы <span class="lib-count">${filteredSaved.length}</span></h2>
        </div>
        <div class="lib-saved-list"></div>
      </section>`);
    }

    if (!sections.length) {
      stopBatch(body.querySelector('.lib-saved-list'));
      stopBatch(body.querySelector('.lib-history-list'));

      body.innerHTML = `<div class="music-empty-box">${iconMarkup('search')}<h3>Ничего не найдено</h3><p>Попробуйте изменить запрос или выключить фильтр «Офлайн».</p></div>`;
      return;
    }

    const nextHtml = sections.join('');
    const oldSaved = stopBatch(body.querySelector('.lib-saved-list'));
    const oldHistory = stopBatch(body.querySelector('.lib-history-list'));
    body.innerHTML = nextHtml;

    body
      .querySelector('#lib-new-playlist-card')
      ?.addEventListener('click', (e) => void promptNewPlaylist(e.currentTarget));
    for (const btn of body.querySelectorAll('[data-lib-play-pl]')) {
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        const pl = state.library.playlists.find((p) => p.id === btn.dataset.libPlayPl);
        if (pl?.tracks?.[0]) onPlayTrack?.(pl.tracks[0], pl.tracks);
      });
    }
    body.querySelector('#lib-play-favs')?.addEventListener('click', () => {
      if (filteredFavs[0]) onPlayTrack?.(filteredFavs[0], filteredFavs);
    });
    body.querySelector('#lib-open-all-favs')?.addEventListener('click', () => {
      onShowPage?.('favorites');
    });
    body.querySelector('#lib-history-pause')?.addEventListener('click', () => {
      localStorage.setItem('history-paused-' + state.mode, String(!historyPaused()));
      renderListenerLibrary();
    });
    body.querySelector('#lib-history-clear')?.addEventListener('click', (event) => {
      const mode = state.mode;
      const panel = showPanel(
        event.currentTarget,
        'playlist-name-panel history-confirm',
        `<header><h2>Очистить историю?</h2><button class="music-row-btn" data-dismiss aria-label="Закрыть">${iconMarkup('close')}</button></header>
        <p>Удалятся все записи о прослушивании.</p>
        <button type="button" class="music-btn-primary" data-confirm>Очистить историю</button>`,
      );
      panel.querySelector('[data-confirm]').onclick = async (e) => {
        if (mode !== state.mode) return;
        const btn = e.currentTarget;
        btn.disabled = true;
        try {
          await api('/api/music/history', { method: 'DELETE' });
          if (mode !== state.mode) return;
          if (panel.matches(':popover-open')) panel.hidePopover();
          await refreshMusicLibrary();
          onToast?.('История прослушиваний очищена');
        } catch (error) {
          btn.disabled = false;
          onToast?.(error.message);
        }
      };
    });
    body.querySelector('#lib-history-more')?.addEventListener('click', () => {
      state.libraryHistoryExpanded = !state.libraryHistoryExpanded;
      renderListenerLibrary();
    });

    wireTrackContainer(body, []);
    const favBox = body.querySelector('.lib-fav-list');
    if (favBox) wireTrackContainer(favBox, filteredFavs);
    const histBox = body.querySelector('.lib-history-list');
    if (histBox) {
      if (state.libraryHistoryExpanded) {
        if (oldHistory) batches.set(histBox, oldHistory);
        showTrackBatches(histBox, filteredHistory, [state.mode, q, state.offlineOnly], {
          history: true,
        });
      } else {
        histBox.classList.add('music-track-list');
        histBox.innerHTML = histPreview
          .map((t, i) => renderTrackRow(t, i, { history: true }))
          .join('');
        wireTrackContainer(histBox, filteredHistory);
      }
    }
    const savedBox = body.querySelector('.lib-saved-list');
    if (savedBox) {
      if (oldSaved) batches.set(savedBox, oldSaved);
      showTrackBatches(
        savedBox,
        filteredSaved,
        [state.mode, q, state.offlineOnly],
        { compact: true },
        12,
      );
    }
  }

  // --- Dialogs: Playlist Name, Mode Picker, Source Switcher ---
  function showPanel(anchor, className, html, onClose) {
    const panel = document.createElement('section');
    panel.className = 'music-popover ' + className;
    panel.popover = 'auto';
    panel.setAttribute('role', 'dialog');
    panel.innerHTML = html;
    panel.setAttribute(
      'aria-label',
      panel.querySelector('h2')?.textContent?.trim() ||
        anchor?.getAttribute('aria-label') ||
        'Действия',
    );
    (anchor.closest('dialog[open]') || document.body).append(panel);
    const position = () => {
      if (!anchor?.isConnected) return panel.hidePopover();
      const a = anchor.getBoundingClientRect();
      const w = panel.offsetWidth,
        h = panel.offsetHeight;
      const side = anchor.closest('.sidebar');
      const x = side ? side.getBoundingClientRect().right + 10 : a.right - w;
      const y = side
        ? a.top - 10
        : a.bottom + 10 + h > innerHeight
          ? a.top - h - 10
          : a.bottom + 10;
      panel.style.left = Math.max(12, Math.min(x, innerWidth - w - 12)) + 'px';
      panel.style.top = Math.max(12, Math.min(y, innerHeight - h - 12)) + 'px';
    };
    const cleanup = new AbortController();
    const signal = cleanup.signal;
    anchor.setAttribute('aria-expanded', 'true');
    panel.addEventListener('beforetoggle', (e) => {
      if (e.newState !== 'closed') return;
      cleanup.abort();
      anchor.setAttribute('aria-expanded', 'false');
      queueMicrotask(() => panel.remove());
      onClose?.();
    });
    const dismissBtn = panel.querySelector('[data-dismiss]');
    if (dismissBtn) dismissBtn.onclick = () => panel.hidePopover();
    // A second click on the trigger should dismiss, without reopening on click.
    anchor.addEventListener(
      'pointerdown',
      () => {
        const stop = (e) => {
          e.preventDefault();
          e.stopImmediatePropagation();
        };
        anchor.addEventListener('click', stop, { capture: true, once: true });
        setTimeout(() => anchor.removeEventListener('click', stop, true), 600);
      },
      { signal },
    );
    panel.showPopover();
    position();
    const observer = new ResizeObserver(position);
    observer.observe(panel);
    signal.addEventListener('abort', () => observer.disconnect(), { once: true });
    window.addEventListener('resize', position, { signal });
    window.addEventListener('scroll', position, { capture: true, passive: true, signal });
    return panel;
  }

  function exportTracksToTxt(title, tracks) {
    const lines = (tracks || [])
      .map((t) => [t.artist, t.title].filter(Boolean).join(' - '))
      .filter(Boolean);
    if (!lines.length) {
      onToast?.('Нет треков для экспорта');
      return;
    }
    const blob = new Blob([lines.join('\n') + '\n'], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    const safeName = String(title || 'playlist')
      .replace(/[\\/:*?"<>|]+/g, '_')
      .slice(0, 64);
    a.href = url;
    a.download = `${safeName}.txt`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    onToast?.(`Экспортировано в TXT: ${pluralTracks(lines.length)}`);
  }

  async function addTracksToFavorites(tracksToAdd) {
    let added = 0;
    for (const tr of tracksToAdd || []) {
      if (!tr?.id || isTrackLiked(tr)) continue;
      try {
        if (tr.source === 'local' || tr._localJob) {
          const jobId = tr.job_id || tr.id;
          await api('/api/edit/' + encodeURIComponent(jobId), {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ favorite: true }),
          });
        } else {
          await api('/api/music/favorites/' + encodeURIComponent(tr.id), {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ track: tr }),
          });
        }
        added++;
      } catch {}
    }
    return added;
  }

  function openCopyTracksToPlaylistPanel(
    anchor,
    tracksToAdd,
    excludePlaylistId = '',
    onDone = null,
  ) {
    const list = (tracksToAdd || []).filter((t) => t?.id);
    if (!list.length) return;
    const otherPlaylists = state.library.playlists.filter((p) => p.id !== excludePlaylistId);
    const panel = showPanel(
      anchor,
      'playlist-copy-panel',
      `<header>
        <h2>Добавить ${esc(pluralTracks(list.length))}</h2>
        <button type="button" class="music-row-btn" data-dismiss aria-label="Закрыть">${iconMarkup('close')}</button>
      </header>
      <div class="playlist-copy-list">
        <button type="button" class="playlist-copy-item is-favorites" data-copy-target="__favorites__">
          ${iconMarkup('heart')}
          <span>В «Любимое»</span>
        </button>
        ${otherPlaylists
          .map(
            (
              p,
            ) => `<button type="button" class="playlist-copy-item" data-copy-target="${esc(p.id)}">
              ${iconMarkup('list-music')}
              <span>${esc(p.title)}</span>
              <small>${(p.tracks || []).length}</small>
            </button>`,
          )
          .join('')}
      </div>
      <form class="playlist-copy-create">
        <input type="text" maxlength="100" placeholder="Новый плейлист…" aria-label="Название нового плейлиста" />
        <button type="submit" class="music-btn-primary">Создать</button>
      </form>`,
    );

    const setBusy = (busy) => {
      for (const el of panel.querySelectorAll('button, input')) el.disabled = busy;
    };

    panel.querySelector('.playlist-copy-list').onclick = async (ev) => {
      const btn = ev.target.closest('[data-copy-target]');
      if (!btn || btn.disabled) return;
      const target = btn.dataset.copyTarget;
      setBusy(true);
      try {
        if (target === '__favorites__') {
          const added = await addTracksToFavorites(list);
          if (panel.matches(':popover-open')) panel.hidePopover();
          await refreshMusicLibrary();
          onToast?.(
            added
              ? `Добавлено в «Любимое»: ${pluralTracks(added)}`
              : 'Все треки уже находятся в «Любимом»',
          );
          onDone?.();
          return;
        }
        const pl = state.library.playlists.find((p) => p.id === target);
        const existingIds = new Set((pl?.tracks || []).map((t) => t.id));
        const toPush = list.filter((t) => !existingIds.has(t.id));
        let added = 0;
        for (const tr of toPush) {
          await api(`/api/music/playlists/${encodeURIComponent(target)}/tracks`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ track: tr }),
          }).catch(() => {});
          added++;
        }
        if (panel.matches(':popover-open')) panel.hidePopover();
        await refreshMusicLibrary();
        onToast?.(
          added
            ? `Добавлено в «${pl?.title || 'плейлист'}»: ${pluralTracks(added)}`
            : `Все треки уже есть в «${pl?.title || 'плейлисте'}»`,
        );
        onDone?.();
      } catch (err) {
        setBusy(false);
        onToast?.(err?.message || 'Не удалось добавить треки');
      }
    };

    const form = panel.querySelector('.playlist-copy-create');
    form.onsubmit = async (ev) => {
      ev.preventDefault();
      const input = form.querySelector('input');
      const title = input.value.trim();
      if (!title) return;
      setBusy(true);
      try {
        await api('/api/music/playlists', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ title, tracks: list }),
        });
        if (panel.matches(':popover-open')) panel.hidePopover();
        await refreshMusicLibrary();
        onToast?.(`Создан плейлист «${title}» (${pluralTracks(list.length)})`);
        onDone?.();
      } catch (err) {
        setBusy(false);
        onToast?.(err?.message || 'Не удалось создать плейлист');
      }
    };
  }

  function openPlaylistNameDialog(anchor, initial = '') {
    return new Promise((resolve) => {
      let value = null;
      const panel = showPanel(
        anchor,
        'playlist-name-panel',
        '<form><header><h2>' +
          (initial ? 'Переименовать плейлист' : 'Новый плейлист') +
          '</h2><button type="button" class="music-row-btn" data-dismiss aria-label="Закрыть">' +
          iconMarkup('close') +
          '</button></header>' +
          '<input id="pl-name-input" type="text" maxlength="100" required aria-label="Название плейлиста" placeholder="Название плейлиста" />' +
          '<button type="submit" class="music-btn-primary" disabled>' +
          (initial ? 'Сохранить' : 'Создать') +
          '</button></form>',
        () => resolve(value),
      );
      const input = panel.querySelector('input');
      input.value = initial;
      input.oninput = () => {
        panel.querySelector('[type=submit]').disabled =
          !input.value.trim() || input.value.trim() === initial;
      };
      panel.querySelector('form').onsubmit = (e) => {
        e.preventDefault();
        if (!input.value.trim()) return;
        value = input.value.trim();
        panel.hidePopover();
      };
      input.focus();
      input.select();
    });
  }

  async function promptNewPlaylist(anchor) {
    const edited = await openPlaylistEditorDialog(anchor);
    if (!edited?.title) return;
    try {
      const created = await api('/api/music/playlists', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          title: edited.title,
          description: edited.description || '',
        }),
      });
      if (created?.id && edited.coverDataUrl) {
        await api(`/api/music/playlists/${encodeURIComponent(created.id)}/cover`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ dataUrl: edited.coverDataUrl }),
        }).catch(() => {});
      }
      await refreshMusicLibrary();
      onToast?.(`Плейлист «${edited.title}» создан`);
      if (created?.id) openPlaylist(created.id);
    } catch (error) {
      onToast?.(error.message);
    }
  }

  function openAlternateSourcesPanel(track, anchor) {
    const alts = Array.isArray(track?.alternate_sources) ? track.alternate_sources : [];
    if (!alts.length || !anchor?.isConnected) return;
    const panel = showPanel(
      anchor,
      'source-switcher-panel',
      `<header><h2>Источники записи</h2><button type="button" class="music-row-btn" data-dismiss aria-label="Закрыть">${iconMarkup('close')}</button></header>
      <p>${esc(track.artist)} — ${esc(track.title)} · одна запись найдена на ${alts.length} площадках</p>
      <div class="source-candidate-list">
        ${alts
          .map((src, idx) => {
            const srcId = src.id || src.track_id || '';
            const srcKind = src.source || src.service || '';
            const isCurrent = srcId === track.id;
            return `<button type="button" class="source-candidate-btn${isCurrent ? ' is-current-source' : ''}" data-alt-idx="${idx}">
              <span class="source-candidate-info">
                <strong>${esc(src.source_label || sourceShortLabel(srcKind))}${isCurrent ? ' · активный' : ''}</strong>
                <small>${esc(src.title || track.title)}${src.duration_sec ? ' · ' + fmtDur(src.duration_sec) : ''}${src.playable === false ? ' · только оригинал' : ''}</small>
              </span>
              ${iconMarkup(src.playable === false ? 'arrow-up-right' : 'play')}
            </button>`;
          })
          .join('')}
      </div>`,
    );
    panel.querySelector('.source-candidate-list').onclick = (ev) => {
      const btn = ev.target.closest('[data-alt-idx]');
      if (!btn) return;
      const picked = alts[Number(btn.dataset.altIdx)];
      if (!picked) return;
      panel.hidePopover();
      if (picked.playable === false) {
        if (picked.source_url) onOpenOriginal?.({ ...track, source_url: picked.source_url });
        else onToast?.('Проигрывание в этом источнике недоступно');
        return;
      }
      const pickedId = picked.id || picked.track_id || track.id;
      const pickedSource = picked.source || picked.service || track.source;
      const chosenTrack = {
        ...track,
        id: pickedId,
        source: pickedSource,
        source_label: picked.source_label || sourceShortLabel(pickedSource) || track.source_label,
        source_url: picked.source_url || track.source_url,
        duration_sec: picked.duration_sec || track.duration_sec,
        playable: picked.playable !== false,
      };
      registerTracks([chosenTrack]);
      onPlayTrack?.(chosenTrack, [chosenTrack]);
    };
  }

  async function openSourceSwitcher(track, anchor) {
    if (!track || track.source === 'local' || !anchor?.isConnected) return;
    const mode = state.mode;
    const controller = new AbortController();
    const d = showPanel(
      anchor,
      'source-switcher-panel',
      `
      <header><h2>Выбрать запись</h2><button type="button" class="music-row-btn" data-dismiss aria-label="Закрыть">${iconMarkup('close')}</button></header>
      <p>${esc(
        getTrackArtists(track)
          .map((a) => a.name)
          .join(', '),
      )} — ${esc(track.title)} · ${fmtDur(track.duration_sec)}</p>
      <p role="status">Ищем другие записи на YouTube Music и SoundCloud…</p>
      <div class="source-candidate-list"></div>`,
      () => controller.abort(),
    );
    const status = d.querySelector('[role=status]');
    const box = d.querySelector('.source-candidate-list');
    const url = '/api/music/sources/' + encodeURIComponent(track.id);
    d.querySelector('[data-dismiss]').focus({ preventScroll: true });
    try {
      const params = new URLSearchParams({
        title: track.title,
        artist: track.artist,
        duration: String(track.duration_sec || 0),
      });
      const res = await api(url + '?' + params, { signal: controller.signal });
      if (controller.signal.aborted || mode !== state.mode) return;
      const list = res.candidates || [];
      if (!list.length) {
        status.textContent = 'Других записей пока нет.';
        return;
      }
      status.textContent = 'Выберите версию, если сейчас звучит другая песня.';
      box.innerHTML = list
        .map((c, idx) => {
          const prov = c.provider === 'soundcloud' ? 'SoundCloud' : 'YouTube Music';
          return `<button type="button" class="source-candidate-btn" data-cand="${idx}">
        ${c.thumbnail ? `<img src="${esc(c.thumbnail)}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('disc-3')}
        <span class="source-candidate-info"><strong>${esc(c.title)}</strong><small>${esc(prov)} · ${esc(c.artist || prov)} · ${fmtDur(c.duration_sec)}</small></span>
      </button>`;
        })
        .join('');
      box.onclick = async (event) => {
        const button = event.target.closest('[data-cand]');
        if (!button || button.disabled || mode !== state.mode) return;
        for (const candidate of box.children) candidate.disabled = true;
        status.textContent = 'Проверяем выбранную запись…';
        try {
          await api(url, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(list[Number(button.dataset.cand)]),
          });
          if (mode !== state.mode) return;
          if (d.matches(':popover-open')) d.hidePopover();
          state.library.cachedIds = state.library.cachedIds.filter((id) => id !== track.id);
          if (engine.current?.id === track.id) {
            const resume = engine.playing || engine.loading;
            const position = engine.time;
            engine.load(false, position);
            if (resume) engine.resume();
          } else if (engine.prepared?.trackId === track.id) {
            engine.cancelCrossfade();
            engine.updateCrossfade();
          }
          onToast?.('Запись обновлена');
        } catch (error) {
          status.textContent = 'Не удалось включить запись. Выберите другую версию.';
          for (const candidate of box.children) candidate.disabled = false;
        }
      };
    } catch (error) {
      if (controller.signal.aborted) return;
      status.textContent = 'Не удалось загрузить варианты.';
      box.innerHTML = '<button class="music-btn-secondary" type="button">Повторить поиск</button>';
      box.firstElementChild.onclick = () => {
        d.hidePopover();
        void openSourceSwitcher(track, anchor);
      };
    }
  }

  // --- Mount UI Roots ---
  function mountCatalogSearch(root, { onSwitchRawSource, onCloseRawSource }) {
    catalogRoot = root;
    if (!root) return;
    const input = root.querySelector('#catalog-search-input');
    const clearBtn = root.querySelector('#catalog-search-clear');

    input?.addEventListener('input', () => {
      searchAbort?.abort();
      if (clearBtn) clearBtn.hidden = !input.value;
      if (state.searchSource !== 'catalog') return;
      clearTimeout(searchTimer);
      searchTimer = setTimeout(() => void runCatalogSearch(input.value, { record: false }), 235);
    });

    input?.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && state.searchSource === 'catalog') {
        e.preventDefault();
        clearTimeout(searchTimer);
        void runCatalogSearch(input.value, { record: true });
      }
    });

    clearBtn?.addEventListener('click', () => {
      clearTimeout(searchTimer);
      if (input) input.value = '';
      clearBtn.hidden = true;
      void runCatalogSearch('');
      input?.focus();
    });

    for (const btn of root.querySelectorAll('[data-catalog-type]')) {
      btn.addEventListener('click', () => {
        clearTimeout(searchTimer);
        state.query = input.value.trim();
        state.catalogType = btn.dataset.catalogType;
        const typeGroup = root.querySelector('.catalog-filter-chips');
        if (typeGroup) selectPillButton(typeGroup, 'data-catalog-type', state.catalogType);
        if (state.query) void runCatalogSearch(state.query, { record: false });
        else void renderCatalogSearch();
      });
    }

    void renderCatalogSearch();
  }

  function mountHomePage(root) {
    homeRoot = root;
    if (!root) return;
    if (!root.hidden) void renderHomePage();
  }

  function mountFavoritesPage(root) {
    favoritesRoot = root;
    if (!root) return;
    renderFavoritesPage();
  }

  function mountDetailRoot(root) {
    detailRoot = root;
  }

  function mountListenerLibrary(root) {
    listenerLibraryRoot = root;
    if (!root) return;
    const searchInput = root.querySelector('#listener-library-search');
    searchInput?.addEventListener('input', () => {
      state.libraryQuery = searchInput.value;
      renderListenerLibrary();
    });
    const offlineBtn = root.querySelector('#listener-offline-toggle');
    offlineBtn?.addEventListener('click', () => {
      state.offlineOnly = !state.offlineOnly;
      offlineBtn.classList.toggle('active', state.offlineOnly);
      offlineBtn.setAttribute('aria-pressed', String(state.offlineOnly));
      renderListenerLibrary();
    });
    const offlineModeBtn = root.querySelector('#listener-offline-mode-btn');
    if (offlineModeBtn) {
      offlineModeBtn.classList.toggle('active', state.offlineMode);
      offlineModeBtn.setAttribute('aria-pressed', String(state.offlineMode));
      offlineModeBtn.addEventListener('click', () => setOfflineMode(!state.offlineMode));
    }
    root
      .querySelector('#lib-header-new-playlist')
      ?.addEventListener('click', (e) => void promptNewPlaylist(e.currentTarget));
    root
      .querySelector('#lib-header-import-external')
      ?.addEventListener('click', () => openExternalImport());
    renderListenerLibrary();
  }

  const quickSearch = createQuickSearchPalette({
    api,
    getCatalogSourcesParam: activeCatalogSourcesParam,
    getLocalData: () => ({
      searchHistory: state.library.searchHistory || [],
      playlists: state.library.playlists || [],
      localTracks: getMergedAllTracks(),
      recentTracks: (() => {
        const seen = new Set();
        return state.library.history.filter((t) => {
          if (!t?.id || seen.has(t.id)) return false;
          seen.add(t.id);
          return true;
        });
      })(),
    }),
    isTrackLiked,
    onPlayTrack: (track, queue) => {
      registerTracks(queue?.length ? queue : [track]);
      onPlayTrack?.(track, queue?.length ? queue : [track]);
    },
    onToggleLike: (track) => toggleLike(track),
    onOpenArtist: (id) => void openArtist(Number(id)),
    onOpenAlbum: (id) => void openAlbum(Number(id)),
    onOpenPlaylist: (id) => openPlaylist(id),
    onNavigate: (page) => onShowPage?.(page),
    onCreatePlaylist: () => {
      const anchor = document.querySelector('#sidebar-create-playlist') || document.body;
      void promptNewPlaylist(anchor);
    },
    onOpenFullSearch: (q) => {
      onShowPage?.('discover');
      const input = document.querySelector('#catalog-search-input');
      if (input) {
        input.value = q;
        input.focus();
      }
      void runCatalogSearch(q, { record: true });
    },
    onRemoveSearchHistory: async (q) => {
      await api('/api/music/search-history?q=' + encodeURIComponent(q), { method: 'DELETE' });
      await refreshMusicLibrary();
    },
  });
  window.yoump3QuickSearch = () => quickSearch.open();

  engine.addEventListener('change', (ev) => {
    if (ev?.detail?.reason === 'volume') return;
    syncPlayingRows(ev);
    syncWaveHeroUI();
    if (!engine.loading && creditQueue.size) void fillCredits();
  });
  engine.addEventListener('pause', () => {
    syncWaveHeroUI();
    syncDetailPlayButton();
  });
  let waveRevision = 0;
  function pruneWave(matches) {
    waveRevision++;
    state.waveLoading = false;
    if (engine.context !== 'wave' || !engine.current) return;
    const pending = engine.queue.slice(engine.index + 1).filter((t) => !matches(t));
    engine.replaceAhead([engine.current, ...pending]);
    void maybeRefillWave();
  }

  async function dislikeTrack(track) {
    if (!track?.id) return;
    try {
      await api('/api/music/dislikes', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ kind: 'track', track }),
      });
      pruneWave((t) => t.id === track.id);
      await refreshMusicLibrary();
      state.homeFeeds.clear();
      onToast?.(`«${track.title}» больше не будет предлагаться`);
      if (engine.current?.id === track.id && engine.context === 'wave') engine.next(true, false);
      if (homeRoot && !homeRoot.hidden) void renderHomePage();
    } catch (err) {
      onToast?.(err.message || 'Не удалось сохранить отзыв');
    }
  }

  async function dislikeArtist(artist) {
    const aid = Number(artist?.artist_id ?? artist?.id ?? 0);
    if (!aid) return;
    try {
      await api('/api/music/dislikes', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ kind: 'artist', artist: { id: aid, name: artist.name || '' } }),
      });
      state.waveSessionSkippedArtists.add(aid);
      pruneWave((t) => Number(t.artist_id) === aid || t.contributors?.some((a) => Number(a.id) === aid));
      await refreshMusicLibrary();
      state.homeFeeds.clear();
      onToast?.(`Исполнитель «${artist.name || ''}» исключён из рекомендаций`);
      if (homeRoot && !homeRoot.hidden) void renderHomePage();
    } catch (err) {
      onToast?.(err.message || 'Не удалось сохранить отзыв');
    }
  }

  async function openTasteArtistsPicker(onUpdated) {
    await openArtistPicker({
      api,
      onSaved: async (artists) => {
        state.library.tasteArtists = artists || [];
        await refreshMusicLibrary();
        state.homeFeeds.clear();
        state.homeMixKey = '';
        syncWaveHeroUI();
        if (homeRoot && !homeRoot.hidden) void renderHomePage({ forceRefresh: true });
        if (state.detail?.kind === 'artist') renderDetail();
        onUpdated?.(state.library.tasteArtists);
      },
      onToast,
    });
  }

  function buildWaveUrl({ exclude = [], seedArtistId = 0, seedPlaylistId = '' } = {}) {
    const qs = new URLSearchParams();
    qs.set('character', state.waveCharacter || 'balance');
    qs.set('mood', state.waveMood || 'any');
    qs.set('language', state.waveLanguage || 'any');
    try {
      const rawSrc = (localStorage.getItem('wave-sources') || '').trim();
      if (rawSrc) {
        let enabled = [];
        if (rawSrc.startsWith('{')) {
          const parsed = JSON.parse(rawSrc);
          const hadLegacy = Object.prototype.hasOwnProperty.call(parsed, 'playlists');
          const hadYandex = Object.prototype.hasOwnProperty.call(parsed, 'yandex');
          enabled = ['yandex', 'ytmusic'].filter((k) =>
            k === 'yandex' && hadLegacy && !hadYandex ? true : parsed[k] !== false,
          );
        } else {
          const tokens = rawSrc
            .split(',')
            .map((s) => s.trim().toLowerCase())
            .filter(Boolean);
          const hadLegacy = tokens.includes('playlists');
          const hadYandex = tokens.includes('yandex');
          enabled = tokens.filter((k) => ['yandex', 'ytmusic'].includes(k));
          if (hadLegacy && !hadYandex) enabled.unshift('yandex');
        }
        if (enabled.length) qs.set('sources', [...new Set(enabled)].join(','));
      }
    } catch {}
    if (state.waveSessionId) qs.set('session', state.waveSessionId);
    if (exclude.length) qs.set('exclude', exclude.join(','));
    if (state.waveSessionLikedArtists.size) {
      qs.set('session_liked', [...state.waveSessionLikedArtists].slice(-12).join(','));
    }
    if (state.waveSessionSkippedArtists.size) {
      qs.set('session_skipped', [...state.waveSessionSkippedArtists].slice(-12).join(','));
    }
    if (seedArtistId > 0) qs.set('seed_artist', String(seedArtistId));
    if (seedPlaylistId) qs.set('seed_playlist', String(seedPlaylistId));
    return `/api/catalog/wave?${qs.toString()}`;
  }

  async function startPersonalWave(opts = {}) {
    // Support legacy string call startPersonalWave('chill') cleanly
    if (typeof opts === 'string') {
      if (opts === 'chill') {
        state.waveCharacter = 'balance';
        state.waveMood = 'calm';
      } else if (opts === 'energy') {
        state.waveCharacter = 'balance';
        state.waveMood = 'energetic';
      } else if (opts === 'discovery') {
        state.waveCharacter = 'discovery';
        state.waveMood = 'any';
      } else if (opts === 'familiar') {
        state.waveCharacter = 'familiar';
        state.waveMood = 'any';
      } else if (opts === 'mix') {
        state.waveCharacter = 'balance';
        state.waveMood = 'any';
      }
      saveWaveSettings();
      opts = {};
    }
    if (state.offlineMode) {
      const localPool = [...getAllFavoriteTracks(), ...getMergedAllTracks()].filter(isTrackOffline);
      if (!localPool.length) {
        onToast?.('Офлайн-режим: нет локально доступных треков для волны.');
        return;
      }
      for (let i = localPool.length - 1; i > 0; i--) {
        const j = Math.floor(Math.random() * (i + 1));
        [localPool[i], localPool[j]] = [localPool[j], localPool[i]];
      }
      onPlayTrack?.(localPool[0], localPool, { context: 'wave-offline' });
      syncWaveHeroUI();
      return;
    }
    const revision = ++waveRevision;
    const startingSequence = engine.sequence;
    const startingMode = state.mode;
    state.waveLoading = true;
    state.waveSessionId = `w${Date.now().toString(36)}`;
    state.waveSeedPlaylistId = String(opts?.seedPlaylistId || '');
    state.waveSeedPlaylistTitle = String(opts?.seedPlaylistTitle || '');
    state.waveSeedArtistId = Number(opts?.seedArtistId || 0);
    state.waveSeedArtistName = String(opts?.seedArtistName || '');
    state.waveSessionLikedArtists.clear();
    state.waveSessionSkippedArtists.clear();
    syncWaveHeroUI();
    try {
      const exclude = [
        ...(engine.current?.id ? [engine.current.id] : []),
        ...state.library.history.filter((t) => ['played', 'completed'].includes(t.outcome))
          .slice(0, 30).map((t) => t.id),
      ];
      const data = await api(
        buildWaveUrl({
          exclude: [...new Set(exclude)].slice(0, 35),
          seedArtistId: state.waveSeedArtistId,
          seedPlaylistId: state.waveSeedPlaylistId,
        }),
      );
      if (revision !== waveRevision || state.offlineMode || startingMode !== state.mode ||
          startingSequence !== engine.sequence) return;
      const tracks = data?.tracks || [];
      if (!tracks.length) {
        onToast?.('Не удалось подобрать треки для волны. Попробуйте изменить настройки.');
        return;
      }
      state.waveBasisArtists = Array.isArray(data.basis_artists) ? data.basis_artists : [];
      state.wavePersonalized = Boolean(data.personalized);
      registerTracks(tracks);
      onPlayTrack?.(tracks[0], tracks, { context: 'wave' });
    } catch (err) {
      if (revision === waveRevision) onToast?.(err.message || 'Не удалось запустить Мою волну');
    } finally {
      if (revision === waveRevision) state.waveLoading = false;
      syncWaveHeroUI();
    }
  }

  function changeWaveFilters() {
    if (engine.context !== 'wave' || !engine.current || state.offlineMode) {
      void startPersonalWave();
      return;
    }
    // Preserve the audible track, the wave seed and any hand-picked insertions.
    waveRevision++;
    state.waveLoading = false;
    engine.resetWaveRecommendations();
    void maybeRefillWave(true);
  }

  let waveRefilling;
  const waveKey = () => JSON.stringify([waveRevision, state.mode, state.waveSessionId, state.waveMood,
    state.waveCharacter, state.waveLanguage, state.waveSeedArtistId, state.waveSeedPlaylistId]);
  async function maybeRefillWave(filterChanged = false) {
    const key = waveKey();
    if (waveRefilling === key || state.waveLoading || engine.context !== 'wave' || state.offlineMode) return;
    const remaining = engine.queue.length - 1 - engine.index;
    if (!filterChanged && remaining > 8) return;
    waveRefilling = key;
    try {
      const exclude = engine.queue.slice(Math.max(0, engine.index - 40)).map((t) => t.id);
      const data = await api(
        buildWaveUrl({
          exclude,
          seedArtistId: state.waveSeedArtistId,
          seedPlaylistId: state.waveSeedPlaylistId,
        }),
      );
      if (engine.context === 'wave' && !state.offlineMode && key === waveKey() && data?.tracks?.length) {
        registerTracks(data.tracks);
        engine.appendWaveTracks(data.tracks);
      } else if (filterChanged && key === waveKey() && engine.context === 'wave') {
        onToast?.('Нет подходящих треков. Попробуйте изменить настройки волны.');
      }
    } catch {
      if (filterChanged && key === waveKey()) onToast?.('Не удалось обновить волну.');
    } finally {
      if (waveRefilling === key) waveRefilling = undefined;
    }
  }

  let recordedSequence = -1;
  let activeRun;
  engine.addEventListener('playing', () => {
    syncWaveHeroUI();
    syncDetailPlayButton();
    void maybeRefillWave();
    if (recordedSequence === engine.sequence) return;
    recordedSequence = engine.sequence;
    if (engine.isRestoredSession) {
      engine.isRestoredSession = false;
      return;
    }
    const cur = engine.current;
    if (cur && !historyPaused()) {
      const run = {
        runId: engine.runId, track: cur, context: cur.manualQueueEntry ? 'manual' : engine.context || 'manual',
        mood: state.waveMood || 'any',
        sessionId: engine.context === 'wave' && !cur.manualQueueEntry ? state.waveSessionId : '',
      };
      const mode = state.mode;
      const started = api('/api/music/history', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          ...run, outcome: 'started',
        }),
      });
      activeRun = { run, mode, started };
      void started.then(() => { if (mode === state.mode) return refreshMusicLibrary(); }).catch(() => {});
    }
  });
  engine.addEventListener('reaction', (ev) => {
    const d = ev.detail;
    if (!d?.run_id || !activeRun || historyPaused()) return;
    const { run, started, mode } = activeRun;
    if (run.runId !== d.run_id || run.track.id !== d.track_id || mode !== state.mode) return;
    activeRun = undefined;
    void started.then(() => {
      if (historyPaused() || state.mode !== mode) return;
      return api('/api/music/history', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          ...run, updateOutcome: true, outcome: d.action,
          durationPlayedSec: Number(d.listened_sec || 0),
          trackDurationSec: Number(run.track.duration_sec || 0),
          completionRatio: Number(d.listen_ratio || 0),
        }),
      });
    }).catch(() => {});
  });

  function openExternalImport() {
    openExternalImportModal({
      api,
      onImported: async () => {
        await refreshMusicLibrary();
      },
      onOpenPlaylist: (id) => openPlaylist(id),
      onShowFavorites: () => onShowPage?.('favorites'),
      onToast,
    });
  }

  return {
    state,
    refreshMusicLibrary,
    openExternalImport,
    mountHomePage,
    mountFavoritesPage,
    renderHomePage,
    renderFavoritesPage,
    mountCatalogSearch,
    mountDetailRoot,
    mountListenerLibrary,
    openArtist,
    openAlbum,
    openPlaylist,
    openCatalogPlaylist,
    promptNewPlaylist,
    openSourceSwitcher,
    toggleLike,
    dislikeTrack,
    dislikeArtist,
    startPersonalWave,
    openTasteArtistsPicker,
    isTrackLiked,
    isSaved,
    toggleSaved,
    togglePlaylistTrack,
    createPlaylistWithTrack,
    prepareTracks,
    renderListenerLibrary,
    syncRowLikes,
    syncRowPlaylists,
    syncPlayingRows,
    getDetailSnapshot,
    restoreDetailSnapshot,
    getPlaylists: () => state.library.playlists,
    setLibraryTab(tab) {
      state.libraryTab = tab;
      renderListenerLibrary();
    },
  };
}
