import './preferences.js';
import { mountWindowControls } from './window-controls.js';
import { installWorkspace } from './workspace.js';
import { installLiquidMotion } from './motion.js';
import { createIcon } from './icons.js';
import { MusicPlayer } from './ym-player-engine.js';
import { serializePlayback, parsePlayback } from './playback-session.js';
import { createYaMusicPlayerUI } from './ym-player-ui.js';
import { mountFloatingSidebar } from './ym-sidebar.js';
import { mountJellySlider } from './ym-jelly-slider.js';
import { mountPillGroups, syncTabPill } from './ym-tab-pill.js';
import { createMusicPlatformController, jobToMusicTrack } from './music-views.js';
import { mountAccountWidget } from './account-widget.js';
import { toast } from './notifications.js';
import {
  HOTKEY_ACTIONS,
  DEFAULT_HOTKEYS,
  loadHotkeys,
  saveHotkeys,
  eventToBinding,
  formatBinding,
  findHotkeyConflict,
  isReservedBinding,
  matchHotkeyAction,
} from './hotkeys.js';

const $ = (s) => document.querySelector(s);

mountWindowControls($('.titlebar'));
document.body.dataset.mode = 'listener';
document.querySelectorAll('dialog').forEach((d) => d.setAttribute('closedby', 'any'));

const audio = $('#audio');
let ready = false;
let jobs = [];
let jobsTag = '';
let activePage = 'home';
let refreshTimer;
let healthChecking = false;

const terminal = (j) => ['done', 'error', 'canceled'].includes(j.status);

async function api(url, options) {
  const headers = new Headers(options?.headers);
  if (!headers.has('X-YouMP3-Mode')) headers.set('X-YouMP3-Mode', 'listener');
  const res = await fetch(url, { ...options, headers });
  const data = await res.json();
  if (!res.ok) {
    const e = new Error(data.error || 'Ошибка запроса');
    e.data = data;
    throw e;
  }
  return data;
}

function report(error) {
  toast(error?.message || String(error || 'Произошла ошибка'));
}

async function openOriginal(item) {
  if (!item?.url) return;
  if (window.desktop?.openSource) await window.desktop.openSource(item.url);
  else window.open(item.url, '_blank', 'noopener');
}

const stateRead = (key, fallback) => {
  try {
    return JSON.parse(localStorage.getItem(key)) ?? fallback;
  } catch {
    return fallback;
  }
};

function setPageVisibility(name) {
  activePage = name;
  if ($('#home-page')) $('#home-page').hidden = name !== 'home';
  if ($('#favorites-page')) $('#favorites-page').hidden = name !== 'favorites';
  if ($('#library-page')) $('#library-page').hidden = name !== 'library';
  if ($('#settings-page')) $('#settings-page').hidden = name !== 'settings';
  if ($('#discover-page')) $('#discover-page').hidden = name !== 'discover';
  if ($('#detail-page')) $('#detail-page').hidden = name !== 'detail';
  document.body.dataset.page = name;
  for (const item of document.querySelectorAll('.sidebar-playlist-item')) {
    item.classList.toggle('active', name === 'detail' &&
      item.dataset.playlistId === musicPlatform?.state.activePlaylistId);
  }
  for (const b of document.querySelectorAll('button[data-page]')) {
    b.classList.toggle('active', b.dataset.page === name);
  }
}

async function loadSettings() {
  const s = await api('/api/settings');
  const meta = $('#metadata-setting');
  const cover = $('#cover-setting');
  const folder = $('#folder-path');
  const chooseBtn = $('#choose-folder');
  if (meta) meta.checked = Boolean(s.metadata);
  if (cover) cover.checked = Boolean(s.cover);
  if (folder) {
    folder.textContent = s.folder || 'Папка не выбрана — используйте «Сохранить» у трека.';
  }
  if (chooseBtn) {
    chooseBtn.disabled = !window.desktop;
    if (!window.desktop) chooseBtn.textContent = 'Выбор папки доступен в EXE';
  }
}

let saveFeedback;
let savesPending = 0;
for (const name of ['metadata', 'cover']) {
  const input = $('#' + name + '-setting');
  if (!input) continue;
  input.onchange = async () => {
    const status = $('#settings-message');
    clearTimeout(saveFeedback);
    savesPending++;
    if (status) status.textContent = 'Сохранение…';
    try {
      await api('/api/settings', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ [name]: input.checked }),
      });
      if (savesPending === 1 && status && status.textContent === 'Сохранение…') {
        status.textContent = '✓ Сохранено';
        saveFeedback = setTimeout(() => {
          if (status) status.textContent = '';
        }, 1800);
      }
    } catch (e) {
      if (status) status.textContent = e.message;
      await loadSettings().catch(() => {});
    } finally {
      savesPending--;
    }
  };
}

$('#choose-folder')?.addEventListener('click', async () => {
  try {
    await window.desktop?.chooseFolder?.();
    await loadSettings();
  } catch (e) {
    const status = $('#settings-message');
    if (status) status.textContent = e.message;
  }
});

