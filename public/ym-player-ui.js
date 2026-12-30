import { iconMarkup } from './icons.js';
import { isCoverViewerOpen, openCoverViewer } from './cover-viewer.js';
import {
  animateDropdown,
  interfaceMotion,
  springFrames,
  systemReducedMotion,
} from './ym-springs.js';
import { activeLine, parseLrc, retryLyrics } from './ym-lyrics.js';
import {
  animateDeck,
  animateLyricEcho,
  animatePlayerButton,
  scrollToLyric,
  stopLyricsScroll,
} from './ym-player-motion.js';
import { mountCoverParallax } from './ym-cover-parallax.js';
import { mountCoverRipple } from './ym-cover-ripple.js';
import {
  formatTime,
  mountPlayerRanges,
  playerRange,
  showCurrentVolume,
} from './ym-player-range.js';
import {
  artworkSize,
  getTrackArtists,
  getTrackCover,
  getTrackDuration,
  getTrackId,
} from './ym-player-engine.js';

const SPRING_VISCOUS = springFrames(260, 28, 620);

// Save only the two visible layers. Controls, lyric views and queues stay interactive.
function captureMix(root, expanded) {
  const art = expanded ? '.expanded-cover-art' : '.player-art';
  const name = expanded ? '.expanded-metadata' : '.player-track-name';
  const cover = root.querySelector(art)?.firstElementChild?.cloneNode(true);
  const title = root.querySelector(name)?.cloneNode(true);
  const fill = root.querySelector('[data-seek]')?.style.getPropertyValue('--range-fill');
  if (!cover || !title) return;
  return (durationMs) => {
    const stage = root.querySelector(art);
    const incoming = stage?.firstElementChild;
    const metadata = root.querySelector(name);
    if (!incoming || !metadata) return;
    const duration = Math.min(620, durationMs);
    for (const layer of [cover, title]) {
      layer.inert = true;
      layer.setAttribute('aria-hidden', 'true');
      layer.classList.add('mix-outgoing');
    }
    stage.append(cover);
    if (!expanded) {
      title.style.left = metadata.offsetLeft + 'px';
      title.style.width = metadata.offsetWidth + 'px';
    }
    metadata.after(title);
    const animate = (target, frames, remove = false) => {
      const animation = target.animate(frames, { duration });
      if (remove) animation.onfinish = animation.oncancel = () => target.remove();
    };
    animate(
      cover,
      SPRING_VISCOUS.map((t) => ({
        opacity: 1 - t,
        scale: String(1 + 0.08 * t),
        filter: 'blur(' + 5 * t + 'px)',
      })),
      true,
    );
    animate(
      incoming,
      SPRING_VISCOUS.map((t) => ({
        opacity: t,
        scale: String(0.92 + 0.08 * t),
        filter: 'blur(' + 4 * (1 - t) + 'px)',
      })),
    );
    animate(
      title,
      SPRING_VISCOUS.map((t) => ({
        opacity: 1 - t,
        transform: 'translateY(' + -10 * t + 'px)',
      })),
      true,
    );
    animate(
      metadata,
      SPRING_VISCOUS.map((t) => ({
        opacity: t,
        transform: 'translateY(' + 10 * (1 - t) + 'px)',
      })),
    );
    stage.animate(
      [
        { boxShadow: '0 0 0 transparent' },
        {
          boxShadow: '0 0 18px color-mix(in srgb, var(--cover-color) 60%, transparent)',
          offset: 0.25,
        },
        { boxShadow: '0 0 0 transparent' },
      ],
      { duration: durationMs },
    );
    if (fill)
      for (const input of root.querySelectorAll('[data-seek]')) {
        const reset = input.animate(
          SPRING_VISCOUS.map((t) => ({
            '--range-fill': Math.max(0, parseFloat(fill) * (1 - t)) + '%',
          })),
          { duration },
        );
        input.addEventListener('pointerdown', () => reset.cancel(), { once: true });
      }
  };
}

const LYRICS_OFFSET_KEY = 'ym.lyrics_offset.v1';