function checkHealth() {
  if (healthChecking || ready) return;
  healthChecking = true;
  api('/api/health')
    .then((h) => {
      ready = Boolean(h.ready);
      const engineEl = $('#engine');
      if (engineEl) {
        engineEl.dataset.ready = String(ready);
        engineEl.textContent = ready ? 'Готов к работе' : 'Инструменты недоступны';
      }
    })
    .catch(() => {
      const engineEl = $('#engine');
      if (engineEl) {
        engineEl.dataset.ready = 'false';
        engineEl.textContent = 'Нет подключения';
      }
    })
    .finally(() => {
      healthChecking = false;
    });
}

let musicPlatform = null;
let floatingSidebar = null;
let ymPlayerUI = null;

async function refresh() {
  try {
    const headers = new Headers({ 'X-YouMP3-Mode': 'listener' });
    if (jobsTag) headers.set('If-None-Match', jobsTag);
    const res = await fetch('/api/jobs?compact=1', { headers });
    if (res.status === 304) {
      restorePlayback();
      return jobs;
    }
    if (!res.ok) throw new Error('Не удалось обновить библиотеку');
    const etag = res.headers.get('ETag');
    if (etag) jobsTag = etag;
    const next = await res.json();
    const changed = next !== jobs;
    jobs = Array.isArray(next) ? next : [];
    restorePlayback();
    if (changed && musicPlatform) {
      musicPlatform.renderListenerLibrary();
      musicPlatform.renderFavoritesPage();
    }
  } catch {}
  return jobs;
}

function scheduleRefresh() {
  clearTimeout(refreshTimer);
  const active = jobs.some((j) => !terminal(j) || j.editing);
  refreshTimer = setTimeout(
    async () => {
      if (!document.hidden) await refresh();
      scheduleRefresh();
    },
    active ? 1500 : 30000,
  );
}

// --- Unified Listener Music Engine & UI ---
const rawVol = localStorage.getItem('volume');
const savedVol = rawVol === null ? 0.8 : Number(rawVol);
const savedCrossfade = Math.max(
  0,
  Math.min(8, Number(localStorage.getItem('music-crossfade')) || 0),
);

const musicEngine = new MusicPlayer({
  audioEl: audio,
  volume: Number.isFinite(savedVol) && savedVol >= 0 && savedVol <= 1 ? savedVol : 0.8,
  crossfade: savedCrossfade,
  onPrefetch: (tracks, native) => musicPlatform?.prepareTracks(tracks, { queue: true, native }),
});

let awaitingSession = true;
let saveTimer;
let lastSave = 0;
window.addEventListener('yoump3-profile-changing', () => {
  awaitingSession = false;
  musicEngine.reset();
  clearTimeout(saveTimer);
  if (navigator.mediaSession) navigator.mediaSession.metadata = null;
});

function savePlayback() {
  clearTimeout(saveTimer);
  if (!musicEngine.current) return;
  lastSave = Date.now();
  const value = serializePlayback(musicEngine);
  if (value) {
    try {
      localStorage.setItem('playback-listener', value);
    } catch {
      toast('Не удалось сохранить очередь на этом устройстве');
    }
  }
}

function restorePlayback() {
  if (!awaitingSession || !jobsTag) return;
  awaitingSession = false;
  if (musicEngine.current) return;
  const saved = parsePlayback(localStorage.getItem('playback-listener'), jobs, jobToMusicTrack);
  if (saved) musicEngine.restoreSession(saved);
}

$('#queue-send').onclick = async () => {
  const body = serializePlayback(musicEngine);
  if (!body) return toast('Выберите трек из обычной очереди');
  try {
    await api('/api/auth/queue', { method: 'POST', body });
    const result = await api('/api/auth/sync', { method: 'POST' });
    toast(result.status === 'synced' && !result.pending ? 'Очередь сохранена в облаке' : 'Очередь ждёт отправки');
  } catch (e) { report(e); }
};
$('#queue-open').onclick = async () => {
  if (musicEngine.current && !musicEngine.isRestoredSession) return toast('Сначала завершите текущую очередь');
  try {
    await api('/api/auth/sync', { method: 'POST' });
    const data = await api('/api/auth/queue', { method: 'POST' });
    const saved = parsePlayback(JSON.stringify(data), jobs, jobToMusicTrack);
    if (!saved) return toast('Нет сохранённой очереди');
    if (musicEngine.playing || (musicEngine.current && !musicEngine.isRestoredSession)) return;
    if (musicEngine.current && !confirm('Открыть сохранённую очередь вместо предыдущей?')) return;
    musicEngine.restoreSession(saved);
    toast('Очередь открыта на паузе');
  } catch (e) { report(e); }
};

let previousState;
musicEngine.addEventListener('change', (ev) => {
  if (ev?.detail?.reason === 'volume') return;
  const { queue, index, shuffle, repeat, playing } = musicEngine;
  if (
    previousState?.queue === queue &&
    previousState.index === index &&
    previousState.shuffle === shuffle &&
    previousState.repeat === repeat &&
    previousState.playing === playing
  )
    return;
  previousState = { queue, index, shuffle, repeat, playing };
  clearTimeout(saveTimer);
  if (musicEngine.current) saveTimer = setTimeout(savePlayback, 350);
});
musicEngine.addEventListener('resume-position', () => {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(savePlayback, 350);
});
musicEngine.addEventListener('timeupdate', () => {
  if (musicEngine.playing && Date.now() - lastSave > 15000) savePlayback();
});

musicEngine.isDownloaded = (id) =>
  jobs.some((j) => j.id === id && j.status === 'done' && !j.deletedAt && !j.missing);

let savedVolume = localStorage.getItem('volume');
let volumeSaveTimer = 0;
musicEngine.addEventListener('change', () => {
  const volume = String(musicEngine.volume);
  if (volume === savedVolume) return;
  savedVolume = volume;
  clearTimeout(volumeSaveTimer);
  volumeSaveTimer = setTimeout(() => {
    localStorage.setItem('volume', volume);
  }, 180);
});
musicEngine.addEventListener('playererror', (ev) => {
  if (ev.detail) toast(String(ev.detail));
});
musicEngine.addEventListener('trackunavailable', (ev) => {
  const detail = ev.detail;
  if (!detail || detail.recovered) return;
  if (detail.autoSkipped && detail.message) toast(detail.message);
});
musicEngine.addEventListener('playbacknotice', (ev) => {
  if (ev.detail) toast(String(ev.detail));
});

function downloadOptions() {
  return { mode: 'listener', format: 'mp3', quality: '320' };
}

async function downloadCatalogTrack(track, { silent = false, options = downloadOptions() } = {}) {
  if (!track || track.source === 'local') return { duplicate: true };
  const { format, quality } = options;
  try {
    const result = await api('/api/music/download/' + encodeURIComponent(track.id), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-YouMP3-Mode': 'listener' },
      body: JSON.stringify({ track, format, quality }),
    });
    if (!result.id) throw Error('Сервер не подтвердил загрузку');
    if (!silent) {
      toast(
        result.duplicate
          ? 'Трек уже скачан или стоит в очереди'
          : 'Трек добавлен в очередь загрузки',
      );
      await refresh();
    }
    return result;
  } catch (e) {
    const error = e.message || 'Не удалось добавить в очередь';
    if (!silent) toast(error);
    return { error };
  }
}

// --- History Navigation (Mouse Side Buttons + Alt+Left/Right) ---
const navHistory = [];
let navIndex = -1;
let navRestoring = false;

function currentNavEntry(name) {
  return {
    page: name,
    detail: name === 'detail' ? musicPlatform?.getDetailSnapshot?.() || null : null,
    scroll: 0,
  };
}

function sameNavEntry(a, b) {
  if (!a || !b || a.page !== b.page) return false;
  if (a.page !== 'detail') return true;
  return a.detail?.kind === b.detail?.kind && String(a.detail?.id) === String(b.detail?.id);
}

function recordNavEntry(name) {
  if (navRestoring) return;
  if (navIndex >= 0 && navHistory[navIndex]) {
    navHistory[navIndex].scroll = $('#workspace')?.scrollTop || 0;
  }
  const entry = currentNavEntry(name);
  if (navIndex >= 0 && sameNavEntry(navHistory[navIndex], entry)) {
    navHistory[navIndex].detail = entry.detail;
    return;
  }
  navHistory.splice(navIndex + 1);
  navHistory.push(entry);
  if (navHistory.length > 60) navHistory.shift();
  navIndex = navHistory.length - 1;
}

function navigateHistory(delta) {
  if (document.querySelector('dialog[open]')) return false;
  const nextIdx = navIndex + delta;
  if (nextIdx < 0 || nextIdx >= navHistory.length) return false;
  if (navIndex >= 0 && navHistory[navIndex]) {
    navHistory[navIndex].scroll = $('#workspace')?.scrollTop || 0;
    if (navHistory[navIndex].page === 'detail') {
      navHistory[navIndex].detail =
        musicPlatform?.getDetailSnapshot?.() || navHistory[navIndex].detail;
    }
  }
  navIndex = nextIdx;
  const target = navHistory[navIndex];
  navRestoring = true;
  try {
    if (target.page === 'detail' && target.detail) {
      musicPlatform?.restoreDetailSnapshot?.(target.detail);
      page('detail');
    } else {
      page(target.page);
    }
    requestAnimationFrame(() => {
      if ($('#workspace')) $('#workspace').scrollTop = target.scroll || 0;
    });
  } finally {
    navRestoring = false;
  }
  return true;
}