function escapeHtml(value) {
  return String(value ?? '').replace(
    /[&<>"']/g,
    (c) =>
      ({
        '&': '&amp;',
        '<': '&lt;',
        '>': '&gt;',
        '"': '&quot;',
        "'": '&#39;',
      })[c],
  );
}

function safeImage(url) {
  if (!url || typeof url !== 'string') return '';
  if (/^\/(?!\/)/.test(url)) return url;
  if (/^data:image\/(jpeg|png|webp);base64,[a-zA-Z0-9+/=]+$/.test(url) && url.length <= 350000)
    return url;
  try {
    const parsed = new URL(url, window.location.origin);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:' ? parsed.href : '';
  } catch {
    return '';
  }
}

function imageMarkup(url, alt = '', cls = '', eager = false) {
  const src = safeImage(cls === 'expanded-cover' ? url : artworkSize(url, 56));
  return src
    ? `<img src="${escapeHtml(src)}" alt="${escapeHtml(alt)}" class="${cls}" loading="${eager ? 'eager' : 'lazy'}" referrerpolicy="no-referrer" />`
    : `<span class="art-placeholder ${cls}">${iconMarkup('disc-3')}</span>`;
}

function actionButton(action, glyph, label, extra = '') {
  return `<button type="button" class="icon-button" data-action="${action}" aria-label="${escapeHtml(label)}" data-tooltip="${escapeHtml(label)}" ${extra}>${iconMarkup(glyph)}</button>`;
}

function emptyMarkup(title, description, glyph = 'mic-2', action = '') {
  return `<div class="empty-state"><span class="empty-icon">${iconMarkup(glyph)}</span><h2>${escapeHtml(title)}</h2><p>${escapeHtml(description)}</p>${action}</div>`;
}

function loadingMarkup() {
  return `<div class="loading-state" role="status"><span class="loader"></span><span>Находим вашу музыку…</span></div>`;
}

function artistLinksMarkup(track, cls = '') {
  const artists = getTrackArtists(track);
  const id = getTrackId(track);
  return `<span class="artist-credits ${cls}" data-credits="${escapeHtml(id)}">${artists
    .map((a) =>
      a.id
        ? `<a href="#/artist/${encodeURIComponent(a.id)}" data-action="artist" data-id="${escapeHtml(a.id)}">${escapeHtml(a.name)}</a>`
        : escapeHtml(a.name),
    )
    .join('<span class="credit-separator">, </span>')}</span>`;
}

function isLocalTrack(track) {
  if (!track) return false;
  return Boolean(
    track.source === 'local' || track.source === 'import' || track.job_id || track.downloaded,
  );
}

function safeSourceUrl(track) {
  const raw = track?.source_url;
  if (!raw || typeof raw !== 'string') return '';
  try {
    const parsed = new URL(raw);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:' ? parsed.href : '';
  } catch {
    return '';
  }
}

function originalLinkLabel(url) {
  try {
    const host = new URL(url).hostname.toLowerCase();
    if (host.includes('music.yandex.')) return 'Открыть в Яндекс Музыке';
    if (host.includes('music.apple.com')) return 'Открыть в Apple Music';
    if (host === 'music.youtube.com') return 'Открыть в YouTube Music';
    if (host.includes('youtube.com') || host === 'youtu.be') return 'Открыть на YouTube';
    if (host.includes('soundcloud.com')) return 'Открыть на SoundCloud';
    if (host.includes('deezer.com')) return 'Открыть на Deezer';
  } catch {}
  return 'Открыть оригинал';
}

function pluralTracksCount(n) {
  const mod100 = n % 100;
  const mod10 = n % 10;
  if (mod100 >= 11 && mod100 <= 14) return `${n} треков`;
  if (mod10 === 1) return `${n} трек`;
  if (mod10 >= 2 && mod10 <= 4) return `${n} трека`;
  return `${n} треков`;
}

function loadOffsetsMap() {
  try {
    const raw = JSON.parse(localStorage.getItem(LYRICS_OFFSET_KEY) || '{}');
    return raw && typeof raw === 'object' ? raw : {};
  } catch {
    return {};
  }
}

function saveOffsetsMap(map) {
  try {
    localStorage.setItem(LYRICS_OFFSET_KEY, JSON.stringify(map));
  } catch {
    /* Ignore storage quota errors. */
  }
}

export function createYaMusicPlayerUI({
  barEl,
  dialogEl,
  hostEl = document.body,
  engine,
  callbacks = {},
}) {
  if (!barEl || !dialogEl || !engine) {
    throw new Error('createYaMusicPlayerUI requires barEl, dialogEl, and engine');
  }

  const uiAbort = new AbortController();
  const { signal } = uiAbort;
  const trackRegistry = new Map();
  const offsetsMap = loadOffsetsMap();

  let lastVolume = engine.volume || 0.8;
  let fullPlayerClosing;
  let lyricsRequest;
  let geniusRequest;
  let lyricLines = [];
  let plainLyricLines = [];
  let activeLyric = -1;
  let followLyrics = true;
  let lyricsReturnTimer = 0;
  let lyricsTab = 'synced'; // 'synced' | 'genius'
  let geniusData = null;
  let geniusTrackKey = '';
  let activeReferentId = '';
  let lyricOffsetMs = 0;
  let renderedQueue;
  let queueLimit = 60;
  let disposeCoverRipple = null;
  let queuePointerDrag = null;
  let suppressQueueClick = 0;
  let queueTrigger;
  let playlistMenuTrigger;
  let playlistMenuTrack;
  let songActionsTrigger;
  let songActionsTrack;
  let playerSwipe;
  let suppressPlayerClick = 0;
  const offsetSaveTimers = new Map();

  const titleSelector = '.player-name-link, .expanded-metadata h1 a';
  const titleAnimations = new WeakMap();

  // Create floating popovers
  const queuePanel = document.createElement('aside');
  queuePanel.id = 'playback-queue';
  queuePanel.className = 'queue-panel';
  queuePanel.setAttribute('popover', 'manual');
  queuePanel.setAttribute('aria-label', 'Очередь воспроизведения');
  hostEl.append(queuePanel);

  const playlistMenu = document.createElement('section');
  playlistMenu.id = 'playlist-menu';
  playlistMenu.className = 'playlist-menu';
  playlistMenu.setAttribute('popover', 'manual');
  playlistMenu.setAttribute('aria-label', 'Трек в плейлистах');
  hostEl.append(playlistMenu);

  const songActions = document.createElement('section');
  songActions.id = 'song-actions';
  songActions.className = 'playlist-menu song-actions';
  songActions.setAttribute('popover', 'manual');
  songActions.setAttribute('aria-label', 'Действия с песней');
  hostEl.append(songActions);

  // Scoped hover/focus tooltips
  const tooltip = document.createElement('span');
  tooltip.className = 'control-tooltip';
  tooltip.setAttribute('popover', 'manual');
  tooltip.setAttribute('aria-hidden', 'true');
  let tooltipTarget;
  let tooltipTimer = 0;

  function hideTooltip() {
    window.clearTimeout(tooltipTimer);
    if (tooltip.matches(':popover-open')) tooltip.hidePopover();
    tooltipTarget = undefined;
  }

  function isPlayerSurface(el) {
    return Boolean(
      el?.closest('.player-bar, .full-player-dialog, .queue-panel, .playlist-menu, .song-actions'),
    );
  }

  function scheduleTooltip(element, delay) {
    hideTooltip();
    tooltipTarget = element;
    tooltipTimer = window.setTimeout(() => {
      if (!element.isConnected || !element.dataset.tooltip || !element.getClientRects().length)
        return;
      (dialogEl.open && dialogEl.contains(element) ? dialogEl : hostEl).append(tooltip);
      tooltip.textContent = element.dataset.tooltip;
      tooltip.showPopover();
      const anchor = element.getBoundingClientRect();
      const { width, height } = tooltip.getBoundingClientRect();
      const left = Math.min(
        window.innerWidth - width - 8,
        anchor.left + (anchor.width - width) / 2,
      );
      const top = anchor.top - height - 7;
      tooltip.style.left = `${Math.max(8, left)}px`;
      tooltip.style.top = `${top >= 8 ? top : anchor.bottom + 7}px`;
    }, delay);
  }

  function registerTrack(track) {
    const id = getTrackId(track);
    if (id) trackRegistry.set(id, track);
    return track;
  }

  function resolveTrack(id) {
    if (!id) return engine.current;
    if (engine.current && getTrackId(engine.current) === id) return engine.current;
    return engine.queue.find((t) => getTrackId(t) === id) || trackRegistry.get(id);
  }

  function toast(message) {
    if (message) callbacks.onToast?.(message);
  }

  function volumeControlMarkup() {
    return `<div class="volume-group">
      <button type="button" class="icon-button mute-button" data-action="mute" aria-label="Выключить звук">${iconMarkup('volume-2')}</button>
      ${playerRange('volume', engine.volume, 1)}
    </div>`;
  }

  function replaceIcon(el, name) {
    if (!el || el.dataset.glyph === name) return;
    el.dataset.glyph = name;
    el.innerHTML = iconMarkup(name);
  }

  function fillRange(el) {
    const max = Number(el.max);
    const fill = max > 0 ? Math.max(0, Math.min(100, (Number(el.value) / max) * 100)) : 0;
    const percent = fill + '%';
    if (el.style.getPropertyValue('--range-fill') !== percent)
      el.style.setProperty('--range-fill', percent);
    const label = el.hasAttribute('data-volume')
      ? Math.round(Number(el.value) * 100) + '%'
      : formatTime(Number(el.value));
    if (el.getAttribute('aria-valuetext') !== label) el.setAttribute('aria-valuetext', label);
  }

  let lastElapsedText = '';
  let lastDurationText = '';
  let lastBufferSig = '';
  let lastSyncedState = null;

  function updateBufferProgress() {
    const buffered = engine.mirroring ? undefined : engine.bufferedRanges || engine.audio.buffered;
    const duration = engine.duration;
    const contiguous = buffered?.length === 1 && buffered.start(0) === 0 && duration > 0;
    const endPct = contiguous ? Math.round((1000 * buffered.end(0)) / duration) / 10 : 0;
    let sig = contiguous
      ? `c:${endPct}`
      : buffered && duration > 0
        ? `m:${buffered.length}:${duration}`
        : 'e';
    // Disjoint ranges can move even while their count stays unchanged.

    const stops = ['var(--ym-range-track) 0%'];
    if (!contiguous && buffered && duration > 0) {
      for (let index = 0; index < buffered.length; index++) {
        const start = Math.min(100, (buffered.start(index) / duration) * 100);
        const end = Math.min(100, (buffered.end(index) / duration) * 100);
        stops.push(
          `var(--ym-range-track) ${start}%, var(--range-buffer) ${start}% ${end}%, var(--ym-range-track) ${end}%`,
        );
      }
    }
    if (!contiguous && buffered?.length) sig += stops.join(',');
    sig += dialogEl.open ? ':open' : ':closed';
    if (sig === lastBufferSig) return;
    lastBufferSig = sig;
    stops.push('var(--ym-range-track) 100%');
    const layer = contiguous
      ? 'linear-gradient(to right, var(--range-buffer) 0 var(--buffer-end), var(--ym-range-track) var(--buffer-end) 100%)'
      : `linear-gradient(to right, ${stops.join(', ')})`;
    const roots = dialogEl.open ? [barEl, dialogEl] : [barEl];
    const endVal = contiguous ? Math.min(100, endPct) + '%' : '0%';
    for (const root of roots) {
      for (const input of root.querySelectorAll('[data-seek]')) {
        if (input.style.getPropertyValue('--buffer-end') !== endVal)
          input.style.setProperty('--buffer-end', endVal);
        if (input.style.getPropertyValue('--range-buffer-background') !== layer) {
          input.style.setProperty('--range-buffer-background', layer);
        }
      }
    }
  }

  function updateLikes() {
    for (const root of [barEl, dialogEl, songActions]) {
      for (const el of root.querySelectorAll('.like-button')) {
        const id = el.dataset.id;
        const track = resolveTrack(id);
        const liked = Boolean(track && callbacks.isLiked?.(track));
        el.classList.toggle('liked', liked);
        el.setAttribute('aria-pressed', String(liked));
        el.setAttribute('aria-label', liked ? 'Убрать из любимого' : 'В любимое');
      }
    }
  }

  function updateQueueButtons() {
    const isOpen = queuePanel.matches(':popover-open');
    for (const root of [barEl, dialogEl]) {
      for (const btn of root.querySelectorAll('[data-action="queue"]')) {
        btn.setAttribute('aria-expanded', String(isOpen));
      }
    }
  }

  let activeVolumeInput = null;
  function updateVolumeControls() {
    const muted = engine.volume === 0;
    const label = muted ? 'Включить звук' : 'Выключить звук';
    for (const root of [barEl, dialogEl]) {
      for (const el of root.querySelectorAll('.mute-button')) {
        el.setAttribute('aria-label', label);
        el.dataset.tooltip = label;
        replaceIcon(el, muted ? 'volume-x' : 'volume-2');
      }
      for (const el of root.querySelectorAll('[data-volume]')) {
        if (el !== activeVolumeInput) el.value = String(engine.volume);
        fillRange(el);
      }
    }
  }

  function updatePlayerControls() {
    const t = engine.current;
    const pending = engine.loading && !engine.paused;
    const glyph = engine.playing || pending ? 'pause' : 'play';

    for (const el of dialogEl.querySelectorAll('[data-playback-label]')) {
      const loading = pending || engine.seekingForPlayback;
      const message = engine.seekingForPlayback
        ? 'Перематываем…'
        : loading
          ? 'Находим аудио…'
          : engine.mode === 'unavailable'
            ? 'Трек недоступен · попробуйте ещё раз'
            : '';
      el.parentElement?.classList.toggle('loading-audio', loading);
      if (el.textContent !== message) el.textContent = message;
    }

    for (const root of [barEl, dialogEl]) {
      for (const el of root.querySelectorAll('.transport-play, [data-mobile-play], .full-play')) {
        replaceIcon(el, glyph);
        el.setAttribute('aria-busy', String(pending));
        el.setAttribute('aria-label', glyph === 'pause' ? 'Пауза' : 'Воспроизвести');
        el.disabled = !t;
      }
      for (const el of root.querySelectorAll('.shuffle-button')) {
        const inWave = Boolean(engine.context);
        el.disabled = inWave;
        el.classList.toggle('active', engine.shuffle && !inWave);
        el.setAttribute('aria-pressed', String(engine.shuffle && !inWave));
        el.dataset.tooltip = inWave ? 'Моя волна сама выбирает порядок треков' : 'Перемешать';
      }
      for (const el of root.querySelectorAll('.repeat-button')) {
        el.classList.toggle('active', engine.repeat !== 'off');
        el.setAttribute('aria-pressed', String(engine.repeat !== 'off'));
        el.setAttribute(
          'aria-label',
          `Повтор: ${engine.repeat === 'one' ? 'одна песня' : engine.repeat === 'all' ? 'вся очередь' : 'выключен'}`,
        );
        replaceIcon(el, engine.repeat === 'one' ? 'repeat-1' : 'repeat');
      }
      updateVolumeControls();
    }

    renderQueue();
    const eq = queuePanel.querySelector('.ym-eq');
    if (eq) eq.classList.toggle('is-paused', !(engine.playing || pending));
    updateLikes();
  }

  function updateProgress() {
    if (dialogEl.open) updateLyrics();
    updateBufferProgress();
    const pos = engine.seekPosition;
    const dur = engine.duration;
    const elapsedText = formatTime(pos);
    const durationText = formatTime(dur);
    const elapsedChanged = elapsedText !== lastElapsedText;
    const durationChanged = durationText !== lastDurationText;
    lastElapsedText = elapsedText;
    lastDurationText = durationText;

    const roots = dialogEl.open ? [barEl, dialogEl] : [barEl];
    for (const root of roots) {
      for (const el of root.querySelectorAll('[data-seek]')) {
        const maxStr = String(dur);
        if (el.max !== maxStr) el.max = maxStr;
        if (!el.matches(':active')) el.value = String(pos);
        fillRange(el);
      }
      if (elapsedChanged) {
        for (const el of root.querySelectorAll('[data-elapsed]')) {
          if (el.textContent !== elapsedText) el.textContent = elapsedText;
        }
      }
      if (durationChanged) {
        for (const el of root.querySelectorAll('[data-duration]')) {
          if (el.textContent !== durationText) el.textContent = durationText;
        }
      }
    }
  }

  function renderPlayer() {
    const t = engine.current;
    if (t) registerTrack(t);
    const id = getTrackId(t);
    const cover = getTrackCover(t);
    const artistsText = t
      ? getTrackArtists(t)
          .map((a) => a.name)
          .join(', ')
      : '';

    barEl.classList.toggle('has-track', Boolean(t));
    barEl.innerHTML = `
      <div class="player-information">
        <button type="button" class="player-art" data-action="expand" ${t ? '' : 'disabled'} aria-label="Открыть плеер">
          ${t ? imageMarkup(cover, '', '', true) : iconMarkup('disc-3')}
        </button>
        <div class="player-track-name">
          ${
            t
              ? `<button type="button" class="player-name-link" data-action="open-current-album" title="${escapeHtml(t.album ? `Открыть альбом «${t.album}»` : 'Открыть альбом')}"><span class="moving-title-text">${escapeHtml(t.title)}</span></button>
               <span class="mobile-track-artist">${escapeHtml(artistsText)}</span>
               ${artistLinksMarkup(t, 'player-artist-link')}`
              : '<strong>С чего начнём?</strong><span>Выберите трек в библиотеке или поиске</span>'
          }
        </div>
        <button type="button" class="icon-button like-button player-like" data-action="like-current" aria-label="В любимое" ${t ? '' : 'disabled'}>${iconMarkup('heart')}</button>
        ${t ? actionButton('add-playlist-menu', 'plus', 'В библиотеку или плейлист', `data-id="${escapeHtml(id)}" aria-expanded="false" aria-controls="playlist-menu" data-player-add`) : ''}
      </div>
      <div class="player-transport">
        <div class="transport-buttons">
          <button type="button" class="icon-button shuffle-button" data-action="shuffle" aria-label="Перемешать" aria-pressed="${engine.shuffle}">${iconMarkup('shuffle')}</button>
          ${actionButton('previous', 'skip-back', 'Предыдущий трек')}
          <button type="button" class="transport-play" data-action="toggle" aria-label="Воспроизвести">${iconMarkup('play')}</button>
          ${actionButton('next', 'skip-forward', 'Следующий трек')}
          <button type="button" class="icon-button repeat-button" data-action="repeat" aria-label="Повтор выключен">${iconMarkup('repeat')}</button>
        </div>
        <div class="player-timeline">
          <span data-elapsed>0:00</span>
          ${playerRange('seek', engine.time, engine.duration, !t)}
          <span data-duration>${formatTime(engine.duration)}</span>
        </div>
      </div>
      <div class="player-end">
        ${volumeControlMarkup()}
        <div class="player-extras">
          ${actionButton('lyrics', 'mic-2', 'Текст песни')}
          ${actionButton('queue', 'list-music', 'Очередь', 'aria-controls="playback-queue" aria-expanded="false"')}
        </div>
      </div>
      <div class="mobile-player-actions">
        <button type="button" class="icon-button" data-action="toggle" aria-label="Воспроизвести" data-mobile-play>${iconMarkup('play')}</button>
      </div>
      <div class="mobile-progress">${playerRange('seek', engine.time, engine.duration, !t)}</div>`;

    lastElapsedText = lastDurationText = lastBufferSig = '';
    mountPlayerRanges(barEl);
    if (playlistMenuTrigger && !playlistMenuTrigger.isConnected) closePlaylistMenu();
    updatePlayerControls();
    updateQueueButtons();
    updateProgress();
  }

  // Queue popover
  function closeQueue(restoreFocus = false) {
    if (!queuePanel.matches(':popover-open')) return;
    queuePanel.hidePopover();
    updateQueueButtons();
    if (restoreFocus) {
      (queueTrigger?.isConnected
        ? queueTrigger
        : barEl.querySelector('[data-action="queue"]')
      )?.focus();
    }
    queueTrigger = undefined;
  }

  function enqueueTrack(track, next) {
    if (!track) return;
    const empty = !engine.current;
    if (!engine.enqueueTrack(track, next)) {
      toast(
        getTrackId(track) === getTrackId(engine.current)
          ? 'Это текущий трек'
          : 'Трек уже в очереди',
      );
      return;
    }
    toast(
      empty
        ? 'Трек готов к воспроизведению'
        : next
          ? 'Далее — ' + track.title
          : 'В конце очереди — ' + track.title,
    );
  }

  function queueTrackMarkup(track, index) {
    const current = index === engine.index;
    const isUnavailable = engine.unavailableIds?.has(getTrackId(track));
    const editable = engine.canEditQueue && !current;
    const isPlaying = engine.playing || (engine.loading && !engine.paused);
    const artist = escapeHtml(
      getTrackArtists(track)
        .map((a) => a.name)
        .join(', '),
    );
    const attrs = `data-index="${index}"`;
    const titleAttr = isUnavailable ? ' title="Недоступен — нажмите, чтобы попробовать снова"' : '';
    const eqOverlay = current
      ? `<span class="ym-eq${isPlaying ? '' : ' is-paused'}" aria-hidden="true"><i></i><i></i><i></i><i></i></span>`
      : '';
    const gripHtml = editable
      ? `<span class="queue-drag-handle" aria-hidden="true" title="Перетащите для изменения порядка"><i></i><i></i><i></i><i></i><i></i><i></i></span>`
      : '';
    return `<div class="queued-row${isUnavailable ? ' is-unavailable' : ''}${editable ? ' is-editable' : ''}" ${editable ? 'data-draggable="true"' : ''} ${attrs}>
      ${gripHtml}
      <button type="button" class="compact-track${current ? ' current' : ''}${isUnavailable ? ' is-unavailable' : ''}" data-action="play-queued" ${attrs}${current ? ' aria-current="true"' : ''}${titleAttr}>
        <span class="compact-track-cover-wrap">${imageMarkup(getTrackCover(track), '', 'compact-track-cover')}${eqOverlay}</span>
        <span class="compact-track-label"><strong>${escapeHtml(track.title)}</strong><small>${isUnavailable ? 'Недоступен · ' : ''}${artist}</small></span>
        <span class="compact-track-duration">${isUnavailable ? iconMarkup('circle-alert') : formatTime(getTrackDuration(track))}</span>
      </button>
      ${
        editable
          ? `<div class="queue-tools">
        ${actionButton('queue-up', 'chevron-down', 'Выше', attrs + (index === engine.index + 1 ? ' disabled' : ''))}
        ${actionButton('queue-down', 'chevron-down', 'Ниже', attrs + (index === engine.queue.length - 1 ? ' disabled' : ''))}
        ${actionButton('queue-remove', 'x', 'Убрать из очереди', attrs)}
      </div>`
          : ''
      }
    </div>`;
  }

  function renderQueue() {
    if (!queuePanel.matches(':popover-open')) return;
    const start = engine.index;
    const count = engine.queue.length - start - 1;
    const list = engine.queue.slice(start + 1, start + 1 + queueLimit);
    const unavailableSig = [...(engine.unavailableIds || [])].join(',');
    if (
      renderedQueue?.items === engine.queue &&
      renderedQueue.index === start &&
      renderedQueue.limit === queueLimit &&
      renderedQueue.unavailableSig === unavailableSig
    )
      return;
    const scrollTop =
      renderedQueue?.index === start ? queuePanel.querySelector('.queue-panel-list')?.scrollTop : 0;
    renderedQueue = { items: engine.queue, index: start, limit: queueLimit, unavailableSig };
    const undo = engine.queueUndo && engine.canEditQueue;
    queuePanel.innerHTML = `<header class="floating-panel-header">
      <h2>Очередь</h2>
      ${undo ? '<button class="queue-link" data-action="queue-undo" type="button">Отменить</button>' : ''}
      ${count && engine.canEditQueue ? '<button class="queue-link" data-action="queue-clear" type="button">Очистить</button>' : ''}
      ${actionButton('close-queue', 'x', 'Закрыть очередь')}</header>
      ${
        engine.current
          ? `<div class="queue-current">${queueTrackMarkup(engine.current, start)}</div>
        <div class="queue-panel-list">
          ${count ? `<h3>Далее · ${count}</h3>` : '<p class="muted">Дальше пока ничего нет. Добавьте трек через меню «Ещё».</p>'}
          ${list.map((track, offset) => queueTrackMarkup(track, start + offset + 1)).join('')}
          ${count > queueLimit ? '<button class="queue-link" type="button" data-action="queue-more">Показать ещё</button>' : ''}
        </div>`
          : '<p class="muted">Включите трек или добавьте его через меню «Ещё».</p>'
      }`;
    if (scrollTop) queuePanel.querySelector('.queue-panel-list').scrollTop = scrollTop;
  }

  function cleanupQueueDrag(resetTransforms = true) {
    if (!queuePointerDrag) return;
    const drag = queuePointerDrag;
    queuePointerDrag = null;
    if (drag.rafId) cancelAnimationFrame(drag.rafId);
    if (drag.captured && queuePanel.hasPointerCapture?.(drag.pointerId)) {
      try {
        queuePanel.releasePointerCapture(drag.pointerId);
      } catch {}
    }
    drag.listEl?.classList.remove('is-reordering');
    if (resetTransforms) {
      for (const r of drag.rows) {
        r.classList.remove('is-dragging', 'is-shifting');
        r.style.transform = '';
        r.style.zIndex = '';
      }
    }
  }

  function updateQueueDragPositions() {
    const drag = queuePointerDrag;
    if (!drag || !drag.active) return;
    const scrollDelta = drag.listEl.scrollTop - drag.startScrollTop;
    const rawDy = drag.clientY - drag.startY + scrollDelta;
    const minDy = -drag.origPos * drag.stepHeight - 6;
    const maxDy = (drag.rows.length - 1 - drag.origPos) * drag.stepHeight + 6;
    const dy = Math.max(minDy, Math.min(maxDy, rawDy));
    drag.row.style.transform = `translate3d(0, ${dy}px, 0) scale(1.02)`;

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
  }

  function queueAutoScrollStep() {
    const drag = queuePointerDrag;
    if (!drag || !drag.active) return;
    const rect = drag.listEl.getBoundingClientRect();
    const edge = 36;
    let delta = 0;
    if (drag.clientY < rect.top + edge) {
      delta = -Math.ceil(((rect.top + edge - drag.clientY) / edge) * 9);
    } else if (drag.clientY > rect.bottom - edge) {
      delta = Math.ceil(((drag.clientY - (rect.bottom - edge)) / edge) * 9);
    }
    if (delta !== 0) {
      const before = drag.listEl.scrollTop;
      drag.listEl.scrollTop += delta;
      if (drag.listEl.scrollTop !== before) {
        updateQueueDragPositions();
      }
      drag.rafId = requestAnimationFrame(queueAutoScrollStep);
    } else {
      drag.rafId = 0;
    }
  }

  queuePanel.addEventListener(
    'pointerdown',
    (event) => {
      if (event.button !== 0 || !event.isPrimary) return;
      if (event.target instanceof Element && event.target.closest('.queue-tools')) return;
      const row =
        event.target instanceof Element
          ? event.target.closest('.queued-row[data-draggable="true"]')
          : null;
      const listEl = row?.closest('.queue-panel-list');
      if (!row || !listEl) return;
      const rows = [...listEl.querySelectorAll('.queued-row[data-draggable="true"]')];
      const origPos = rows.indexOf(row);
      if (origPos < 0 || rows.length < 2) return;
      const firstRect = rows[0].getBoundingClientRect();
      const secondRect = rows[1].getBoundingClientRect();
      const stepHeight = Math.max(
        40,
        Math.round(secondRect.top - firstRect.top) || Math.round(row.offsetHeight),
      );
      queuePointerDrag = {
        pointerId: event.pointerId,
        row,
        listEl,
        rows,
        origPos,
        targetPos: origPos,
        fromIndex: Number(row.dataset.index),
        startY: event.clientY,
        clientY: event.clientY,
        startScrollTop: listEl.scrollTop,
        stepHeight,
        active: false,
        captured: false,
        rafId: 0,
      };
    },
    { signal },
  );

  queuePanel.addEventListener(
    'pointermove',
    (event) => {
      const drag = queuePointerDrag;
      if (!drag || drag.pointerId !== event.pointerId) return;
      drag.clientY = event.clientY;
      if (!drag.active) {
        if (Math.abs(event.clientY - drag.startY) < 6) return;
        drag.active = true;
        suppressQueueClick = performance.now() + 450;
        try {
          queuePanel.setPointerCapture(event.pointerId);
          drag.captured = true;
        } catch {}
        drag.listEl.classList.add('is-reordering');
        drag.row.classList.add('is-dragging');
        for (const r of drag.rows) {
          if (r !== drag.row) r.classList.add('is-shifting');
        }
      }
      event.preventDefault();
      updateQueueDragPositions();
      if (!drag.rafId) {
        const rect = drag.listEl.getBoundingClientRect();
        if (drag.clientY < rect.top + 36 || drag.clientY > rect.bottom - 36) {
          drag.rafId = requestAnimationFrame(queueAutoScrollStep);
        }
      }
    },
    { signal },
  );

  const finishQueueDrag = (event, cancelled = false) => {
    const drag = queuePointerDrag;
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (!drag.active) {
      cleanupQueueDrag(true);
      return;
    }
    suppressQueueClick = performance.now() + 380;
    const { fromIndex, origPos, targetPos, row, stepHeight, rows } = drag;
    const toIndex =
      !cancelled && targetPos !== origPos ? Number(rows[targetPos]?.dataset.index) : fromIndex;
    if (drag.rafId) {
      cancelAnimationFrame(drag.rafId);
      drag.rafId = 0;
    }
    if (drag.captured && queuePanel.hasPointerCapture?.(drag.pointerId)) {
      try {
        queuePanel.releasePointerCapture(drag.pointerId);
      } catch {}
      drag.captured = false;
    }
    const snapY = cancelled ? 0 : (targetPos - origPos) * stepHeight;
    if (interfaceMotion() && row.isConnected) {
      row.classList.add('is-settling');
      row.style.transform = `translate3d(0, ${snapY}px, 0) scale(1)`;
      const snapshot = drag;
      window.setTimeout(() => {
        if (queuePointerDrag === snapshot) cleanupQueueDrag(true);
        else {
          row.classList.remove('is-dragging', 'is-settling');
          row.style.transform = '';
        }
        if (toIndex !== fromIndex && Number.isInteger(toIndex)) {
          engine.moveQueued(fromIndex, toIndex);
        }
      }, 150);
    } else {
      cleanupQueueDrag(true);
      if (toIndex !== fromIndex && Number.isInteger(toIndex)) {
        engine.moveQueued(fromIndex, toIndex);
      }
    }
  };

  queuePanel.addEventListener('pointerup', (event) => finishQueueDrag(event, false), { signal });
  queuePanel.addEventListener('pointercancel', (event) => finishQueueDrag(event, true), { signal });
  queuePanel.addEventListener('lostpointercapture', (event) => finishQueueDrag(event, false), {
    signal,
  });

  function toggleQueue(trigger) {
    if (queuePanel.matches(':popover-open')) {
      closeQueue();
      return;
    }
    closePlaylistMenu();
    closeSongActions();
    hostEl.append(queuePanel);
    queueTrigger = trigger;
    queuePanel.showPopover();
    renderedQueue = undefined;
    queueLimit = 60;
    renderQueue();
    updateQueueButtons();
    queuePanel.querySelector('[data-action="close-queue"]')?.focus({ preventScroll: true });
    queuePanel.dataset.side = 'above';
    animateDropdown(queuePanel, [...queuePanel.querySelectorAll('.queued-row')]);
  }

  // Track popovers positioning
  function positionTrackPopover(panel, trigger, closeFn) {
    if (!panel.matches(':popover-open')) return;
    if (!trigger?.isConnected) {
      closeFn();
      return;
    }
    const anchor = trigger.getBoundingClientRect();
    if (anchor.bottom < 0 || anchor.top > window.innerHeight) {
      closeFn();
      return;
    }
    const above = anchor.top - (dialogEl.open ? 18 : 54);
    const below = window.innerHeight - anchor.bottom - 18;
    const useAbove = above >= Math.min(360, panel.scrollHeight) || above >= below;
    panel.dataset.side = useAbove ? 'above' : 'below';
    panel.style.maxHeight = `${Math.max(72, Math.min(360, useAbove ? above : below))}px`;
    const width = panel.offsetWidth;
    const height = panel.offsetHeight;
    panel.style.left = `${Math.max(10, Math.min(window.innerWidth - width - 10, anchor.right - width))}px`;
    panel.style.top = `${Math.max(10, useAbove ? anchor.top - height - 8 : anchor.bottom + 8)}px`;
  }

  // Playlist menu popover with instant inline create
  function closePlaylistMenu(restoreFocus = false) {
    if (playlistMenu.matches(':popover-open')) playlistMenu.hidePopover();
    playlistMenuTrigger?.setAttribute('aria-expanded', 'false');
    if (restoreFocus) playlistMenuTrigger?.focus({ preventScroll: true });
    playlistMenuTrigger = undefined;
    playlistMenuTrack = undefined;
  }

  function positionPlaylistMenu() {
    positionTrackPopover(playlistMenu, playlistMenuTrigger, closePlaylistMenu);
  }

  function filterPlaylistMenu(input) {
    const query = input.value.trim().toLocaleLowerCase('ru');
    let matches = 0;
    for (const option of playlistMenu.querySelectorAll('[data-playlist]')) {
      const title = option.querySelector('strong')?.textContent ?? '';
      option.hidden = !title.toLocaleLowerCase('ru').includes(query);
      if (!option.hidden) matches++;
    }
    const emptyEl = playlistMenu.querySelector('.playlist-menu-empty');
    if (emptyEl) emptyEl.hidden = matches > 0;
    positionPlaylistMenu();
  }

  function renderPlaylistMenu(track) {
    const targetTrack = track || playlistMenuTrack;
    if (!targetTrack) return;
    registerTrack(targetTrack);
    const id = getTrackId(targetTrack);
    const playlists = Array.isArray(callbacks.getPlaylists?.()) ? callbacks.getPlaylists() : [];
    const search = playlistMenu.querySelector('.playlist-menu-search')?.value ?? '';
    const draftTitle = playlistMenu.querySelector('.playlist-menu-create-input')?.value ?? '';

    const targetCover = getTrackCover(targetTrack);
    const targetArtists = getTrackArtists(targetTrack)
      .map((a) => a.name)
      .join(', ');

    playlistMenu.innerHTML = `
      <header class="floating-panel-header"><h2>Сохранить трек</h2></header>
      <div class="playlist-menu-track-preview">
        ${imageMarkup(targetCover, '', 'compact-track-cover')}
        <span class="compact-track-label"><strong>${escapeHtml(targetTrack.title)}</strong><small>${escapeHtml(targetArtists || 'Неизвестный исполнитель')}</small></span>
      </div>
      ${targetTrack.source !== 'local' ? `<button type="button" class="save-to-library${callbacks.isSaved?.(targetTrack) ? ' is-saved' : ''}" data-action="save-track" data-id="${escapeHtml(id)}">${iconMarkup(callbacks.isSaved?.(targetTrack) ? 'check' : 'library')}${callbacks.isSaved?.(targetTrack) ? 'Сохранено в библиотеке' : 'Сохранить в библиотеку'}</button>` : ''}
      <form class="playlist-menu-create" data-playlist-create-form>
        <input class="text-input playlist-menu-create-input" type="text" maxlength="100" placeholder="Новый плейлист…" aria-label="Новый плейлист" value="${escapeHtml(draftTitle)}"/>
        <button type="submit" class="icon-button" aria-label="Создать плейлист" data-tooltip="Создать и добавить">${iconMarkup('plus')}</button>
      </form>
      ${playlists.length > 5 ? '<input class="text-input playlist-menu-search" type="search" placeholder="Найти плейлист" aria-label="Поиск по плейлистам">' : ''}
      ${
        playlists.length
          ? `<div class="playlist-menu-list">${playlists
              .map((playlist) => {
                const pTracks = Array.isArray(playlist.tracks) ? playlist.tracks : [];
                const added = pTracks.some((item) => getTrackId(item) === id);
                const cover = playlist.cover_url || getTrackCover(pTracks[0]) || '';
                return `<button type="button" class="compact-track${added ? ' in-playlist' : ''}" data-action="${added ? 'remove-from-playlist' : 'add-to-playlist'}"
            data-id="${escapeHtml(id)}" data-playlist="${escapeHtml(playlist.id)}"
            data-tooltip="${added ? 'Убрать из плейлиста' : 'Добавить в плейлист'}"
            aria-label="${added ? 'Убрать из' : 'Добавить в'} «${escapeHtml(playlist.title)}»">
            ${imageMarkup(cover, '', 'compact-track-cover')}
            <span class="compact-track-label"><strong>${escapeHtml(playlist.title)}</strong><small>${pluralTracksCount(pTracks.length)}</small></span>
            ${added ? `<span class="playlist-membership-icon">${iconMarkup('check')}${iconMarkup('x')}</span>` : iconMarkup('plus')}
          </button>`;
              })
              .join('')}</div>
        <p class="muted playlist-menu-empty" hidden>Плейлисты не найдены.</p>`
          : '<p class="muted">Введите название выше, чтобы создать первый плейлист.</p>'
      }`;

    const searchInput = playlistMenu.querySelector('.playlist-menu-search');
    if (searchInput && search) {
      searchInput.value = search;
      filterPlaylistMenu(searchInput);
    }
  }

  function refreshOpenPlaylistMenu(track) {
    if (!playlistMenuTrigger || !playlistMenu.matches(':popover-open')) return;
    const focused = playlistMenu.contains(document.activeElement)
      ? document.activeElement
      : undefined;
    const playlistId = focused?.dataset?.playlist;
    const scroll = playlistMenu.querySelector('.playlist-menu-list')?.scrollTop ?? 0;
    renderPlaylistMenu(track || playlistMenuTrack);
    positionPlaylistMenu();
    const list = playlistMenu.querySelector('.playlist-menu-list');
    if (list) list.scrollTop = scroll;
    const option = [...playlistMenu.querySelectorAll('[data-playlist]')].find(
      (b) => b.dataset.playlist === playlistId,
    );
    (
      option ??
      playlistMenu.querySelector('.playlist-menu-create-input, input, button:not([hidden])')
    )?.focus({ preventScroll: true });
  }

  function openPlaylistMenu(trigger, track) {
    const t = track || engine.current;
    if (!t || !trigger) return;
    const sameTrigger = trigger === playlistMenuTrigger && playlistMenu.matches(':popover-open');
    closePlaylistMenu();
    closeSongActions();
    closeQueue();
    if (sameTrigger) return;
    registerTrack(t);
    (dialogEl.open ? dialogEl : hostEl).append(playlistMenu);
    playlistMenuTrigger = trigger;
    playlistMenuTrack = t;
    playlistMenu.dataset.trackId = getTrackId(t);
    trigger.setAttribute('aria-expanded', 'true');
    renderPlaylistMenu(t);
    playlistMenu.showPopover();
    positionPlaylistMenu();
    playlistMenu
      .querySelector('.playlist-menu-create-input, input, button:not([hidden])')
      ?.focus({ preventScroll: true });
    animateDropdown(playlistMenu, [...playlistMenu.querySelectorAll('.playlist-menu-list button')]);
  }

  // Song actions popover
  function closeSongActions(restoreFocus = false) {
    if (songActions.matches(':popover-open')) songActions.hidePopover();
    songActionsTrigger?.setAttribute('aria-expanded', 'false');
    if (restoreFocus) songActionsTrigger?.focus({ preventScroll: true });
    songActionsTrigger = undefined;
    songActionsTrack = undefined;
  }

  function positionSongActions() {
    positionTrackPopover(songActions, songActionsTrigger, closeSongActions);
  }

  function openSongActions(trigger, track) {
    const t = track || engine.current;
    if (!t || !trigger) return;
    const sameTrigger = trigger === songActionsTrigger && songActions.matches(':popover-open');
    closeSongActions();
    closePlaylistMenu();
    closeQueue();
    if (sameTrigger) return;
    registerTrack(t);
    const id = getTrackId(t);
    const liked = Boolean(callbacks.isLiked?.(t));
    const local = isLocalTrack(t);
    const sourceUrl = safeSourceUrl(t);
    const coverSrc = getTrackCover(t);

    (dialogEl.open ? dialogEl : hostEl).append(songActions);
    songActionsTrigger = trigger;
    songActionsTrack = t;
    songActions.dataset.trackId = id;
    trigger.setAttribute('aria-expanded', 'true');

    const sourceCaption = (() => {
      if (t.source_label) return String(t.source_label);
      switch (String(t.source || '').toLowerCase()) {
        case 'yandex':
          return 'Яндекс Музыка';
        case 'youtube':
        case 'ytmusic':
          return 'YouTube Music';
        case 'soundcloud':
          return 'SoundCloud';
        case 'itunes':
        case 'apple':
          return 'Apple Music';
        case 'local':
          return 'Локальный файл';
        default:
          return '';
      }
    })();
    const artistsCaption = getTrackArtists(t)
      .map((a) => a.name)
      .join(', ');
    const headingSub = [artistsCaption, sourceCaption].filter(Boolean).join(' · ');

    songActions.innerHTML = `
      <header class="song-actions-heading">
        <strong data-tooltip="${escapeHtml(t.title)}">${escapeHtml(t.title)}</strong>
        <small>${escapeHtml(headingSub)}</small>
      </header>
      <div class="action-list">
        <button type="button" class="${liked ? 'liked' : ''}" data-action="like" data-id="${escapeHtml(id)}">${iconMarkup('heart')}${liked ? 'Убрать из любимого' : 'В любимое'}</button>
        ${!local && callbacks.onDislikeTrack ? `<button type="button" data-action="dislike-track" data-id="${escapeHtml(id)}">${iconMarkup('x')}Не нравится</button>` : ''}
        ${!local && t.artist_id > 0 && callbacks.onDislikeArtist ? `<button type="button" data-action="dislike-artist" data-id="${escapeHtml(id)}">${iconMarkup('circle-alert')}Не предлагать артиста</button>` : ''}
        ${
          engine.canEditQueue && getTrackId(engine.current) !== id
            ? `
          <button type="button" data-action="enqueue-next" data-id="${escapeHtml(id)}">${iconMarkup('skip-forward')}Включить следующим</button>
          <button type="button" data-action="enqueue-last" data-id="${escapeHtml(id)}">${iconMarkup('list-music')}Добавить в очередь</button>`
            : ''
        }
        <button type="button" data-action="add-playlist-menu" data-id="${escapeHtml(id)}">${iconMarkup('list-plus')}Добавить в плейлист</button>
        ${t.artist_id && callbacks.onOpenArtist ? `<button type="button" data-action="artist" data-id="${escapeHtml(t.artist_id)}">${iconMarkup('circle-user-round')}К исполнителю</button>` : ''}
        ${t.album_id > 0 && callbacks.onOpenAlbum ? `<button type="button" data-action="album" data-id="${escapeHtml(t.album_id)}">${iconMarkup('disc-3')}К альбому</button>` : ''}
        ${coverSrc ? `<button type="button" data-action="open-cover" data-id="${escapeHtml(id)}">${iconMarkup('image')}Открыть обложку</button>` : ''}
        ${!local && callbacks.onDownloadTrack ? `<button type="button" data-action="download-track" data-id="${escapeHtml(id)}">${iconMarkup('download')}Скачать MP3/FLAC</button>` : ''}
        ${!local && callbacks.onSwitchSource ? `<button type="button" data-action="switch-source" data-id="${escapeHtml(id)}">${iconMarkup('layers')}Сменить источник аудио</button>` : ''}
        ${local && callbacks.onDeleteLocal ? `<button type="button" class="danger-text" data-action="delete-local" data-id="${escapeHtml(id)}">${iconMarkup('trash-2')}Удалить из библиотеки</button>` : ''}
        ${sourceUrl ? `<button type="button" data-action="open-original" data-id="${escapeHtml(id)}">${iconMarkup('arrow-up-right')}${escapeHtml(originalLinkLabel(sourceUrl))}</button>` : ''}
      </div>`;

    songActions.showPopover();
    positionSongActions();
    songActions.querySelector('button')?.focus({ preventScroll: true });
    animateDropdown(songActions, [...songActions.querySelectorAll('.action-list > *')]);
  }

  // Fullscreen Player + Lyrics
  function collapseFullPlayer() {
    if (fullPlayerClosing || !dialogEl.open) return;
    closeSongActions();
    closePlaylistMenu();
    closeQueue();
    if (!interfaceMotion()) {
      dialogEl.close();
      return;
    }
    const slide = dialogEl.animate(
      [{ transform: getComputedStyle(dialogEl).transform }, { transform: 'translateY(100%)' }],
      { duration: 320, easing: 'cubic-bezier(.4,0,.65,1)', fill: 'forwards' },
    );
    fullPlayerClosing = slide;
    void slide.finished
      .then(() => {
        if (fullPlayerClosing !== slide) return;
        fullPlayerClosing = undefined;
        dialogEl.close();
        slide.cancel();
      })
      .catch(() => {
        if (fullPlayerClosing === slide) fullPlayerClosing = undefined;
      });
  }

  function clearLyricsReturnTimer() {
    if (lyricsReturnTimer) {
      window.clearTimeout(lyricsReturnTimer);
      lyricsReturnTimer = 0;
    }
  }

  function updateReturnPill() {
    const pill = dialogEl.querySelector('.lyrics-return-pill');
    if (!pill) return;
    const show =
      dialogEl.open &&
      dialogEl.classList.contains('show-lyrics') &&
      lyricsTab === 'synced' &&
      !followLyrics &&
      lyricLines.length > 0;
    if (pill.hidden === show) pill.hidden = !show;
  }

  function setLyricsFollowing(enabled) {
    followLyrics = enabled;
    const scroll = dialogEl.querySelector('.lyrics-scroll');
    if (enabled) {
      clearLyricsReturnTimer();
    } else if (scroll) {
      stopLyricsScroll(scroll);
    }
    updateReturnPill();
  }

  function onManualLyricsScroll() {
    if (lyricsTab !== 'synced' || !lyricLines.length) return;
    setLyricsFollowing(false);
    clearLyricsReturnTimer();
    lyricsReturnTimer = window.setTimeout(() => {
      lyricsReturnTimer = 0;
      if (
        !dialogEl.open ||
        !dialogEl.classList.contains('show-lyrics') ||
        lyricsTab !== 'synced' ||
        !lyricLines.length
      ) {
        return;
      }
      setLyricsFollowing(true);
      activeLyric = -1;
      updateLyrics(true);
    }, 5000);
  }

  function updateOffsetUI(syncedAvailable) {
    const wrap = dialogEl.querySelector('[data-lyrics-offset-wrap]');
    const label = dialogEl.querySelector('[data-lyrics-offset-label]');
    const dock = dialogEl.querySelector('.lyrics-control-dock');
    if (!wrap || !label) return;
    const shown =
      dialogEl.classList.contains('show-lyrics') && lyricsTab === 'synced' && syncedAvailable;
    if (wrap.hidden === shown) wrap.hidden = !shown;
    dock?.classList.toggle('has-sync', shown);
    const sec = (lyricOffsetMs / 1000).toFixed(1);
    const text = (lyricOffsetMs > 0 ? '+' : '') + sec + 'с';
    if (label.textContent === text && label.dataset.tooltip) return;
    label.textContent = text;
    label.classList.toggle('is-shifted', lyricOffsetMs !== 0);
    label.dataset.tooltip =
      lyricOffsetMs !== 0
        ? `Сдвиг текста: ${lyricOffsetMs > 0 ? '+' : ''}${sec}с · нажмите для сброса`
        : 'Синхронизация текста · сдвигайте, если слова не попадают в ритм';
  }

  function persistTrackOffset(track, offsetMs) {
    const trackKey = getTrackId(track);
    if (!trackKey) return;
    const clamped = Math.max(-15000, Math.min(15000, Math.round(Number(offsetMs) || 0)));
    if (clamped === 0) delete offsetsMap[trackKey];
    else offsetsMap[trackKey] = clamped;
    saveOffsetsMap(offsetsMap);

    const prevTimer = offsetSaveTimers.get(trackKey);
    if (prevTimer) clearTimeout(prevTimer);
    offsetSaveTimers.set(
      trackKey,
      window.setTimeout(() => {
        offsetSaveTimers.delete(trackKey);
        void callbacks.onSaveLyricsOffset?.(track, clamped);
      }, 280),
    );
  }

  function syncLyricsOffsets(remoteOffsets = {}) {
    if (!remoteOffsets || typeof remoteOffsets !== 'object') return;
    let changed = false;
    for (const [trackId, val] of Object.entries(remoteOffsets)) {
      const ms = Math.max(-15000, Math.min(15000, Math.round(Number(val) || 0)));
      const prev = Number(offsetsMap[trackId]) || 0;
      if (ms !== prev) {
        if (ms === 0) delete offsetsMap[trackId];
        else offsetsMap[trackId] = ms;
        changed = true;
      }
    }
    if (changed) saveOffsetsMap(offsetsMap);
    const curId = getTrackId(engine.current);
    if (curId && curId in remoteOffsets) {
      const next = Math.max(-15000, Math.min(15000, Math.round(Number(remoteOffsets[curId]) || 0)));
      if (next !== lyricOffsetMs) {
        lyricOffsetMs = next;
        activeLyric = -1;
        updateLyrics(true);
      }
    }
  }

  function updateLyrics(animate = true) {
    if (!dialogEl.open || !dialogEl.classList.contains('show-lyrics')) return;
    if (lyricsTab !== 'synced') {
      updateOffsetUI(false);
      updateReturnPill();
      return;
    }
    const synchronized = engine.mode === 'full' && lyricLines.length > 0;
    updateOffsetUI(lyricLines.length > 0);
    updateReturnPill();
    if (!lyricLines.length) return;
    if (lastSyncedState !== synchronized) {
      lastSyncedState = synchronized;
      dialogEl.querySelectorAll('.lyric-line').forEach((line) => {
        line.disabled = !synchronized;
      });
    }
    const index = synchronized ? activeLine(lyricLines, engine.seekPosition, lyricOffsetMs) : -1;
    if (index === activeLyric) return;
    const previous = activeLyric;
    activeLyric = index;
    // Normal playback changes only the outgoing, current and next lines.
    const scroll = dialogEl.querySelector('.lyrics-scroll');
    const lines = scroll?.children;
    const adjacent = previous >= 0 && Math.abs(index - previous) === 1;
    const from = adjacent ? Math.min(previous, index) : 0;
    const end = adjacent ? Math.max(previous, index) + 2 : lyricLines.length;
    for (let position = Math.max(0, from); position < end; position++) {
      const line = lines?.[position];
      if (!line?.hasAttribute('data-line')) continue;
      const active = position === index;
      line.classList.toggle('active-line', active);
      line.classList.toggle('past-line', position < index);
      line.classList.toggle('next-line', position === index + 1);
      if (active) line.setAttribute('aria-current', 'true');
      else line.removeAttribute('aria-current');
    }
    const current = lines?.[index];
    if (current && animate && index === previous + 1 && previous >= 0) {
      const departing = lines?.[previous];
      if (departing) animateLyricEcho(departing);
    }
    if (current && scroll && scroll.clientHeight > 0 && followLyrics) {
      scrollToLyric(scroll, current);
    }
  }

  function closeGeniusAnnotation() {
    activeReferentId = '';
    const body = dialogEl.querySelector('.lyrics-panel-body');
    const card = dialogEl.querySelector('.genius-annotation-card');
    if (body) body.classList.remove('has-annotation-open');
    if (card) {
      card.hidden = true;
      card.innerHTML = '';
    }
    dialogEl
      .querySelectorAll('.genius-line.is-selected')
      .forEach((el) => el.classList.remove('is-selected'));
  }

  function renderSanitizedAnnotationBody(ann) {
    const rawHtml = typeof ann?.body_html === 'string' ? ann.body_html.trim() : '';
    const extraImages = Array.isArray(ann?.images) ? ann.images.filter((u) => safeImage(u)) : [];
    if (rawHtml) {
      // Strictly re-sanitize via DOMParser so cached or third-party HTML can never execute scripts
      const doc = new DOMParser().parseFromString(`<div>${rawHtml}</div>`, 'text/html');
      const allowedTags = new Set([
        'P',
        'BR',
        'STRONG',
        'B',
        'EM',
        'I',
        'BLOCKQUOTE',
        'UL',
        'OL',
        'LI',
        'A',
        'FIGURE',
        'IMG',
      ]);
      const seenImg = new Set();
      const sanitizeNode = (node) => {
        if (node.nodeType === 3) return escapeHtml(node.nodeValue || '');
        if (node.nodeType !== 1) return '';
        const tag = node.tagName.toUpperCase();
        const kids = [...node.childNodes].map(sanitizeNode).join('');
        if (!allowedTags.has(tag)) return kids;
        if (tag === 'BR') return '<br />';
        if (tag === 'IMG') {
          const src = safeImage(node.getAttribute('src') || '');
          if (!src) return '';
          seenImg.add(src);
          const alt = escapeHtml(node.getAttribute('alt') || '');
          return `<img src="${escapeHtml(src)}" alt="${alt}" loading="lazy" decoding="async" referrerpolicy="no-referrer" data-action="genius-image-zoom" data-src="${escapeHtml(src)}" />`;
        }
        if (tag === 'FIGURE') {
          return kids.trim() ? `<figure class="genius-ann-media">${kids}</figure>` : '';
        }
        if (tag === 'A') {
          const href = safeImage(node.getAttribute('href') || node.getAttribute('data-url') || '');
          if (!href) return kids;
          const isEmbed = node.classList.contains('genius-ann-embed-link');
          return `<a class="${isEmbed ? 'genius-ann-embed-link' : 'genius-ann-link'}" href="${escapeHtml(href)}" data-action="open-genius-url" data-url="${escapeHtml(href)}" rel="noopener noreferrer">${kids || escapeHtml(href)}</a>`;
        }
        const lower = tag.toLowerCase();
        return kids.trim() ? `<${lower}>${kids}</${lower}>` : '';
      };
      let out = [...(doc.body.firstElementChild?.childNodes || [])].map(sanitizeNode).join('');
      const missingImgs = extraImages.filter((u) => !seenImg.has(u));
      if (missingImgs.length) {
        out += missingImgs
          .map(
            (u) =>
              `<figure class="genius-ann-media"><img src="${escapeHtml(u)}" alt="" loading="lazy" decoding="async" referrerpolicy="no-referrer" data-action="genius-image-zoom" data-src="${escapeHtml(u)}" /></figure>`,
          )
          .join('');
      }
      if (out.trim()) return out;
    }
    const paragraphs = String(ann?.body || '')
      .split(/\n{2,}/)
      .map((p) => p.trim())
      .filter(Boolean)
      .map((p) => `<p>${escapeHtml(p).replace(/\n/g, '<br />')}</p>`)
      .join('');
    const imgsHtml = extraImages
      .map(
        (u) =>
          `<figure class="genius-ann-media"><img src="${escapeHtml(u)}" alt="" loading="lazy" decoding="async" referrerpolicy="no-referrer" data-action="genius-image-zoom" data-src="${escapeHtml(u)}" /></figure>`,
      )
      .join('');
    return (paragraphs || (ann?.body ? `<p>${escapeHtml(ann.body)}</p>` : '')) + imgsHtml;
  }

  function openGeniusImageLightbox(src, triggerEl = null) {
    const clean = safeImage(src);
    if (!clean) return;
    openCoverViewer({
      src: clean,
      title: 'Изображение из Genius',
      subtitle: engine.current ? `${engine.current.title} — ${engine.current.artist}` : '',
      triggerEl,
    });
  }

  function openGeniusAnnotation(referentId) {
    const rid = String(referentId || '');
    if (!rid || rid === activeReferentId) {
      closeGeniusAnnotation();
      return;
    }
    const ann = geniusData?.annotations?.[rid];
    if (!ann || (!ann.body && !ann.body_html && !(ann.images && ann.images.length))) {
      closeGeniusAnnotation();
      return;
    }
    activeReferentId = rid;
    const body = dialogEl.querySelector('.lyrics-panel-body');
    const card = dialogEl.querySelector('.genius-annotation-card');
    if (!body || !card) return;
    dialogEl.querySelectorAll('.genius-line.has-annotation').forEach((el) => {
      el.classList.toggle('is-selected', el.dataset.referentId === rid);
    });
    const contentHtml = renderSanitizedAnnotationBody(ann);
    const votesNum = Number(ann.votes || 0);
    const votesPill =
      votesNum > 0 ? `<span class="genius-annotation-votes">+${votesNum}</span>` : '';
    card.innerHTML = `
      <header class="genius-annotation-header">
        <div class="genius-annotation-meta">
          <span class="genius-annotation-badge${ann.verified ? ' is-verified' : ''}">${iconMarkup(ann.verified ? 'check' : 'sparkles')}${ann.verified ? 'Проверено артистом' : 'Разбор Genius'}</span>
          ${votesPill}
        </div>
        <button type="button" class="icon-button genius-annotation-close" data-action="close-genius-annotation" aria-label="Закрыть аннотацию">${iconMarkup('x')}</button>
      </header>
      <div class="genius-annotation-scroll">
        ${ann.fragment ? `<blockquote class="genius-annotation-quote">${escapeHtml(ann.fragment)}</blockquote>` : ''}
        <div class="genius-annotation-text">${contentHtml}</div>
      </div>`;
    card.hidden = false;
    body.classList.add('has-annotation-open');
  }

  function renderGeniusContent() {
    const container = dialogEl.querySelector('.lyrics-scroll');
    if (!container || !dialogEl.open) return;
    closeGeniusAnnotation();
    const creditEl = dialogEl.querySelector('.lyrics-credit');
    if (creditEl) creditEl.textContent = 'Genius · Текст и аннотации';
    const syncNotice = dialogEl.querySelector('[data-lyrics-sync]');
    if (syncNotice) syncNotice.hidden = true;

    const data = geniusData;
    const lines = Array.isArray(data?.lines) ? data.lines : [];
    const annotations =
      data?.annotations && typeof data.annotations === 'object' ? data.annotations : {};
    const about = String(data?.about || '').trim();
    const songUrl = String(data?.url || '').trim();

    if (!lines.length && !about) {
      const hint =
        data?.status === 'needs_webview'
          ? 'Genius временно ограничил автоматический доступ. Вы можете указать бесплатный Genius API Token в Настройках для мгновенной загрузки.'
          : 'На Genius пока нет страницы или аннотаций для этой композиции.';
      container.innerHTML = emptyMarkup(
        'На Genius не найдено',
        hint,
        'sparkles',
        '<button type="button" class="secondary-button" data-action="retry-genius">Попробовать ещё раз</button>',
      );
      return;
    }

    const linesHtml = lines
      .map((line) => {
        const text = String(line?.text || '').trim();
        if (!text) return '';
        if (line.is_header) {
          return `<div class="genius-section-header">${escapeHtml(text)}</div>`;
        }
        const rid = line.referent_id ? String(line.referent_id) : '';
        const annObj = rid ? annotations[rid] : null;
        const hasAnn = Boolean(
          annObj && (annObj.body || annObj.body_html || (annObj.images && annObj.images.length)),
        );
        if (hasAnn) {
          return `<button type="button" class="genius-line has-annotation" data-action="genius-annotation" data-referent-id="${escapeHtml(rid)}"><span>${escapeHtml(text)}</span></button>`;
        }
        return `<p class="genius-line">${escapeHtml(text)}</p>`;
      })
      .join('');

    const aboutHtml = about
      ? `<aside class="genius-about-card">
          <div class="genius-about-head">
            <span class="genius-about-title">${iconMarkup('sparkles')}О треке</span>
            ${songUrl ? `<button type="button" class="genius-ext-link" data-action="open-genius-url" data-url="${escapeHtml(songUrl)}">Открыть на Genius ${iconMarkup('arrow-up-right')}</button>` : ''}
          </div>
          <div class="genius-about-body">${about
            .split(/\n{2,}/)
            .map((p) => p.trim())
            .filter(Boolean)
            .map((p) => `<p>${escapeHtml(p).replace(/\n/g, '<br />')}</p>`)
            .join('')}</div>
        </aside>`
      : songUrl
        ? `<div class="genius-about-link-only"><button type="button" class="genius-ext-link" data-action="open-genius-url" data-url="${escapeHtml(songUrl)}">Открыть на Genius ${iconMarkup('arrow-up-right')}</button></div>`
        : '';

    const annCount = Object.keys(annotations).length;
    const hintBanner = annCount
      ? `<div class="genius-hint">Нажмите на подсвеченную строку, чтобы открыть разбор (${annCount})</div>`
      : '';

    container.innerHTML = `<div class="genius-lyrics-wrap">${hintBanner}${linesHtml}${aboutHtml}</div>`;
    container.scrollTop = 0;
  }

  async function loadGenius(force = false) {
    const t = engine.current;
    const container = dialogEl.querySelector('.lyrics-scroll');
    if (!t || !container || !dialogEl.open) return;
    const trackKey = getTrackId(t);
    if (
      !force &&
      geniusData &&
      geniusTrackKey === trackKey &&
      geniusData.status !== 'needs_webview'
    ) {
      renderGeniusContent();
      return;
    }
    geniusRequest?.abort();
    const controller = new AbortController();
    geniusRequest = controller;
    closeGeniusAnnotation();
    stopLyricsScroll(container);
    container.innerHTML = loadingMarkup();
    updateOffsetUI(false);
    updateReturnPill();

    try {
      const data = callbacks.fetchGenius
        ? await callbacks.fetchGenius(t, { signal: controller.signal, force })
        : null;
      if (
        controller.signal.aborted ||
        getTrackId(engine.current) !== trackKey ||
        !dialogEl.open ||
        lyricsTab !== 'genius' ||
        !container.isConnected
      ) {
        return;
      }
      geniusTrackKey = trackKey;
      geniusData = data || { status: 'not_found', lines: [], annotations: {}, about: '' };
      renderGeniusContent();
    } catch (error) {
      if (controller.signal.aborted || !container.isConnected || lyricsTab !== 'genius') return;
      container.innerHTML = emptyMarkup(
        'Не удалось загрузить Genius',
        error instanceof Error ? error.message : 'Попробуйте ещё раз.',
        'circle-alert',
        '<button type="button" class="secondary-button" data-action="retry-genius">Попробовать ещё раз</button>',
      );
    }
  }

  function updateLyricsTabButtons() {
    const shown = dialogEl.classList.contains('show-lyrics');
    dialogEl.querySelectorAll('[data-action="lyrics-tab"]').forEach((btn) => {
      const tab = btn.dataset.tab;
      const selected = shown && lyricsTab === tab;
      btn.classList.toggle('selected', selected);
      btn.setAttribute('aria-pressed', String(selected));
    });
    dialogEl.querySelector('.lyrics-control-dock')?.classList.toggle('is-open', shown);
  }

  function selectLyricsTab(tab) {
    const deck = dialogEl.querySelector('.expanded-deck');
    const panel = dialogEl.querySelector('.lyrics-panel');
    if (!deck || !panel) return;
    const currentlyShown = dialogEl.classList.contains('show-lyrics');
    if (currentlyShown && lyricsTab === tab) {
      // Clicking active tab hides the lyrics panel
      const previous = deck.getBoundingClientRect();
      deck.getAnimations().forEach((a) => a.cancel());
      dialogEl.classList.remove('show-lyrics');
      panel.hidden = true;
      closeGeniusAnnotation();
      clearLyricsReturnTimer();
      animateDeck(deck, previous);
      updateLyricsTabButtons();
      updateOffsetUI(false);
      updateReturnPill();
      return;
    }

    const previous = !currentlyShown ? deck.getBoundingClientRect() : null;
    lyricsTab = tab;
    if (!currentlyShown) {
      deck.getAnimations().forEach((a) => a.cancel());
      dialogEl.classList.add('show-lyrics');
      panel.hidden = false;
      animateDeck(deck, previous);
      if (interfaceMotion()) {
        panel.animate(
          [
            { opacity: 0, translate: '0 8px' },
            { opacity: 1, translate: '0 0' },
          ],
          { duration: 280, easing: 'ease-out' },
        );
      }
    }
    updateLyricsTabButtons();
    if (tab === 'genius') {
      clearLyricsReturnTimer();
      updateReturnPill();
      updateOffsetUI(false);
      void loadGenius(false);
    } else {
      closeGeniusAnnotation();
      setLyricsFollowing(true);
      if (lyricLines.length || plainLyricLines.some(Boolean)) {
        renderSyncedLyricsFromState();
      } else {
        void loadLyrics();
      }
    }
  }

  function renderSyncedLyricsFromState() {
    const container = dialogEl.querySelector('.lyrics-scroll');
    if (!container || !dialogEl.open) return;
    const isPlain = plainLyricLines.some(Boolean);
    const syncNotice = dialogEl.querySelector('[data-lyrics-sync]');
    if (syncNotice) syncNotice.hidden = !isPlain;
    const creditEl = dialogEl.querySelector('.lyrics-credit');
    if (creditEl) creditEl.textContent = 'Тексты · LRCLIB';
    if (lyricLines.length) {
      container.innerHTML = lyricLines
        .map(
          (line, i) => `
        <button type="button" class="lyric-line" data-action="seek-lyric" data-time="${line.time}" data-line="${i}" aria-label="${escapeHtml(line.text)}, ${formatTime(line.time)}">
          <span class="lyric-text">${escapeHtml(line.text)}</span>
        </button>`,
        )
        .join('');
    } else if (isPlain) {
      container.innerHTML = `<div class="plain-lyrics">${plainLyricLines.map((line, i) => `<p data-plain-line="${i}">${escapeHtml(line) || '&nbsp;'}</p>`).join('')}</div>`;
    } else {
      container.innerHTML = emptyMarkup(
        'Текст пока не найден',
        'В LRCLIB пока нет текста именно этой версии песни.',
        'mic-2',
      );
    }
    activeLyric = -1;
    lastSyncedState = null;
    updateLyrics(false);
  }

  async function loadLyrics() {
    const t = engine.current;
    const container = dialogEl.querySelector('.lyrics-scroll');
    if (!t || !container || !dialogEl.open) return;
    const trackKey = getTrackId(t);
    lyricOffsetMs = Number(offsetsMap[trackKey]) || 0;
    lyricsRequest?.abort();
    const controller = new AbortController();
    lyricsRequest = controller;
    stopLyricsScroll(container);
    container.innerHTML = loadingMarkup();
    lyricLines = [];
    plainLyricLines = [];
    activeLyric = -1;
    updateOffsetUI(false);

    try {
      const rawData = callbacks.fetchLyrics
        ? await retryLyrics(() => callbacks.fetchLyrics(t, controller.signal), controller.signal)
        : null;
      if (
        controller.signal.aborted ||
        getTrackId(engine.current) !== trackKey ||
        !dialogEl.open ||
        !container.isConnected
      ) {
        return;
      }

      const data =
        typeof rawData === 'string'
          ? { synced_lrc: rawData, plain_lyrics: '', instrumental: false, source: 'LRCLIB' }
          : rawData || {
              synced_lrc: null,
              plain_lyrics: null,
              instrumental: false,
              source: 'LRCLIB',
            };

      const syncedLrc = data.synced_lrc || data.lrc || '';
      const plainText = data.plain_lyrics || data.plain || '';
      if (typeof data.offset_ms === 'number' && Number.isFinite(data.offset_ms)) {
        const remoteMs = Math.max(-15000, Math.min(15000, Math.round(data.offset_ms)));
        if (remoteMs !== 0 || !(trackKey in offsetsMap)) {
          lyricOffsetMs = remoteMs;
          if (remoteMs === 0) delete offsetsMap[trackKey];
          else offsetsMap[trackKey] = remoteMs;
          saveOffsetsMap(offsetsMap);
        } else if (offsetsMap[trackKey]) {
          // Migrate legacy local-only offset to server & account sync
          lyricOffsetMs = Number(offsetsMap[trackKey]) || 0;
          void callbacks.onSaveLyricsOffset?.(t, lyricOffsetMs);
        }
      }
      lastSyncedState = null;
      lyricLines = data.instrumental ? [] : parseLrc(syncedLrc);
      if (!lyricLines.length && !data.instrumental && plainText) {
        plainLyricLines = String(plainText)
          .split(/\r?\n/)
          .map((line) => line.trim());
      }

      const isPlain = plainLyricLines.some(Boolean);
      const syncNotice = dialogEl.querySelector('[data-lyrics-sync]');
      if (syncNotice) syncNotice.hidden = !isPlain;

      const creditEl = dialogEl.querySelector('.lyrics-credit');
      if (creditEl && data.source) {
        creditEl.textContent = data.source.includes('Тексты')
          ? data.source
          : `Тексты · ${data.source}`;
      }

      if (lyricsTab !== 'synced') return;
      if (data.instrumental) {
        container.innerHTML = emptyMarkup(
          'Только музыка',
          'У этой композиции нет слов.',
          'audio-lines',
        );
      } else if (lyricLines.length) {
        container.innerHTML = lyricLines
          .map(
            (line, i) => `
          <button type="button" class="lyric-line" data-action="seek-lyric" data-time="${line.time}" data-line="${i}" aria-label="${escapeHtml(line.text)}, ${formatTime(line.time)}">
            <span class="lyric-text">${escapeHtml(line.text)}</span>
          </button>`,
          )
          .join('');
      } else if (isPlain) {
        container.innerHTML = `<div class="plain-lyrics">${plainLyricLines.map((line, i) => `<p data-plain-line="${i}">${escapeHtml(line) || '&nbsp;'}</p>`).join('')}</div>`;
      } else {
        container.innerHTML = emptyMarkup(
          'Текст пока не найден',
          'В LRCLIB пока нет текста именно этой версии песни.',
          'mic-2',
        );
      }
      updateLyrics();
    } catch (error) {
      if (controller.signal.aborted || !container.isConnected || lyricsTab !== 'synced') return;
      container.innerHTML = emptyMarkup(
        'Не удалось загрузить текст',
        error instanceof Error ? error.message : 'Попробуйте ещё раз.',
        'circle-alert',
        '<button type="button" class="secondary-button" data-action="retry-lyrics">Попробовать ещё раз</button>',
      );
    }
  }

  function openFullPlayer(lyrics = callbacks?.getMode?.() !== 'compact') {
    const t = engine.current;
    if (!t) {
      toast('Сначала выберите песню');
      return;
    }
    if (fullPlayerClosing) return;
    registerTrack(t);
    closeQueue();
    closePlaylistMenu();
    closeSongActions();

    const alreadyOpen = dialogEl.open && dialogEl.classList.contains('full-player-dialog');
    if (dialogEl.open && !alreadyOpen) dialogEl.close();

    const id = getTrackId(t);
    const cover = getTrackCover(t);
    clearLyricsReturnTimer();
    lyricLines = [];
    plainLyricLines = [];
    activeLyric = -1;
    followLyrics = true;
    activeReferentId = '';
    if (geniusTrackKey !== id) {
      geniusData = null;
      geniusTrackKey = '';
    }
    if (!alreadyOpen) lyricsTab = 'synced';
    lyricOffsetMs = Number(offsetsMap[id]) || 0;

    dialogEl.className = `full-player-dialog${lyrics ? ' show-lyrics' : ''}`;
    dialogEl.innerHTML = `
      <div class="expanded-header">
        ${actionButton('collapse-player', 'chevron-down', 'Свернуть плеер', alreadyOpen ? '' : 'autofocus')}
        ${volumeControlMarkup()}
      </div>
      <div class="expanded-player">
        <div class="expanded-deck">
          <div class="expanded-artwork">
            <div class="expanded-cover-frame">
              <div class="expanded-cover-card">
                <div class="expanded-cover-art">${imageMarkup(cover, '', 'expanded-cover', true)}</div>
                ${
                  cover
                    ? `<button type="button" class="expanded-cover-zoom-btn" data-action="open-cover" data-id="${escapeHtml(id)}" aria-label="Открыть обложку на весь экран" data-tooltip="Открыть обложку">${iconMarkup('maximize-2')}</button>`
                    : ''
                }
                <div class="expanded-metadata">
                  <h1>${
                    t.album_id > 0 && callbacks.onOpenAlbum
                      ? `<a href="#/album/${encodeURIComponent(t.album_id)}" data-action="album" data-id="${escapeHtml(t.album_id)}"><span class="moving-title-text">${escapeHtml(t.title)}</span></a>`
                      : `<span class="moving-title-text">${escapeHtml(t.title)}</span>`
                  }</h1>
                  ${artistLinksMarkup(t, 'expanded-artist-link')}
                </div>
              </div>
            </div>
            <div class="expanded-track">
              <div class="expanded-actions">
                <button type="button" class="icon-button like-button" data-action="like-current" aria-label="В любимое">${iconMarkup('heart')}</button>
                ${actionButton('add-playlist-menu', 'plus', 'В библиотеку или плейлист', `data-id="${escapeHtml(id)}" aria-expanded="false" aria-controls="playlist-menu"`)}
                ${actionButton('track-menu', 'ellipsis', 'Действия с песней', `data-id="${escapeHtml(id)}" aria-expanded="false" aria-controls="song-actions"`)}
              </div>
            </div>
          </div>
          <div class="expanded-transport">
            <div class="expanded-timeline">
              <span data-elapsed>${formatTime(engine.seekPosition)}</span>
              ${playerRange('seek', engine.seekPosition, engine.duration)}
              <span data-duration>${formatTime(engine.duration)}</span>
            </div>
            <div class="transport-buttons">
              <button type="button" class="icon-button shuffle-button" data-action="shuffle" aria-label="Перемешать">${iconMarkup('shuffle')}</button>
              ${actionButton('previous', 'skip-back', 'Предыдущий трек')}
              <button type="button" class="full-play" data-action="toggle" aria-label="Воспроизвести">${iconMarkup('play')}</button>
              ${actionButton('next', 'skip-forward', 'Следующий трек')}
              <button type="button" class="icon-button repeat-button" data-action="repeat" aria-label="Повтор">${iconMarkup('repeat')}</button>
            </div>
          </div>
          <div class="lyrics-tabs">
            <div class="lyrics-control-dock${lyrics ? ' is-open' : ''}">
              <button type="button" class="lyrics-toggle-btn${lyrics && lyricsTab === 'synced' ? ' selected' : ''}" data-action="lyrics-tab" data-tab="synced" aria-pressed="${lyrics && lyricsTab === 'synced'}" aria-controls="player-lyrics" data-tooltip="Синхронизированный текст">${iconMarkup('mic-2')}<span>Текст</span></button>
              <button type="button" class="lyrics-toggle-btn${lyrics && lyricsTab === 'genius' ? ' selected' : ''}" data-action="lyrics-tab" data-tab="genius" aria-pressed="${lyrics && lyricsTab === 'genius'}" aria-controls="player-lyrics" data-tooltip="Разбор строк и факты о треке с Genius">${iconMarkup('sparkles')}<span>Genius</span></button>
              <span class="lyrics-sync-offset" data-lyrics-offset-wrap hidden>
                <span class="lyrics-dock-divider" aria-hidden="true"></span>
                <span class="lyrics-sync-icon" data-tooltip="Синхронизация текста с музыкой">${iconMarkup('clock')}</span>
                <button type="button" class="lyrics-offset-step" data-action="lyrics-offset" data-delta="-500" aria-label="Сдвинуть текст раньше на 0.5 секунды" data-tooltip="Текст раньше (−0.5с)">−</button>
                <button type="button" class="lyrics-offset-value" data-action="lyrics-offset-reset" data-lyrics-offset-label aria-label="Сбросить сдвиг синхронизации текста" data-tooltip="Синхронизация текста · нажмите для сброса">0.0с</button>
                <button type="button" class="lyrics-offset-step" data-action="lyrics-offset" data-delta="500" aria-label="Сдвинуть текст позже на 0.5 секунды" data-tooltip="Текст позже (+0.5с)">+</button>
              </span>
            </div>
          </div>
        </div>
        <section id="player-lyrics" class="lyrics-panel" aria-label="Текст песни" ${lyrics ? '' : 'hidden'}>
          <div class="lyrics-panel-body">
            <div class="lyrics-body-split">
              <div class="lyrics-scroll" tabindex="0" aria-label="Строки песни">${loadingMarkup()}</div>
              <aside class="genius-annotation-card" aria-label="Аннотация Genius" hidden></aside>
            </div>
            <button type="button" class="lyrics-return-pill" data-action="follow-lyrics" hidden>${iconMarkup('locate-fixed')}<span>К текущей строке</span></button>
            <div class="lyrics-footer">
              <span class="lyrics-credit">${lyricsTab === 'genius' ? 'Genius · Текст и аннотации' : 'Тексты · LRCLIB'}</span>
              <span class="lyrics-credit" data-lyrics-sync hidden>Текст без синхронизации</span>
            </div>
          </div>
        </section>
      </div>
      <div class="expanded-audio-status">
        <span class="audio-spinner" aria-hidden="true"></span>
        <span role="status" data-playback-label></span>
      </div>`;

    dialogEl.setAttribute('aria-label', 'Полноэкранный плеер');
    if (!alreadyOpen) dialogEl.showModal();
    disposeCoverRipple?.();
    const coverStage = dialogEl.querySelector('.expanded-cover-frame');
    mountCoverParallax(coverStage);
    disposeCoverRipple = mountCoverRipple(coverStage);
    const coverArtEl = dialogEl.querySelector('.expanded-cover-art');
    if (coverArtEl && cover) {
      const openExpandedCover = (ev) => {
        if (ev.target instanceof Element && ev.target.closest('.expanded-metadata, a, button')) {
          return;
        }
        const cur = engine.current;
        const curCover = getTrackCover(cur);
        if (!curCover) return;
        const artistsText = getTrackArtists(cur)
          .map((a) => a.name)
          .join(', ');
        openCoverViewer({
          src: curCover,
          previewSrc: curCover,
          title: cur?.title || 'Обложка',
          subtitle: [artistsText, cur?.album].filter(Boolean).join(' · '),
          triggerEl: dialogEl.querySelector('.expanded-cover-zoom-btn') || coverArtEl,
        });
      };
      coverArtEl.addEventListener('dblclick', openExpandedCover);
      coverArtEl.addEventListener('click', (ev) => {
        // In compact/mobile show-lyrics header, the 44x44 cover thumbnail has no ripple, so single click opens cover.
        if (
          dialogEl.classList.contains('show-lyrics') &&
          window.matchMedia('(max-width: 900px)').matches
        ) {
          openExpandedCover(ev);
        }
      });
    }
    lastElapsedText = lastDurationText = lastBufferSig = '';
    mountPlayerRanges(dialogEl);
    updatePlayerControls();
    updateProgress();
    if (lyricsTab === 'genius') {
      void loadGenius(false);
    } else {
      void loadLyrics();
    }
  }

  // Marquee hover/focus title scrolling (exact port of toggleTitle)
  function toggleTitle(event, enabled) {
    const targetEl = event.target instanceof Element ? event.target : null;
    const link = targetEl?.closest(titleSelector);
    if (!link || !isPlayerSurface(link)) return;
    if (event.relatedTarget instanceof Node && link.contains(event.relatedTarget)) return;
    const text = link.querySelector('.moving-title-text');
    if (!text) return;
    if (!enabled) {
      if (event.type === 'mouseout' && link.matches(':focus-visible')) return;
      if (event.type === 'focusout' && link.matches(':hover')) return;
      titleAnimations.get(link)?.cancel();
      titleAnimations.delete(link);
      link.classList.remove('title-scrolling');
      return;
    }
    if (systemReducedMotion() || !interfaceMotion() || titleAnimations.has(link)) return;
    const range = document.createRange();
    range.selectNodeContents(text);
    const distance = Math.ceil(range.getBoundingClientRect().width - link.clientWidth);
    if (distance < 2) return;
    link.classList.add('title-scrolling');
    const duration = Math.max(1700, distance * 31);
    const animation = text.animate(
      [
        { transform: 'translateX(0)', offset: 0 },
        { transform: 'translateX(0)', offset: 0.12 },
        { transform: `translateX(-${distance}px)`, offset: 0.88 },
        { transform: `translateX(-${distance}px)`, offset: 1 },
      ],
      { duration, direction: 'alternate', iterations: Infinity },
    );
    titleAnimations.set(link, animation);
  }

  function adjustVolume(direction, input) {
    const next = Math.round((engine.volume + direction * 0.05) * 100) / 100;
    engine.setVolume(next);
    if (next > 0) lastVolume = next;
    showCurrentVolume(input);
  }

  function positionTrackMenus() {
    positionPlaylistMenu();
    positionSongActions();
  }

  // Event wiring
  document.addEventListener('mouseover', (event) => toggleTitle(event, true), { signal });
  document.addEventListener('mouseout', (event) => toggleTitle(event, false), { signal });
  document.addEventListener('focusin', (event) => toggleTitle(event, true), { signal });
  document.addEventListener('focusout', (event) => toggleTitle(event, false), { signal });

  document.addEventListener(
    'pointerover',
    (event) => {
      if (event.pointerType === 'touch') return;
      const element =
        event.target instanceof Element
          ? event.target.closest('[data-tooltip]:not([data-tooltip=""])')
          : null;
      if (element && isPlayerSurface(element) && element !== tooltipTarget)
        scheduleTooltip(element, 480);
    },
    { signal },
  );
  document.addEventListener(
    'pointerout',
    (event) => {
      const element =
        event.target instanceof Element ? event.target.closest('[data-tooltip]') : null;
      if (
        tooltipTarget &&
        element === tooltipTarget &&
        !tooltipTarget.contains(event.relatedTarget)
      )
        hideTooltip();
    },
    { signal },
  );
  document.addEventListener(
    'focusin',
    (event) => {
      const element =
        event.target instanceof Element
          ? event.target.closest('[data-tooltip]:not([data-tooltip=""])')
          : null;
      if (element && isPlayerSurface(element) && element.matches(':focus-visible'))
        scheduleTooltip(element, 260);
    },
    { signal },
  );
  document.addEventListener(
    'focusout',
    (event) => {
      const element =
        event.target instanceof Element ? event.target.closest('[data-tooltip]') : null;
      if (tooltipTarget && element === tooltipTarget) hideTooltip();
    },
    { signal },
  );
  document.addEventListener('pointerdown', hideTooltip, { signal });
  document.addEventListener('scroll', hideTooltip, { capture: true, passive: true, signal });
  window.addEventListener('resize', hideTooltip, { signal });

  document.addEventListener(
    'error',
    (event) => {
      const img = event.target;
      if (!(img instanceof HTMLImageElement)) return;
      if (isPlayerSurface(img)) {
        const placeholder = document.createElement('span');
        placeholder.className = 'art-placeholder ' + img.className;
        placeholder.innerHTML = iconMarkup('disc-3');
        img.replaceWith(placeholder);
      }
    },
    { capture: true, signal },
  );

  // Unified click handler scoped to player bar, full player dialog, and our popovers
  document.addEventListener(
    'click',
    async (event) => {
      const clicked = event.target instanceof Element ? event.target : null;
      if (!clicked) return;

      if (
        queuePanel.matches(':popover-open') &&
        !clicked.closest('#playback-queue, [data-action="queue"]') &&
        !queueTrigger?.contains(clicked)
      ) {
        closeQueue();
      }
      if (
        playlistMenu.matches(':popover-open') &&
        !clicked.closest('#playlist-menu, [data-action="add-playlist-menu"]') &&
        !playlistMenuTrigger?.contains(clicked)
      ) {
        closePlaylistMenu();
      }
      if (
        songActions.matches(':popover-open') &&
        !clicked.closest('#song-actions, [data-action="track-menu"]') &&
        !songActionsTrigger?.contains(clicked)
      ) {
        closeSongActions();
      }

      if (!isPlayerSurface(clicked)) return;

      const target = clicked.closest('[data-action]');
      if (!target) {
        if (clicked.closest('#song-actions a')) queueMicrotask(() => closeSongActions(true));
        return;
      }

      const action = target.dataset.action;
      const id = target.dataset.id || '';

      if (
        target.matches(
          '.transport-buttons button, [data-mobile-play], .player-extras button, .expanded-actions button, .mute-button',
        )
      ) {
        const controls = target.closest('.player-bar, .full-player-dialog');
        queueMicrotask(() => {
          const btn = target.isConnected
            ? target
            : controls?.querySelector(`button[data-action="${action}"]`);
          if (btn) animatePlayerButton(btn);
        });
      }

      const fromSongActions = songActions.contains(target);
      const menuAnchor = songActionsTrigger;
      if (fromSongActions) closeSongActions(action !== 'add-playlist-menu');

      if (action === 'toggle') {
        if (engine.current) engine.toggle();
        else toast('Выберите трек в библиотеке или поиске');
      } else if (action === 'next') {
        engine.next();
      } else if (action === 'previous') {
        engine.previous();
      } else if (action === 'shuffle') {
        if (engine.context) {
          toast('Моя волна сама выбирает порядок треков');
        } else {
          engine.toggleShuffle();
          toast(engine.shuffle ? 'Перемешивание включено' : 'Перемешивание выключено');
        }
      } else if (action === 'repeat') {
        engine.toggleRepeat();
        toast(
          engine.repeat === 'one'
            ? 'Повтор трека включён'
            : engine.repeat === 'all'
              ? 'Повтор очереди включён'
              : 'Повтор выключен',
        );
      } else if (action === 'open-current-album') {
        event.stopPropagation();
        const t = engine.current;
        if (!t) return;
        if (t.album_id > 0 && callbacks.onOpenAlbum) {
          if (dialogEl.open) dialogEl.close();
          callbacks.onOpenAlbum(t.album_id);
        } else if (callbacks.onOpenTrackAlbum) {
          if (dialogEl.open) dialogEl.close();
          await callbacks.onOpenTrackAlbum(t);
        } else {
          toast('Альбом недоступен для этого трека');
        }
      } else if (action === 'mute') {
        if (engine.volume > 0) {
          lastVolume = engine.volume;
          engine.setVolume(0);
        } else {
          engine.setVolume(lastVolume || 0.8);
        }
      } else if (action === 'like' || action === 'like-current') {
        const track = action === 'like' ? resolveTrack(id) : engine.current;
        if (track) {
          await callbacks.onToggleLike?.(track);
          updateLikes();
        }
      } else if (action === 'add-playlist-menu') {
        const track = resolveTrack(id);
        if (track) openPlaylistMenu(fromSongActions && menuAnchor ? menuAnchor : target, track);
      } else if (action === 'save-track') {
        const track = playlistMenuTrack;
        closePlaylistMenu(true);
        if (track) await callbacks.onToggleSaved?.(track);
      } else if (action === 'add-to-playlist' || action === 'remove-from-playlist') {
        const track = resolveTrack(id) || playlistMenuTrack;
        const playlistId = target.dataset.playlist;
        if (track && playlistId) {
          await callbacks.onTogglePlaylistTrack?.(playlistId, track);
          refreshOpenPlaylistMenu(track);
        }
      } else if (action === 'track-menu') {
        const track = resolveTrack(id);
        if (track) openSongActions(target, track);
      } else if (action === 'queue') {
        toggleQueue(target);
      } else if (action === 'close-queue') {
        closeQueue(true);
      } else if (action === 'enqueue-next' || action === 'enqueue-last') {
        enqueueTrack(resolveTrack(id), action === 'enqueue-next');
      } else if (action === 'queue-more') {
        const firstNew = engine.index + queueLimit + 1;
        queueLimit += 60;
        renderQueue();
        queuePanel.querySelector(`[data-action="play-queued"][data-index="${firstNew}"]`)?.focus();
      } else if (action === 'queue-clear' || action === 'queue-undo') {
        if (action === 'queue-clear') engine.clearUpcoming();
        else engine.undoQueueEdit();
        queuePanel
          .querySelector('.queue-link, [data-action="close-queue"]')
          ?.focus({ preventScroll: true });
      } else if (['queue-up', 'queue-down', 'queue-remove'].includes(action)) {
        const index = Number(target.dataset.index);
        let to = index;
        if (action === 'queue-remove') {
          engine.removeQueued(index);
          to = Math.min(index, engine.queue.length - 1);
        } else {
          to += action === 'queue-up' ? -1 : 1;
          if (to > engine.index + queueLimit) queueLimit += 60;
          engine.moveQueued(index, to);
        }
        const row = queuePanel.querySelector(`.queued-row[data-index="${to}"]`);
        (
          row?.querySelector(`[data-action="${action}"]:enabled`) ||
          row?.querySelector('.compact-track')
        )?.focus({ preventScroll: true });
        row?.scrollIntoView({ block: 'nearest' });
      } else if (action === 'play-queued') {
        if (performance.now() < suppressQueueClick) return;
        engine.playQueued(Number(target.dataset.index));
      } else if (action === 'expand' || action === 'lyrics') {
        openFullPlayer(true);
      } else if (action === 'collapse-player') {
        collapseFullPlayer();
      } else if (action === 'lyrics-tab') {
        selectLyricsTab(target.dataset.tab || 'synced');
      } else if (action === 'genius-annotation') {
        openGeniusAnnotation(target.dataset.referentId || '');
      } else if (action === 'genius-image-zoom') {
        openGeniusImageLightbox(target.dataset.src || target.getAttribute('src') || '', target);
      } else if (action === 'open-cover') {
        event.stopPropagation();
        const track = resolveTrack(id) || engine.current;
        const cover = getTrackCover(track);
        if (!cover) {
          toast('У этого трека нет обложки');
        } else {
          const artistsText = getTrackArtists(track)
            .map((a) => a.name)
            .join(', ');
          openCoverViewer({
            src: cover,
            previewSrc: cover,
            title: track?.title || 'Обложка',
            subtitle: [artistsText, track?.album].filter(Boolean).join(' · '),
            triggerEl: fromSongActions && menuAnchor ? menuAnchor : target,
          });
        }
      } else if (action === 'close-genius-annotation') {
        closeGeniusAnnotation();
      } else if (action === 'retry-genius') {
        void loadGenius(true);
      } else if (action === 'open-genius-url') {
        event.preventDefault();
        const gUrl = target.dataset.url || target.getAttribute('href') || '';
        if (gUrl) {
          if (window.desktop?.openSource) {
            void window.desktop
              .openSource(gUrl)
              .catch(() => window.open(gUrl, '_blank', 'noopener'));
          } else {
            window.open(gUrl, '_blank', 'noopener');
          }
        }
      } else if (action === 'lyrics-offset') {
        const delta = Number(target.dataset.delta) || 0;
        lyricOffsetMs = Math.max(-15000, Math.min(15000, lyricOffsetMs + delta));
        if (engine.current) persistTrackOffset(engine.current, lyricOffsetMs);
        activeLyric = -1;
        updateLyrics(true);
      } else if (action === 'lyrics-offset-reset') {
        if (lyricOffsetMs === 0) return;
        lyricOffsetMs = 0;
        if (engine.current) persistTrackOffset(engine.current, 0);
        activeLyric = -1;
        updateLyrics(true);
        toast('Синхронизация текста сброшена');
      } else if (action === 'seek-lyric') {
        if (engine.mode === 'full') {
          setLyricsFollowing(true);
          activeLyric = -1;
          const seekTime = Math.max(0, Number(target.dataset.time) - lyricOffsetMs / 1000);
          engine.seek(seekTime);
        }
      } else if (action === 'follow-lyrics') {
        setLyricsFollowing(true);
        activeLyric = -1;
        updateLyrics();
      } else if (action === 'retry-lyrics') {
        void loadLyrics();
      } else if (action === 'artist') {
        event.preventDefault();
        if (dialogEl.open) dialogEl.close();
        callbacks.onOpenArtist?.(id);
      } else if (action === 'album') {
        event.preventDefault();
        if (dialogEl.open) dialogEl.close();
        callbacks.onOpenAlbum?.(id);
      } else if (action === 'download-track') {
        const track = resolveTrack(id);
        if (track) callbacks.onDownloadTrack?.(track);
      } else if (action === 'switch-source') {
        const track = resolveTrack(id);
        if (track) callbacks.onSwitchSource?.(track, menuAnchor);
      } else if (action === 'dislike-track') {
        const track = resolveTrack(id);
        if (track) callbacks.onDislikeTrack?.(track);
      } else if (action === 'dislike-artist') {
        const track = resolveTrack(id);
        if (track && track.artist_id > 0) {
          callbacks.onDislikeArtist?.({ id: track.artist_id, name: track.artist || '' });
        }
      } else if (action === 'delete-local') {
        const track = resolveTrack(id);
        if (track) callbacks.onDeleteLocal?.(track);
      } else if (action === 'open-original') {
        const track = resolveTrack(id);
        if (track) callbacks.onOpenOriginal?.(track);
      }
    },
    { signal },
  );

  // Instant inline playlist creation inside #playlist-menu
  playlistMenu.addEventListener(
    'submit',
    async (event) => {
      const form =
        event.target instanceof Element
          ? event.target.closest('[data-playlist-create-form]')
          : null;
      if (!form) return;
      event.preventDefault();
      const input = form.querySelector('.playlist-menu-create-input');
      const title = String(input?.value || '').trim();
      const track = playlistMenuTrack || resolveTrack(playlistMenu.dataset.trackId);
      if (!title || !track) return;
      const submitBtn = form.querySelector('[type="submit"]');
      if (submitBtn) submitBtn.disabled = true;
      try {
        await callbacks.onCreatePlaylistWithTrack?.(title, track);
        if (input) input.value = '';
        refreshOpenPlaylistMenu(track);
      } finally {
        if (submitBtn?.isConnected) submitBtn.disabled = false;
      }
    },
    { signal },
  );

  playlistMenu.addEventListener(
    'input',
    (event) => {
      const input = event.target;
      if (input instanceof HTMLInputElement && input.matches('.playlist-menu-search')) {
        filterPlaylistMenu(input);
      }
    },
    { signal },
  );

  // Range inputs (seek + volume) inside player bar and full player dialog
  for (const root of [barEl, dialogEl]) {
    root.addEventListener(
      'pointerdown',
      (event) => {
        const input = event.target;
        if (input instanceof HTMLInputElement && input.matches('[data-volume]')) {
          activeVolumeInput = input;
        }
      },
      { signal },
    );
    const clearActiveVolume = () => {
      activeVolumeInput = null;
    };
    root.addEventListener('pointerup', clearActiveVolume, { signal });
    root.addEventListener('pointercancel', clearActiveVolume, { signal });
    root.addEventListener('focusout', clearActiveVolume, { signal });

    root.addEventListener(
      'input',
      (event) => {
        const input = event.target;
        if (!(input instanceof HTMLInputElement)) return;
        if (input.matches('[data-volume]')) {
          const val = Number(input.value);
          engine.setVolume(val);
          if (val > 0) lastVolume = val;
          fillRange(input);
          showCurrentVolume(input);
        } else if (input.matches('[data-seek]')) {
          fillRange(input);
          const pos = Number(input.value);
          if (Number.isFinite(pos)) {
            lastElapsedText = '';
            for (const el of root.querySelectorAll('[data-elapsed]')) {
              el.textContent = formatTime(pos);
            }
          }
        }
      },
      { signal },
    );

    root.addEventListener(
      'change',
      (event) => {
        const input = event.target;
        if (input instanceof HTMLInputElement && input.matches('[data-seek]')) {
          engine.seek(input.valueAsNumber);
        }
      },
      { signal },
    );
  }

  // Click empty area of player bar to expand fullscreen player
  barEl.addEventListener(
    'click',
    (event) => {
      if (performance.now() < suppressPlayerClick) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      const el = event.target instanceof Element ? event.target : null;
      if (!engine.current || el?.closest('button, a, input, .player-range')) return;
      openFullPlayer(true);
    },
    { signal },
  );

  // Mobile swipe left/right on collapsed player bar
  barEl.addEventListener(
    'pointerdown',
    (event) => {
      if (
        !matchMedia('(max-width: 760px)').matches ||
        event.pointerType === 'mouse' ||
        !event.isPrimary ||
        !engine.current
      ) {
        return;
      }
      if (event.target instanceof Element && event.target.closest('.player-range')) return;
      playerSwipe = { id: event.pointerId, x: event.clientX, y: event.clientY };
    },
    { signal },
  );

  window.addEventListener(
    'pointercancel',
    (event) => {
      if (playerSwipe?.id === event.pointerId) playerSwipe = undefined;
    },
    { signal },
  );

  window.addEventListener(
    'pointerup',
    (event) => {
      if (playerSwipe?.id !== event.pointerId) return;
      const dx = event.clientX - playerSwipe.x;
      const dy = event.clientY - playerSwipe.y;
      playerSwipe = undefined;
      if (Math.abs(dx) < 42 || Math.abs(dx) < Math.abs(dy) * 1.35) return;
      suppressPlayerClick = performance.now() + 380;
      if (dx < 0) engine.next();
      else engine.previous(false);
    },
    { signal },
  );

  // Mouse wheel volume support on .volume-group
  document.addEventListener(
    'wheel',
    (event) => {
      const el = event.target instanceof Element ? event.target : null;
      const volumeGroup = el?.closest('.volume-group');
      if (!volumeGroup || !isPlayerSurface(volumeGroup)) return;
      const input = volumeGroup.querySelector('[data-volume]');
      if (event.ctrlKey || !event.deltaY || !input) return;
      event.preventDefault();
      adjustVolume(event.deltaY < 0 ? 1 : -1, input);
    },
    { passive: false, signal },
  );

  // Fullscreen dialog lifecycle & lyrics scroll interruption
  dialogEl.addEventListener(
    'close',
    () => {
      if (!dialogEl.open) {
        lyricsRequest?.abort();
        geniusRequest?.abort();
        clearLyricsReturnTimer();
        disposeCoverRipple?.();
        disposeCoverRipple = null;
        hideTooltip();
        if (dialogEl.contains(songActions)) closeSongActions();
        if (dialogEl.contains(queuePanel)) closeQueue();
        if (dialogEl.contains(playlistMenu)) closePlaylistMenu();
        const scroll = dialogEl.querySelector('.lyrics-scroll');
        if (scroll) stopLyricsScroll(scroll);
      }
    },
    { signal },
  );

  dialogEl.addEventListener(
    'cancel',
    (event) => {
      if (!dialogEl.classList.contains('full-player-dialog')) return;
      event.preventDefault();
      collapseFullPlayer();
    },
    { signal },
  );

  dialogEl.addEventListener(
    'wheel',
    (event) => {
      if (event.target instanceof Element && event.target.closest('.lyrics-scroll'))
        onManualLyricsScroll();
    },
    { passive: true, signal },
  );

  dialogEl.addEventListener(
    'touchmove',
    (event) => {
      if (event.target instanceof Element && event.target.closest('.lyrics-scroll'))
        onManualLyricsScroll();
    },
    { passive: true, signal },
  );

  dialogEl.addEventListener(
    'keydown',
    (event) => {
      if (
        event.target instanceof Element &&
        event.target.closest('.lyrics-scroll') &&
        ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End'].includes(event.key)
      ) {
        onManualLyricsScroll();
        event.stopPropagation();
      }
    },
    { signal },
  );

  // Escape handling for popovers & full player
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key === 'Escape') {
        if (isCoverViewerOpen()) return;
        hideTooltip();
        if (playlistMenu.matches(':popover-open')) {
          event.preventDefault();
          closePlaylistMenu(true);
        } else if (songActions.matches(':popover-open')) {
          event.preventDefault();
          closeSongActions(true);
        } else if (queuePanel.matches(':popover-open')) {
          event.preventDefault();
          closeQueue(true);
        } else if (dialogEl.open && dialogEl.classList.contains('full-player-dialog')) {
          event.preventDefault();
          collapseFullPlayer();
        }
        return;
      }

      // Keyboard playback shortcuts when fullscreen player is open
      if (!dialogEl.open || !dialogEl.classList.contains('full-player-dialog')) return;
      if (callbacks.handleHotkey?.(event, { inFullPlayer: true, dialogEl })) return;
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target instanceof Element ? event.target : null;
      if (target?.closest('input, textarea, select, [contenteditable]')) {
        if (
          target instanceof HTMLInputElement &&
          target.matches('[data-volume]') &&
          (event.key === 'ArrowUp' || event.key === 'ArrowDown')
        ) {
          event.preventDefault();
          adjustVolume(event.key === 'ArrowUp' ? 1 : -1, target);
        }
        return;
      }
      if (
        !target?.closest('button, a') &&
        (event.code === 'Space' || event.key.toLowerCase() === 'k')
      ) {
        event.preventDefault();
        engine.toggle();
      } else if (event.key === 'ArrowRight') {
        event.preventDefault();
        if (!event.repeat) engine.next();
      } else if (event.key === 'ArrowLeft') {
        event.preventDefault();
        if (!event.repeat) engine.previous(false);
      } else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
        const input = dialogEl.querySelector('[data-volume]');
        event.preventDefault();
        adjustVolume(event.key === 'ArrowUp' ? 1 : -1, input);
      }
    },
    { signal },
  );

  dialogEl.addEventListener('scroll', positionTrackMenus, { passive: true, signal });
  window.addEventListener('resize', positionTrackMenus, { signal });

  function updatePlayerCredits() {
    const t = engine.current;
    if (!t) return;
    const artistsText = getTrackArtists(t)
      .map((a) => a.name)
      .join(', ');
    const barMobile = barEl.querySelector('.mobile-track-artist');
    if (barMobile) barMobile.textContent = artistsText;
    const barCredits = barEl.querySelector('.player-artist-link');
    if (barCredits) barCredits.outerHTML = artistLinksMarkup(t, 'player-artist-link');
    const fullCredits = dialogEl.querySelector('.expanded-artist-link');
    if (fullCredits) fullCredits.outerHTML = artistLinksMarkup(t, 'expanded-artist-link');
  }

  // Engine listeners
  engine.addEventListener(
    'change',
    (ev) => {
      if (ev?.detail?.reason === 'volume') {
        updateVolumeControls();
        return;
      }
      updatePlayerControls();
    },
    { signal },
  );
  engine.addEventListener('creditschange', updatePlayerCredits, { signal });
  engine.addEventListener('bufferprogress', updateBufferProgress, { signal });
  engine.addEventListener('timeupdate', updateProgress, { signal });
  engine.addEventListener(
    'trackchange',
    () => {
      const expanded = dialogEl.open && dialogEl.classList.contains('full-player-dialog');
      const mix = engine.lastTransition;
      const animate =
        mix?.kind === 'crossfade' &&
        mix.to === engine.current &&
        interfaceMotion();
      const bar = animate && captureMix(barEl, false);
      const full = animate && expanded && captureMix(dialogEl, true);
      renderPlayer();
      if (expanded) openFullPlayer(dialogEl.classList.contains('show-lyrics'));
      if (bar) bar(mix.durationMs);
      if (full) full(mix.durationMs);
    },
    { signal },
  );

  renderPlayer();

  function destroy() {
    hideTooltip();
    clearLyricsReturnTimer();
    lyricsRequest?.abort();
    geniusRequest?.abort();
    closeQueue();
    closePlaylistMenu();
    closeSongActions();
    if (dialogEl.open && dialogEl.classList.contains('full-player-dialog')) {
      dialogEl.close();
    }
    uiAbort.abort();
    queuePanel.remove();
    playlistMenu.remove();
    songActions.remove();
    tooltip.remove();
  }

  return {
    renderPlayer,
    openFullPlayer,
    collapseFullPlayer,
    openPlaylistMenu,
    openSongActions,
    toggleQueue,
    enqueueTrack,
    updateLikes,
    syncLyricsOffsets,
    destroy,
  };
}