const suppressSideMouse = (e) => {
  if (e.button === 3 || e.button === 4) {
    e.preventDefault();
    e.stopPropagation();
  }
};
window.addEventListener('mousedown', suppressSideMouse, true);
window.addEventListener('auxclick', suppressSideMouse, true);
window.addEventListener(
  'mouseup',
  (e) => {
    if (e.button === 3) {
      e.preventDefault();
      e.stopPropagation();
      navigateHistory(-1);
    } else if (e.button === 4) {
      e.preventDefault();
      e.stopPropagation();
      navigateHistory(1);
    }
  },
  true,
);
window.addEventListener(
  'keydown',
  (e) => {
    if (e.defaultPrevented || !e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const t = e.target instanceof Element ? e.target : null;
    if (t?.closest('input,textarea,select,[contenteditable]')) return;
    if (e.key === 'ArrowLeft') {
      if (navigateHistory(-1)) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    } else if (e.key === 'ArrowRight') {
      if (navigateHistory(1)) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    }
  },
  true,
);

const scrolls = stateRead('page-scrolls', {});
let pageInitialized = false;
let workspace = null;

function page(name) {
  if (pageInitialized && $('#workspace')) scrolls[activePage] = $('#workspace').scrollTop;
  pageInitialized = true;
  setPageVisibility(name);
  if ($('#workspace')) $('#workspace').scrollTop = name === 'detail' && !navRestoring ? 0 : scrolls[name] || 0;
  workspace?.savePreferences();
  localStorage.setItem('page-scrolls', JSON.stringify(scrolls));
  recordNavEntry(name);
  if (name === 'home') void musicPlatform?.renderHomePage();
  if (name === 'favorites') {
    musicPlatform?.renderFavoritesPage();
    void musicPlatform?.refreshMusicLibrary();
  }
  if (name === 'library') {
    if (musicPlatform?.state.libraryTab === 'favorites') musicPlatform.setLibraryTab('tracks');
    void musicPlatform?.refreshMusicLibrary();
  }
  if (name === 'settings') {
    void refreshCacheStats();
    void workspace?.updateUpdates();
  }
  requestAnimationFrame(() => {
    document.querySelectorAll('.tab-pill-group').forEach((g) => syncTabPill(g));
  });
}

for (const b of document.querySelectorAll('.sidebar button[data-page]')) {
  b.onclick = () => page(b.dataset.page);
}

// --- Customizable Hotkeys ---
let hotkeysMap = loadHotkeys();
let recordingHotkeyAction = '';

function openQuickSearchAction() {
  if (typeof window.yoump3QuickSearch === 'function') {
    window.yoump3QuickSearch();
    return;
  }
  page('discover');
  const input = $('#catalog-search-input');
  input?.focus();
  input?.select();
}

function handlePlayerKey(event, step, opts = {}) {
  if (recordingHotkeyAction) return false;
  const target = event.target instanceof Element ? event.target : null;
  const editing =
    opts.editing ?? Boolean(target?.matches('input,textarea,select') || target?.isContentEditable);
  const hasModifier = event.ctrlKey || event.metaKey || event.altKey;
  const matched = matchHotkeyAction(event, hotkeysMap);

  if (matched === 'quickSearch' && (!editing || hasModifier) && !opts.inFullPlayer) {
    if (!event.repeat) openQuickSearchAction();
    return true;
  }
  if (editing) return false;

  const runAction = (actionId) => {
    if (actionId === 'quickSearch') {
      if (opts.inFullPlayer) ymPlayerUI?.collapseFullPlayer();
      if (!event.repeat) openQuickSearchAction();
      return true;
    }
    if (actionId === 'toggleFullscreen') {
      if (!musicEngine.current) return false;
      if (!event.repeat) {
        if ($('#ym-full-player')?.open) ymPlayerUI.collapseFullPlayer();
        else ymPlayerUI.openFullPlayer(true);
      }
      return true;
    }
    if (!musicEngine.current) return false;
    switch (actionId) {
      case 'playPause':
        if (event.code === 'Space' && target?.closest('button,summary,a,[role=button]'))
          return false;
        if (!event.repeat) musicEngine.toggle();
        return true;
      case 'seekForward':
        musicEngine.seek(musicEngine.seekPosition + (Number(step) || 5));
        return true;
      case 'seekBack':
        musicEngine.seek(musicEngine.seekPosition - (Number(step) || 5));
        return true;
      case 'nextTrack':
        if (!event.repeat) musicEngine.next();
        return true;
      case 'prevTrack':
        if (!event.repeat) musicEngine.previous(false);
        return true;
      case 'volumeUp':
        musicEngine.setVolume(Math.round((musicEngine.volume + 0.05) * 100) / 100);
        return true;
      case 'volumeDown':
        musicEngine.setVolume(Math.round((musicEngine.volume - 0.05) * 100) / 100);
        return true;
      case 'mute':
        if (!event.repeat) $('#ym-player-bar .mute-button')?.click();
        return true;
      default:
        return false;
    }
  };

  if (matched) return runAction(matched);

  if (!hasModifier && musicEngine.current) {
    if (event.shiftKey && (event.code === 'ArrowRight' || event.code === 'ArrowLeft')) {
      const dir = event.code === 'ArrowLeft' ? -1 : 1;
      musicEngine.seek(musicEngine.seekPosition + dir * 15);
      return true;
    }
    if (!event.shiftKey && event.code === 'KeyK') {
      if (!event.repeat) musicEngine.toggle();
      return true;
    }
  }
  return false;
}

// --- Workspace, Music Platform, Player UI ---
workspace = installWorkspace({
  api,
  toast,
  report,
  audio,
  pageName: () => activePage,
  openCatalog: () => page('discover'),
  handlePlayerKey: (event, step, opts) => handlePlayerKey(event, step, opts),
  pausePlayback: () => musicEngine.pause(),
  refresh,
});
workspace.updateUpdates();

musicPlatform = createMusicPlatformController({
  api,
  engine: musicEngine,
  getLocalJobs: () => jobs,
  onPlayTrack: (track, queue, opts) => {
    musicEngine.play(track, queue && queue.length ? queue : [track], opts);
  },
  onOpenPlaylistMenu: (trigger, track) => ymPlayerUI?.openPlaylistMenu(trigger, track),
  onOpenSongActions: (trigger, track) => ymPlayerUI?.openSongActions(trigger, track),
  onDownloadTrack: downloadCatalogTrack,
  getDownloadOptions: downloadOptions,
  onRefreshLocal: async () => {
    await refresh();
    ymPlayerUI?.updateLikes();
  },
  onLikesChanged: () => {
    ymPlayerUI?.updateLikes();
    renderTasteArtistsSettings();
  },
  onLyricsOffsetsSynced: (offsets) => ymPlayerUI?.syncLyricsOffsets(offsets),
  onToast: toast,
  onSidebarPlaylistsChanged: (playlists, activeId) => {
    floatingSidebar?.renderPlaylists(playlists, activePage === 'detail' ? activeId : '');
  },
  onShowPage: (name) => page(name),
  onNavigateBack: () => navigateHistory(-1),
  onOpenOriginal: async (track) => {
    if (!track?.source_url) return;
    try {
      await openOriginal({ url: track.source_url });
    } catch (e) {
      toast(e?.message || 'Не удалось открыть ссылку');
    }
  },
});

ymPlayerUI = createYaMusicPlayerUI({
  barEl: $('#ym-player-bar'),
  dialogEl: $('#ym-full-player'),
  hostEl: document.body,
  engine: musicEngine,
  callbacks: {
    isLiked: (track) => musicPlatform.isTrackLiked(track),
    isSaved: (track) => musicPlatform.isSaved(track),
    onToggleSaved: (track) => musicPlatform.toggleSaved(track),
    onToggleLike: async (track) => {
      await musicPlatform.toggleLike(track);
      ymPlayerUI.updateLikes();
    },
    getPlaylists: () => musicPlatform.getPlaylists(),
    onTogglePlaylistTrack: (playlistId, track) =>
      musicPlatform.togglePlaylistTrack(playlistId, track),
    onCreatePlaylistWithTrack: (title, track) =>
      musicPlatform.createPlaylistWithTrack(title, track),
    onOpenArtist: (artistId) => musicPlatform.openArtist(artistId),
    onOpenAlbum: (albumId) => musicPlatform.openAlbum(albumId),
    onOpenTrackAlbum: async (track) => {
      if (track?.album_id > 0) {
        void musicPlatform.openAlbum(track.album_id);
        return;
      }
      if (track?.id && /^(?:dz|ym|it|yt|sc):[A-Za-z0-9_-]+$/.test(track.id)) {
        try {
          const full = await api('/api/catalog/track/' + encodeURIComponent(track.id));
          if (full?.album_id > 0) {
            track.album_id = full.album_id;
            track.album = full.album || track.album;
            void musicPlatform.openAlbum(full.album_id);
            return;
          }
        } catch {}
      }
      toast('Альбом недоступен для этого трека');
    },
    onDownloadTrack: (track) => downloadCatalogTrack(track),
    onSwitchSource: (track, anchor) => musicPlatform.openSourceSwitcher(track, anchor),
    onDislikeTrack: (track) => void musicPlatform.dislikeTrack(track),
    onDislikeArtist: (artist) => void musicPlatform.dislikeArtist(artist),
    onOpenOriginal: async (track) => {
      if (!track?.source_url) return;
      try {
        await openOriginal({ url: track.source_url });
      } catch (e) {
        toast(e?.message || 'Не удалось открыть ссылку');
      }
    },
    fetchLyrics: async (track, signal) => {
      const qs = new URLSearchParams({
        title: track.title || '',
        artist: track.artist || '',
        album: track.album || '',
        duration: String(Math.round(track.duration_sec || 0)),
      });
      const res = await fetch(
        `/api/music/lyrics/${encodeURIComponent(track.id)}?${qs.toString()}`,
        { signal, headers: { 'X-YouMP3-Mode': 'listener' } },
      );
      if (!res.ok) throw new Error('Не удалось загрузить текст');
      return res.json();
    },
    fetchGenius: async (track, { signal, force = false } = {}) => {
      const qs = new URLSearchParams({
        title: track.title || '',
        artist: track.artist || '',
        album: track.album || '',
        duration: String(Math.round(track.duration_sec || 0)),
      });
      if (force) qs.set('force', '1');
      const token = (localStorage.getItem('genius-api-token') || '').trim();
      const headers = { 'X-YouMP3-Mode': 'listener' };
      if (token) headers['X-Genius-Token'] = token;
      const res = await fetch(
        `/api/music/genius/${encodeURIComponent(track.id)}?${qs.toString()}`,
        { signal, headers },
      );
      if (!res.ok) throw new Error('Не удалось загрузить Genius');
      let data = await res.json();
      if (
        data?.status === 'needs_webview' &&
        typeof window.desktop?.fetchGenius === 'function' &&
        !signal?.aborted
      ) {
        try {
          const wv = await window.desktop.fetchGenius({
            query: data.search_query || `${track.artist || ''} ${track.title || ''}`.trim(),
            songUrl: data.url || '',
            songId: Number(data.song_id || 0),
            title: track.title || '',
            artist: track.artist || '',
          });
          if (signal?.aborted) return data;
          if (wv && wv.ok) {
            const mergedLines =
              Array.isArray(wv.lines) && wv.lines.length
                ? wv.lines
                : Array.isArray(data.lines)
                  ? data.lines
                  : [];
            const mergedAnnotations = {
              ...(data.annotations && typeof data.annotations === 'object'
                ? data.annotations
                : {}),
              ...(wv.annotations && typeof wv.annotations === 'object' ? wv.annotations : {}),
            };
            const saveRes = await fetch(`/api/music/genius/${encodeURIComponent(track.id)}`, {
              method: 'POST',
              signal,
              headers: {
                'Content-Type': 'application/json',
                'X-YouMP3-Mode': 'listener',
              },
              body: JSON.stringify({
                song_id: wv.song_id || data.song_id || 0,
                title: wv.title || data.title || track.title || '',
                artist: wv.artist || data.artist || track.artist || '',
                url: wv.url || data.url || '',
                about: wv.about || data.about || '',
                lines: mergedLines,
                annotations: mergedAnnotations,
              }),
            });
            if (saveRes.ok) data = await saveRes.json();
          }
        } catch {}
      }
      return data;
    },
    handleHotkey: (event, opts) => {
      const step = Math.max(5, Math.min(30, Number(localStorage.getItem('seek-step')) || 5));
      if (
        handlePlayerKey(event, step, {
          editing: false,
          online: false,
          inFullPlayer: opts?.inFullPlayer,
        })
      ) {
        event.preventDefault();
        event.stopImmediatePropagation();
        return true;
      }
      return false;
    },
    onSaveLyricsOffset: async (track, offsetMs) => {
      if (!track?.id) return;
      try {
        await api(`/api/music/lyrics/${encodeURIComponent(track.id)}`, {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ offset_ms: offsetMs }),
        });
      } catch {}
    },
    onToast: toast,
    getMode: () => 'listener',
  },
});

// Mount floating collapsible sidebar, pages, and account widget
floatingSidebar = mountFloatingSidebar({
  sidebar: document.querySelector('.sidebar'),
  shell: document.querySelector('.app-shell'),
  onOpenPlaylist: (id) => musicPlatform.openPlaylist(id),
  onCreatePlaylist: (anchor) => void musicPlatform.promptNewPlaylist(anchor),
  onDropTrackToPlaylist: (id, track) =>
    void musicPlatform.togglePlaylistTrack(id, track, 'add').catch(report),
});

musicPlatform.mountHomePage($('#home-page'));
musicPlatform.mountFavoritesPage($('#favorites-page'));
musicPlatform.mountCatalogSearch($('#discover-page'), {});
musicPlatform.mountDetailRoot($('#detail-page'));
musicPlatform.mountListenerLibrary($('#listener-library-view'));
mountAccountWidget({
  slot: $('#account-widget-slot'),
  api,
  onToast: toast,
  onSynced: async () => {
    await window.refreshMusicPreferences?.().catch(() => {});
    await musicPlatform.refreshMusicLibrary();
    renderTasteArtistsSettings();
  },
});

// --- Settings: Favorite Artists, Wave Sources, Genius Token, Hotkeys, Crossfade, Cache ---
function renderTasteArtistsSettings(artists = null) {
  const list = Array.isArray(artists) ? artists : musicPlatform.state.library.tasteArtists || [];
  const wrap = $('#taste-artists-preview');
  const hint = $('#taste-artists-hint');
  if (hint) {
    hint.textContent = list.length
      ? `Выбрано ${list.length} исполнителей — они задают основу для «Моей волны» и главной.`
      : 'Выберите артистов, чтобы «Моя волна» и главная точнее попадали в ваш вкус.';
  }
  if (!wrap) return;
  if (!list.length) {
    wrap.innerHTML = '';
    return;
  }
  const escTxt = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  wrap.innerHTML =
    list
      .slice(0, 14)
      .map(
        (a) =>
          `<span class="taste-artist-pill">${a.picture_url ? `<img src="${escTxt(a.picture_url)}" alt="" loading="lazy" referrerpolicy="no-referrer" />` : '<span class="taste-artist-pill-icon"></span>'}<span>${escTxt(a.name)}</span></span>`,
      )
      .join('') +
    (list.length > 14 ? `<span class="taste-artist-pill">+${list.length - 14}</span>` : '');
}

$('#open-taste-artists-btn')?.addEventListener('click', () => {
  void musicPlatform.openTasteArtistsPicker((saved) => renderTasteArtistsSettings(saved));
});
$('#settings-import-external')?.addEventListener('click', () => {
  musicPlatform.openExternalImport();
});

const ALL_CATALOG_SOURCES = ['yandex', 'ytmusic', 'itunes', 'soundcloud'];
function loadCatalogSourcesState() {
  const raw = (localStorage.getItem('catalog-sources') || '').trim();
  const state = { yandex: true, ytmusic: true, itunes: true, soundcloud: true };
  if (!raw) return state;
  try {
    if (raw.startsWith('{')) {
      const parsed = JSON.parse(raw);
      for (const k of ALL_CATALOG_SOURCES) {
        if (typeof parsed[k] === 'boolean') state[k] = parsed[k];
      }
    } else {
      const enabled = new Set(
        raw
          .split(',')
          .map((s) => s.trim().toLowerCase())
          .filter(Boolean),
      );
      if (enabled.size) {
        for (const k of ALL_CATALOG_SOURCES) state[k] = enabled.has(k);
      }
    }
  } catch {}
  if (!ALL_CATALOG_SOURCES.some((k) => state[k])) {
    state.yandex = true;
  }
  return state;
}
const catalogSourcesState = loadCatalogSourcesState();
const updateCatalogSourcesBadge = () => {
  const badge = $('#catalog-sources-count');
  const count = ALL_CATALOG_SOURCES.filter((k) => catalogSourcesState[k]).length;
  if (badge) badge.textContent = `${count} из ${ALL_CATALOG_SOURCES.length}`;
};
updateCatalogSourcesBadge();
for (const input of document.querySelectorAll('input[data-catalog-source]')) {
  const src = input.dataset.catalogSource;
  input.checked = Boolean(catalogSourcesState[src]);
  input.addEventListener('change', async () => {
    const enabledCount = ALL_CATALOG_SOURCES.filter((k) =>
      k === src ? input.checked : catalogSourcesState[k],
    ).length;
    if (enabledCount < 1) {
      input.checked = true;
      toast('Оставьте включённым хотя бы один источник поиска');
      return;
    }
    catalogSourcesState[src] = input.checked;
    updateCatalogSourcesBadge();
    localStorage.setItem('catalog-sources', JSON.stringify(catalogSourcesState));
    try {
      await window.yoump3FlushPreferences?.();
    } catch {}
  });
}

const ALL_WAVE_SOURCES = ['yandex', 'ytmusic'];
function loadWaveSourcesSet() {
  const raw = (localStorage.getItem('wave-sources') || '').trim();
  if (!raw) return new Set(ALL_WAVE_SOURCES);
  const tokens = raw
    .split(',')
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean);
  const hadLegacyPlaylists = tokens.includes('playlists');
  const hadYandex = tokens.includes('yandex');
  const list = tokens.filter((s) => ALL_WAVE_SOURCES.includes(s));
  if (hadLegacyPlaylists && !hadYandex) {
    list.unshift('yandex');
  }
  return new Set(list.length ? list : ALL_WAVE_SOURCES);
}
const activeWaveSources = loadWaveSourcesSet();
const updateWaveSourcesBadge = () => {
  const badge = $('#wave-sources-count');
  if (badge) badge.textContent = `${activeWaveSources.size} из ${ALL_WAVE_SOURCES.length}`;
};
updateWaveSourcesBadge();
for (const input of document.querySelectorAll('input[data-wave-source]')) {
  const src = input.dataset.waveSource;
  input.checked = activeWaveSources.has(src);
  input.addEventListener('change', async () => {
    if (input.checked) {
      activeWaveSources.add(src);
    } else {
      if (activeWaveSources.size <= 1) {
        input.checked = true;
        toast('Оставьте включённым хотя бы один источник рекомендаций');
        return;
      }
      activeWaveSources.delete(src);
    }
    updateWaveSourcesBadge();
    localStorage.setItem('wave-sources', [...activeWaveSources].join(','));
    try {
      await window.yoump3FlushPreferences?.();
    } catch {}
  });
}

window.addEventListener('cloud-tuning', () => {
  activeWaveSources.clear();
  for (const src of loadWaveSourcesSet()) activeWaveSources.add(src);
  for (const el of document.querySelectorAll('input[data-wave-source]'))
    el.checked = activeWaveSources.has(el.dataset.waveSource);
  updateWaveSourcesBadge();
});
if (window.desktop?.windowControl) {
  window.desktop.windowControl('closeBehavior').then((mode) => {
    const select = $('#close-behavior');
    select.value = mode.available && mode.tray ? 'tray' : 'exit';
    select.disabled = !mode.available;
    select.dispatchEvent(new Event('sync-select'));
    $('#close-settings').hidden = false;
    select.onchange = async () => {
      try { await window.desktop.setMinimizeToTray(select.value === 'tray'); }
      catch { select.value = select.value === 'tray' ? 'exit' : 'tray'; select.dispatchEvent(new Event('sync-select')); toast('Не удалось сохранить выбор'); }
    };
  }).catch(() => {});
}
const geniusTokenInput = $('#genius-api-token-input');
const geniusTokenSave = $('#genius-api-token-save');
const updateGeniusBadge = () => {
  const badge = $('#genius-token-badge');
  if (badge) {
    const hasTok = Boolean((localStorage.getItem('genius-api-token') || '').trim());
    badge.textContent = hasTok ? 'Токен задан' : 'Без ключа';
  }
};
if (geniusTokenInput) geniusTokenInput.value = localStorage.getItem('genius-api-token') || '';
updateGeniusBadge();
geniusTokenSave?.addEventListener('click', async () => {
  if (!geniusTokenInput) return;
  const tok = geniusTokenInput.value.trim();
  localStorage.setItem('genius-api-token', tok);
  updateGeniusBadge();
  try {
    await window.yoump3FlushPreferences?.();
    toast(tok ? 'Genius API Token сохранён' : 'Genius API Token очищен');
  } catch {
    toast('Не удалось сохранить Genius API Token');
  }
});

const hotkeysListEl = $('#hotkeys-list');
const hotkeysStatusEl = $('#hotkeys-status');
function renderHotkeysSettings() {
  if (!hotkeysListEl) return;
  hotkeysListEl.innerHTML = '';
  for (const action of HOTKEY_ACTIONS) {
    const row = document.createElement('div');
    row.className = 'hotkey-row';
    const label = document.createElement('span');
    label.className = 'hotkey-row-label';
    label.textContent = action.label;
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'hotkey-capture-btn';
    btn.dataset.hotkeyAction = action.id;
    const isRec = recordingHotkeyAction === action.id;
    btn.classList.toggle('is-recording', isRec);
    btn.textContent = isRec ? 'Нажмите клавишу…' : formatBinding(hotkeysMap[action.id]);
    btn.onclick = () => {
      recordingHotkeyAction = isRec ? '' : action.id;
      if (hotkeysStatusEl) {
        hotkeysStatusEl.textContent = recordingHotkeyAction
          ? `Нажмите новую клавишу для «${action.label}» (Esc — отмена)`
          : '';
      }
      renderHotkeysSettings();
    };
    row.append(label, btn);
    hotkeysListEl.append(row);
  }
}
renderHotkeysSettings();

window.addEventListener(
  'keydown',
  (e) => {
    if (!recordingHotkeyAction) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.key === 'Escape') {
      recordingHotkeyAction = '';
      if (hotkeysStatusEl) hotkeysStatusEl.textContent = '';
      renderHotkeysSettings();
      return;
    }
    const binding = eventToBinding(e);
    if (!binding) return;
    if (isReservedBinding(binding)) {
      if (hotkeysStatusEl) {
        hotkeysStatusEl.textContent = `Комбинация «${formatBinding(binding)}» зарезервирована системой.`;
      }
      return;
    }
    const conflict = findHotkeyConflict(hotkeysMap, recordingHotkeyAction, binding);
    if (conflict) {
      if (hotkeysStatusEl) {
        hotkeysStatusEl.textContent = `Клавиша «${formatBinding(binding)}» уже используется для «${conflict.label}».`;
      }
      return;
    }
    hotkeysMap[recordingHotkeyAction] = binding;
    hotkeysMap = saveHotkeys(hotkeysMap);
    recordingHotkeyAction = '';
    if (hotkeysStatusEl) hotkeysStatusEl.textContent = '';
    renderHotkeysSettings();
    toast('Горячая клавиша сохранена');
    void window.yoump3FlushPreferences?.().catch(() => {});
  },
  true,
);

$('#hotkeys-reset')?.addEventListener('click', () => {
  recordingHotkeyAction = '';
  hotkeysMap = saveHotkeys({ ...DEFAULT_HOTKEYS });
  if (hotkeysStatusEl) hotkeysStatusEl.textContent = '';
  renderHotkeysSettings();
  toast('Горячие клавиши сброшены по умолчанию');
  void window.yoump3FlushPreferences?.().catch(() => {});
});

const cfInput = $('#crossfade-setting');
if (cfInput) {
  cfInput.value = String(savedCrossfade);
  mountJellySlider(cfInput);
  cfInput.addEventListener('input', () => {
    const val = Number(cfInput.value) || 0;
    musicEngine.setCrossfade(val);
    localStorage.setItem('music-crossfade', String(val));
  });
}
mountPillGroups();

async function refreshCacheStats() {
  const info = $('#audio-cache-info');
  if (!info) return;
  try {
    const st = await api('/api/music/cache');
    const mb = ((st.bytes || 0) / 1048576).toLocaleString('ru-RU', { maximumFractionDigits: 1 });
    info.textContent = `Кэш аудио · ${mb} МБ`;
  } catch {
    info.textContent = 'Кэш аудио недоступен';
  }
}

$('#clear-audio-cache')?.addEventListener('click', async () => {
  try {
    await api('/api/music/cache/clear', { method: 'POST' });
    toast('Кэш аудио очищен');
    await refreshCacheStats();
    await musicPlatform.refreshMusicLibrary();
  } catch (e) {
    toast(e.message || 'Не удалось очистить кэш');
  }
});

// Flush preferences cleanly on pagehide
const baseFlush = window.yoump3FlushPreferences;
window.yoump3FlushPreferences = async () => {
  if ($('#workspace')) scrolls[activePage] = $('#workspace').scrollTop;
  localStorage.setItem('page-scrolls', JSON.stringify(scrolls));
  savePlayback();
  workspace?.savePreferences();
  await baseFlush?.();
};
window.addEventListener('yoump3-before-pagehide', () => {
  if ($('#workspace')) scrolls[activePage] = $('#workspace').scrollTop;
  localStorage.setItem('page-scrolls', JSON.stringify(scrolls));
  savePlayback();
});

// Hydrate static icon placeholders
for (const holder of document.querySelectorAll('[data-icon]')) {
  if (!holder.querySelector('svg')) holder.replaceChildren(createIcon(holder.dataset.icon));
}

// Boot
const savedPage = stateRead('workspace-state', {}).page;
const initialPage = ['home', 'discover', 'library', 'favorites', 'settings'].includes(savedPage)
  ? savedPage
  : 'home';
page(initialPage);
installLiquidMotion();
loadSettings().catch(() => {});
checkHealth();
await refresh();
if ($('#workspace')) $('#workspace').scrollTop = scrolls[activePage] || 0;
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) void refresh().finally(scheduleRefresh);
});
scheduleRefresh();
void musicPlatform.refreshMusicLibrary().then(() => renderTasteArtistsSettings());
void refreshCacheStats();
