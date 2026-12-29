import { coverPalette, neutralPalette } from './ym-palette.js';

const FULL_BUFFER_DELAY_MS = 1500;
const WAVE_LOAD_TIMEOUT_MS = 12_000;
const PREFETCH_DELAY_MS = 0;

export function getTrackId(track) {
  if (!track) return '';
  return String(track.id ?? track.job_id ?? '');
}

// Deezer supplies the same image in 56, 250, 500 and 1000 px variants.
// Keep local paths, signed URLs and other hosts untouched.
export function artworkSize(url, size = 250) {
  if (typeof url !== 'string' || ![56, 250, 500].includes(size)) return url;
  return url.replace(
    /^(https:\/\/cdn-images\.dzcdn\.net\/images\/(?:artist|cover|playlist)\/[a-f0-9]{32}\/)(?:1000x1000|500x500|250x250)(-000000-80-0-0\.jpg)$/i,
    (_, prefix, suffix) => prefix + size + 'x' + size + suffix,
  );
}

export function getTrackCover(track) {
  if (!track) return '';
  return String(track.cover_url || track.artwork_url || track.thumbnail || '');
}

export function getTrackDuration(track) {
  if (!track) return 0;
  const val = Number(track.duration_sec ?? track.duration ?? 0);
  return Number.isFinite(val) && val > 0 ? val : 0;
}

export function getTrackArtists(track) {
  if (!track) return [];
  const credits = Array.isArray(track.contributors)
    ? track.contributors.filter((a) => a && typeof a.name === 'string' && a.name.trim())
    : [];
  const artistName = typeof track.artist === 'string' ? track.artist.trim() : '';
  const artistId = Number.isSafeInteger(track.artist_id) ? track.artist_id : 0;
  const all = credits.some((a) => (artistId ? a.id === artistId : a.name === artistName))
    ? credits
    : artistName
      ? [{ id: artistId, name: artistName }, ...credits]
      : credits;
  const seen = new Map();
  for (const a of all) {
    const key = a.id ? `id:${a.id}` : `name:${a.name}`;
    if (!seen.has(key)) seen.set(key, { id: a.id || 0, name: a.name });
  }
  return [...seen.values()];
}

function nextIndex(index, length, repeat, shuffle, ended = false, random = Math.random) {
  if (length === 0) return null;
  if (ended && repeat === 'one') return index;
  if (shuffle && length > 1)
    return (Math.max(0, index) + 1 + Math.floor(random() * (length - 1))) % length;
  if (index + 1 < length) return index + 1;
  return repeat === 'all' ? 0 : null;
}

class ListeningProgress {
  constructor() {
    this.seconds = 0;
    this.position = 0;
    this.clock = 0;
  }
  reset(position = 0, clock = 0) {
    this.seconds = 0;
    this.anchor(position, clock);
  }
  anchor(position, clock) {
    this.position = position;
    this.clock = clock;
  }
  sample(position, clock, playing, seeking) {
    const delta = position - this.position;
    const elapsed = Math.max(0, (clock - this.clock) / 1000);
    if (playing && !seeking && delta > 0 && delta <= elapsed * 1.5 + 0.15) {
      this.seconds += delta;
    }
    this.anchor(position, clock);
  }
  ratio(duration) {
    return duration > 0 ? Math.min(1, this.seconds / duration) : 0;
  }
}

export class MusicPlayer extends EventTarget {
  constructor(options = {}) {
    super();
    const opts = typeof options === 'number' ? { volume: options } : options || {};
    const {
      audioEl = null,
      volume = 0.8,
      crossfade = 0,
      onPrefetch = null,
      offlineSource = null,
    } = opts;

    this.audio = audioEl || new Audio();
    this.spare = undefined;
    this.fadeSeconds = Math.max(0, Math.min(8, Math.round(crossfade * 2) / 2 || 0));
    this.masterVolume = Number.isFinite(volume) ? Math.max(0, Math.min(1, volume)) : 0.8;
    this.mixer = undefined;
    this.audioGains = new WeakMap();
    this.prepared = undefined;
    this.fade = undefined;
    this.fadeFrame = 0;
    this.remote = undefined;
    this.remoteControl = undefined;
    this.offlineSource = offlineSource || undefined;
    this.onPrefetch = typeof onPrefetch === 'function' ? onPrefetch : null;

    this.queue = [];
    this.creditFetchedIds = new Set();
    this.nativePreloadFails = new Map();
    this._volInFlight = false;
    this._volPending = null;
    this.index = -1;
    this.playing = false;
    this.loading = false;
    this.mode = 'full';
    this.palette = neutralPalette;
    this.shuffle = false;
    this.repeat = 'off';
    this.context = undefined;

    this.originalOrder = [];
    this.listening = new ListeningProgress();
    this.finished = false;
    this.retryCount = 0;
    this.retryTime = 0;
    this.resumeAfterSeek = false;
    this.restoredPosition = undefined;
    this.isRestoredSession = false;
    this.sequence = 0;
    this.pendingSeek = undefined;
    this.seekingTo = undefined;
    this.seekDownload = undefined;
    this.seekObjectUrl = undefined;
    this.audioContext = undefined;
    this.analyser = undefined;
    this.frequencies = undefined;
    this.rhythmBaseline = 0;
    this.lastBeat = 0;
    this.beatInterval = 0;
    this.connectingAudio = false;
    this.errorSequence = -1;
    this.unavailableIds = new Set();
    this.consecutiveErrors = 0;
    this.waveLoadTimer = undefined;
    this.prefetchTimer = undefined;
    this.prefetchedSequence = -1;

    // Native Rust WASAPI + Symphonia + SMTC audio engine bridge (available inside Tauri desktop)
    this.nativeAudio = typeof window !== 'undefined' ? window.desktop?.nativeAudio || null : null;
    this.nativeAvailable = false;
    this.nativeActive = false;
    this.nativeWantedPlay = false;
    this.nativeTime = 0;
    this.nativeDuration = 0;
    this.nativeBuffered = 0;
    this.queueToken = crypto.randomUUID();
    this.confirmedPosition = 0;
    this.nativePreloadedId = '';
    this.nativeCrossfadeTriggered = false;
    this.nativeEndedHandled = false;
    this.nativeSeekTarget = undefined;
    this.nativeSeekLockUntil = 0;
    this.nativeSpectrum = { bass: 0, mids: 0, highs: 0, pulse: 0, pace: 0 };

    this.bindAudio(this.audio);
    this.audio.preload = 'auto';
    this.applyVolumes();

    if (this.nativeAudio) {
      this.nativeAudio.onState?.((snap) => this.handleNativeState(snap));
      this.nativeAudio.onMediaKey?.((action, value) => this.handleNativeMediaKey(action, value));
      this.nativeReady = this.nativeAudio
        .capabilities?.()
        .then((caps) => {
          this.nativeAvailable = Boolean(caps?.available);
          if (this.nativeAvailable) {
            void this.nativeAudio.setVolume?.(this.masterVolume).catch(() => {});
            void this.nativeAudio.setCrossfade?.(this.fadeSeconds).catch(() => {});
          }
        })
        .catch(() => {});
    }

    if ('mediaSession' in navigator) {
      const handlers = [
        ['play', () => this.resume()],
        ['pause', () => this.pause()],
        ['previoustrack', () => this.previous()],
        ['nexttrack', () => this.next()],
        ['seekto', (d) => this.seek(d.seekTime ?? 0)],
        ['seekbackward', (d) => this.seek(this.time - (d.seekOffset ?? 5))],
        ['seekforward', (d) => this.seek(this.time + (d.seekOffset ?? 5))],
      ];
      for (const [action, handler] of handlers) {
        try {
          navigator.mediaSession.setActionHandler(action, handler);
        } catch {
          /* Unsupported action. */
        }
      }
    }
  }

  get volume() {
    return this.remote?.volume ?? this.masterVolume;
  }

  get mirroring() {
    return this.remote !== undefined;
  }

  get paused() {
    return this.nativeActive ? !this.nativeWantedPlay : this.audio.paused;
  }

  get bufferedRanges() {
    if (this.nativeActive) {
      const end = this.nativeBuffered;
      return {
        length: end > 0 ? 1 : 0,
        start: () => 0,
        end: () => end,
      };
    }
    if (this.fullBlob && this.duration > 0) {
      return { length: 1, start: () => 0, end: () => this.duration };
    }
    return this.audio.buffered;
  }

  get seekPosition() {
    return this.pendingSeek ?? this.time;
  }

  get seekingForPlayback() {
    return this.pendingSeek !== undefined;
  }

  get current() {
    return this.queue[this.index];
  }

  get duration() {
    const trackDur = getTrackDuration(this.current);
    if (this.nativeActive && this.nativeDuration > 0) return this.nativeDuration;
    if (trackDur) return trackDur;
    return !this.remote && Number.isFinite(this.audio.duration) ? this.audio.duration : 0;
  }

  get time() {
    if (this.remote) {
      const elapsed = this.remote.playing ? (performance.now() - this.remote.sampledAt) / 1000 : 0;
      return Math.min(this.duration, this.remote.position + elapsed);
    }
    if (this.nativeActive) {
      return this.restoredPosition ?? this.nativeTime;
    }
    return this.restoredPosition ?? (this.retryTime || this.audio.currentTime || 0);
  }

  bindAudio(audio) {
    const on = (event, handler) =>
      audio.addEventListener(event, () => {
        if (this.audio === audio && !this.nativeActive) handler();
      });

    on('playing', () => {
      this.scheduleFullBuffer();
      this.clearWaveLoadTimer();
      this.mode = 'full';
      this.playing = true;
      this.loading = false;
      this.consecutiveErrors = 0;
      const curId = getTrackId(this.current);
      if (curId && this.unavailableIds.delete(curId)) {
        this.dispatchEvent(
          new CustomEvent('trackunavailable', { detail: { track: this.current, recovered: true } }),
        );
      }
      this.change();
      this.mediaState();
      this.dispatchEvent(new Event('playing'));
      this.updateCrossfade();
      this.schedulePrefetch();
    });

    on('pause', () => {
      if (audio.ended || this.remote || !audio.paused) return;
      this.loading = false;
      this.clearWaveLoadTimer();
      this.clearPrefetchTimer();
      this.cancelCrossfade();
      this.playing = false;
      this.change();
      this.mediaState();
      this.dispatchEvent(new Event('pause'));
    });

    on('waiting', () => {
      this.loading = true;
      this.change();
      this.watchWaveLoad();
    });

    on('loadedmetadata', () => {
      if (this.retryTime > 0) {
        this.pendingSeek = this.retryTime;
        this.retryTime = 0;
      }
      this.applyPendingSeek();
      if (this.resumeAfterSeek && this.pendingSeek === undefined) {
        this.resumeAfterSeek = false;
        this.resume();
      }
      this.tick();
    });

    on('durationchange', () => this.applyPendingSeek());
    on('progress', () => this.dispatchEvent(new Event('bufferprogress')));
    on('timeupdate', () => {
      this.tick();
      this.updateCrossfade();
    });

    on('seeking', () => {
      this.cancelCrossfade();
      this.listening.anchor(this.time, performance.now());
    });

    on('seeked', () => {
      const target = this.seekingTo;
      this.seekingTo = undefined;
      if (target !== undefined && this.pendingSeek === target) {
        if (Math.abs(audio.currentTime - target) > 0.5 && !this.seekObjectUrl) {
          this.downloadForSeek();
          return;
        }
        this.pendingSeek = undefined;
        this.change();
        this.tick();
      }
      if (this.resumeAfterSeek && this.pendingSeek === undefined) {
        this.resumeAfterSeek = false;
        this.resume();
      }
      this.listening.anchor(this.time, performance.now());
      this.dispatchEvent(new Event('seeked'));
    });

    on('ended', () => {
      if (this.seekDownload) return;
      const endedTrack = this.current;
      this.dispatchEvent(new CustomEvent('ended', { detail: endedTrack }));
      this.next(true);
    });

    on('error', () => {
      this.cancelCrossfade();
      this.clearPrefetchTimer();
      if (this.seekDownload) return;
      const established = this.audio.readyState >= 1 || this.time > 0 || this.mode === 'full';
      const isRemote = this.current && this.current.source !== 'local';
      if (this.current && (established || isRemote) && this.retryCount++ === 0) {
        const resume = !this.audio.paused || this.loading || this.playing;
        const targetPos = this.pendingSeek ?? (this.time || this.confirmedPosition);
        this.clearSeek();
        this.retryTime = targetPos;
        this.loading = resume;
        this.playing = false;
        this.audio.pause();
        this.audio.src = this.resolveStreamUrl(this.current, true);
        this.change();
        if (resume) {
          if (targetPos > 0.25) {
            // Wait for loadedmetadata -> seeked before playing so audio never briefly restarts from 0:00
            this.resumeAfterSeek = true;
            this.audio.load();
          } else {
            this.resume();
          }
        }
        return;
      }
      const failedTrack = this.current;
      const failedId = getTrackId(failedTrack);
      if (established && this.confirmedPosition > 0) {
        this.restoredPosition = this.pendingSeek ?? this.confirmedPosition;
        this.unavailable('Загрузка прервалась. Нажмите воспроизведение, чтобы продолжить.');
        return;
      }
      const canAdvance = this.canAutoSkipAfterError();
      if (failedId) this.unavailableIds.add(failedId);
      this.consecutiveErrors++;
      if (canAdvance && this.consecutiveErrors < this.queue.length) {
        this.clearWaveLoadTimer();
        this.clearPrefetchTimer();
        this.loading = false;
        this.playing = false;
        const msg = failedTrack?.title
          ? `«${failedTrack.title}» недоступен — переходим к следующему.`
          : 'Трек недоступен — переходим к следующему.';
        this.dispatchEvent(
          new CustomEvent('trackunavailable', {
            detail: { track: failedTrack, index: this.index, autoSkipped: true, message: msg },
          }),
        );
        this.next(true, false);
        return;
      }
      const stopMsg =
        this.queue.length > 1 && this.consecutiveErrors >= this.queue.length
          ? 'Все треки в очереди сейчас недоступны.'
          : 'Трек сейчас недоступен. Нажмите воспроизведение, чтобы попробовать ещё раз.';
      this.dispatchEvent(
        new CustomEvent('trackunavailable', {
          detail: { track: failedTrack, index: this.index, autoSkipped: false, message: stopMsg },
        }),
      );
      this.unavailable(stopMsg);
    });

    audio.addEventListener('waiting', () => {
      if (this.prepared?.audio === audio && this.fade) this.cancelCrossfade();
    });

    audio.addEventListener('error', () => {
      if (this.prepared?.audio !== audio) return;
      this.prepared.failed = true;
      this.fade = undefined;
      audio.pause();
      this.applyVolumes();
    });
  }

  play(track, queue, opts) {
    if (!track) return;
    if (this.remote) {
      this.remoteControl?.('local_play');
      return;
    }
    this.finish(false, false);
    this.queueToken = crypto.randomUUID();
    const isStringOpts = typeof opts === 'string';
    this.context = isStringOpts ? opts : opts?.context;
    const autoplay =
      !isStringOpts && opts && opts.autoplay !== undefined ? Boolean(opts.autoplay) : true;
    const startTime =
      !isStringOpts && opts && Number.isFinite(opts.startTime) ? Math.max(0, opts.startTime) : 0;

    const tracksList = Array.isArray(queue) && queue.length ? queue : [track];
    const targetId = getTrackId(track);
    if (targetId) this.unavailableIds.delete(targetId);
    this.consecutiveErrors = 0;
    this.isRestoredSession = false;
    const candidates = tracksList.some((t) => getTrackId(t) === targetId)
      ? tracksList
      : [track, ...tracksList];
    const index = candidates.findIndex((t) => getTrackId(t) === targetId);
    if (index < 0) {
      this.dispatchEvent(
        new CustomEvent('playererror', { detail: 'Песня отсутствует в очереди.' }),
      );
      return;
    }
    this.originalOrder = [...candidates];
    this.queue = [...candidates];
    this.index = index;
    if (!this.context && this.shuffle) {
      this.queue = [candidates[index], ...candidates.filter((_, pos) => pos !== index)];
      this.index = 0;
      this.shuffleAhead();
    }
    if (startTime > 0) {
      this.load(false, startTime);
      if (autoplay) this.resume();
    } else {
      this.load(autoplay, 0, autoplay);
    }
  }

  restoreSession(session) {
    this.context = undefined;
    this.queue = session.queue;
    this.index = session.index;
    this.originalOrder = session.originalOrder;
    this.repeat = session.repeat;
    this.shuffle = session.shuffle;
    this.isRestoredSession = true;
    this.load(false, session.position);
  }

  restore(track, queue, position = 0, context) {
    if (!track) return;
    this.context = context;
    const targetId = getTrackId(track);
    const list = Array.isArray(queue) ? queue : [track];
    this.queue = list.some((item) => getTrackId(item) === targetId) ? [...list] : [track, ...list];
    this.originalOrder = [...this.queue];
    this.index = this.queue.findIndex((item) => getTrackId(item) === targetId);
    this.load(false, Math.max(0, Number(position) || 0));
  }

  stop() {
    this.clearWaveLoadTimer();
    this.clearPrefetchTimer();
    this.clearSeek();
    this.cancelCrossfade();
    if (this.nativeActive) {
      this.nativeActive = false;
      this.nativeWantedPlay = false;
      this.nativeTime = 0;
      this.nativeBuffered = 0;
      this.nativePreloadedId = '';
      this.nativeCrossfadeTriggered = false;
      void this.nativeAudio?.stop?.().catch(() => {});
    }
    this.audio.pause();
    try {
      if (this.audio.readyState > 0) this.audio.currentTime = 0;
    } catch {
      /* Ignore seek reset errors when unloaded. */
    }
    this.restoredPosition = undefined;
    this.retryTime = 0;
    this.resumeAfterSeek = false;
    this.playing = false;
    this.loading = false;
    this.mode = 'full';
    this.change();
    this.mediaState();
    this.tick();
  }

  reset() {
    this.queueUndo = null;
    this.repeat = 'off';
    this.shuffle = false;
    this.remote = undefined;
    this.clearWaveLoadTimer();
    this.clearPrefetchTimer();
    this.clearSeek();
    this.cancelCrossfade();
    if (this.nativeActive) {
      this.nativeActive = false;
      this.nativeWantedPlay = false;
      this.nativeTime = 0;
      this.nativeDuration = 0;
      this.nativeBuffered = 0;
      this.nativePreloadedId = '';
      this.nativeCrossfadeTriggered = false;
      void this.nativeAudio?.stop?.().catch(() => {});
    }
    this.sequence++;
    this.queue = [];
    this.creditFetchedIds = new Set();
    this.nativePreloadFails = new Map();
    this._volInFlight = false;
    this._volPending = null;
    this.originalOrder = [];
    this.index = -1;
    this.context = undefined;
    this.unavailableIds.clear();
    this.consecutiveErrors = 0;
    this.retryTime = 0;
    this.pendingSeek = undefined;
    this.restoredPosition = undefined;
    this.playing = false;
    this.loading = false;
    this.mode = 'full';
    this.palette = neutralPalette;
    document.documentElement.style.setProperty(
      '--cover-color',
      `rgb(${neutralPalette.primary.join(' ')})`,
    );
    this.audio.pause();
    this.audio.removeAttribute('src');
    this.audio.load();
    if ('mediaSession' in navigator) navigator.mediaSession.metadata = null;
    this.dispatchEvent(new CustomEvent('trackchange', { detail: null }));
    this.change();
    this.mediaState();
  }

  async enrichCurrentCredits(track) {
    const id = getTrackId(track);
    if (
      !id ||
      !/^(?:dz|ym):\d+$/.test(id) ||
      (Array.isArray(track?.contributors) && track.contributors.length > 1) ||
      this.creditFetchedIds.has(id)
    ) {
      return;
    }
    this.creditFetchedIds.add(id);
    try {
      const resp = await fetch('/api/catalog/track/' + encodeURIComponent(id));
      if (!resp.ok) {
        this.creditFetchedIds.delete(id);
        return;
      }
      const full = await resp.json();
      if (!full || full.id !== id || !Array.isArray(full.contributors) || full.contributors.length <= 1) {
        return;
      }
      track.contributors = full.contributors;
      for (const item of this.queue) {
        if (getTrackId(item) === id) item.contributors = full.contributors;
      }
      if (getTrackId(this.current) === id) {
        this.current.contributors = full.contributors;
        this.dispatchEvent(new Event('creditschange'));
        this.mediaState();
      }
    } catch {
      this.creditFetchedIds.delete(id);
    }
  }

  load(autoplay = true, position = 0, reusePrepared = false) {
    this.lastTransition = undefined;
    this.nativePendingFade = undefined;
    this.nativePreparingId = '';
    this.nativePreloadFails?.clear?.();
    this.queueUndo = null;
    const track = this.current;
    if (!track) return;
    void this.enrichCurrentCredits(track);
    if (this.nativeAvailable) {
      void this.nativeAudio?.setCrossfade?.(this.fadeSeconds).catch(() => {});
    }
    const targetId = getTrackId(track);
    this.clearWaveLoadTimer();
    this.clearPrefetchTimer();
    this.clearSeek();

    const prepared = reusePrepared ? this.prepared : undefined;
    const ready = Boolean(
      prepared &&
      prepared.trackId === targetId &&
      !prepared.failed &&
      !prepared.starting &&
      prepared.audio.readyState >= 2,
    );

    if (ready) {
      const outgoing = this.audio;
      this.audio = prepared.audio;
      this.spare = outgoing;
      this.prepared = undefined;
      outgoing.pause();
      outgoing.removeAttribute('src');
      outgoing.load();
    }

    this.cancelCrossfade();
    this.sequence++;
    this.audio.pause();
    if (this.nativeActive) {
      this.nativeActive = false;
      this.nativeWantedPlay = false;
      // Native play atomically claims the matching secondary deck or stops the old one.
      if (!autoplay || ready || this.offlineSource?.(targetId))
        void this.nativeAudio?.stop?.().catch(() => {});
    }
    this.nativePendingStart = false;
    this.confirmedPosition = position;
    this.nativeTime = position;
    this.nativeDuration = getTrackDuration(track);
    this.nativeBuffered = 0;
    this.nativePreloadedId = '';
    this.nativeCrossfadeTriggered = false;
    this.nativeEndedHandled = false;
    this.playing = false;
    this.loading = autoplay;
    this.mode = autoplay ? 'loading' : 'full';
    this.retryCount = 0;
    this.retryTime = 0;
    this.resumeAfterSeek = false;
    this.pendingSeek = undefined;
    this.restoredPosition = autoplay ? undefined : position;

    const useNative =
      autoplay &&
      (this.nativeAvailable || this.nativeReady) &&
      !this.remote &&
      !this.offlineSource?.(targetId) &&
      !ready;

    if (useNative) {
      this.nativeActive = true;
      this.nativeWantedPlay = true;
      if (this.audio.getAttribute('src')) {
        this.audio.removeAttribute('src');
        this.audio.load();
      }
      this.announceTrack(track);
      this.schedulePrefetch();
      void this.startNativeTrack(track, position, true, false);
      return;
    }

    if (autoplay && !ready) {
      this.audio.src = this.resolveStreamUrl(track, false);
    } else if (!autoplay && this.audio.getAttribute('src')) {
      this.audio.removeAttribute('src');
      this.audio.load();
    }

    this.announceTrack(track);
    if (autoplay) {
      this.resume();
      this.schedulePrefetch();
    }
  }

  buildNativeRequest(track, startSec = 0, autoplay = true, refresh = false) {
    const id = getTrackId(track);
    const localJobId =
      track.source === 'local' || (track.job_id && !refresh && this.isDownloaded?.(track.job_id))
        ? String(track.job_id || id)
        : null;
    return {
      trackId: id,
      queueToken: refresh ? '' : this.queueToken,
      streamUrl: this.resolveStreamUrl(track, refresh),
      mode: 'listener',
      jobId: localJobId,
      title: track.title || '',
      artist: getTrackArtists(track)
        .map((a) => a.name)
        .join(', '),
      album: track.album || '',
      coverUrl: getTrackCover(track),
      durationSec: getTrackDuration(track),
      startSec: Math.max(0, Number(startSec) || 0),
      autoplay: Boolean(autoplay),
    };
  }

  async startNativeTrack(track, startSec = 0, autoplay = true, refresh = false) {
    const seq = this.sequence;
    this.nativePendingStart = true;
    this.nativePendingPosition = startSec;
    if (!this.nativeAvailable && this.nativeReady) await this.nativeReady;
    if (seq !== this.sequence || !this.nativeActive) return;
    if (!this.nativeAvailable) {
      this.fallbackToHtmlAudio(track, this.nativePendingPosition, this.nativeWantedPlay, refresh);
      return;
    }
    startSec = this.nativePendingPosition;
    const req = this.buildNativeRequest(track, startSec, this.nativeWantedPlay, refresh);
    try {
      const res = await this.nativeAudio.play(req);
      if (seq !== this.sequence || !this.nativeActive) return;
      this.nativePendingStart = false;
      if (res?.cancelled) return;
      if (res?.ok && !res?.fallback) {
        if (this.nativePendingPosition !== startSec) {
          void this.nativeAudio.seek(this.nativePendingPosition).catch(() => {});
        }
        if (!this.nativeWantedPlay) void this.nativeAudio.pause().catch(() => {});
        return;
      }
      // Graceful fallback to HTML5 <audio> (e.g. WebM/Opus)
      this.fallbackToHtmlAudio(track, this.nativePendingPosition, this.nativeWantedPlay, refresh);
    } catch {
      if (seq !== this.sequence) return;
      if (!refresh && this.retryCount++ === 0) {
        void this.startNativeTrack(track, this.nativePendingPosition, this.nativeWantedPlay, true);
        return;
      }
      this.fallbackToHtmlAudio(track, this.nativePendingPosition, this.nativeWantedPlay, refresh);
    }
  }

  fallbackToHtmlAudio(track, startSec = 0, autoplay = true, refresh = false) {
    void this.nativeAudio?.stop?.().catch(() => {});
    this.nativeActive = false;
    this.nativePendingStart = false;
    this.nativeWantedPlay = false;
    this.prefetchedSequence = -1;
    this.retryTime = startSec > 0 ? startSec : 0;
    this.audio.pause();
    this.audio.src = this.resolveStreamUrl(track, refresh);
    if (autoplay) {
      if (this.retryTime > 0.25) {
        // Defer play until seeked lands on startSec so audio never plays from 0:00 then jumps
        this.resumeAfterSeek = true;
        this.loading = true;
        this.audio.load();
      } else {
        this.resume();
      }
    }
  }

  handleNativeState(snap) {
    if (!snap || !this.nativeActive || this.nativePendingStart || !this.current) return;
    const curId = getTrackId(this.current);

    // The event stream can beat the POST response. Commit exactly once, and
    // ignore stale telemetry from a previously selected track.
    if (snap.trackId !== curId) {
      // WASAPI can start the fade between two UI ticks. Its first snapshot
      // already names the new primary, even when the UI sent no fade request.
      const next = this.followingIndex();
      const automatic = snap.autoCrossfadedId && snap.autoCrossfadedId === snap.trackId &&
        next !== null && next !== this.index && getTrackId(this.queue[next]) === snap.trackId &&
        (this.nativePreloadedId === snap.trackId || this.nativePreparingId === snap.trackId);
      if (automatic) {
        this.nativePendingFade = undefined;
        this.commitCrossfade(next, this.fadeSeconds || 0.5);
      } else if (!this.promoteNative(this.nativePendingFade, snap.trackId)) return;
    }

    if (snap.error) {
      if (String(snap.error).includes('UNSUPPORTED_CODEC')) {
        this.fallbackToHtmlAudio(this.current, this.nativeSeekTarget ?? this.confirmedPosition, this.nativeWantedPlay, false);
        return;
      }
      const failedTrack = this.current;
      const failedId = getTrackId(failedTrack);
      const wanted = this.nativeWantedPlay;
      const resumeAt = this.nativeSeekTarget ?? this.confirmedPosition;
      this.nativeActive = false;
      this.nativeWantedPlay = false;
      if (this.retryCount++ === 0) {
        this.nativeActive = true;
        this.nativeWantedPlay = wanted;
        this.nativeSeekTarget = resumeAt;
        this.nativeSeekLockUntil = performance.now() + 5000;
        void this.startNativeTrack(failedTrack, resumeAt, wanted, true);
        return;
      }
      if (String(snap.error).includes('STREAM_INTERRUPTED')) {
        this.restoredPosition = resumeAt;
        this.unavailable('Загрузка прервалась. Нажмите воспроизведение, чтобы продолжить.');
        return;
      }
      if (failedId) this.unavailableIds.add(failedId);
      this.consecutiveErrors++;
      if (this.canAutoSkipAfterError() && this.consecutiveErrors < this.queue.length) {
        this.loading = false;
        this.playing = false;
        this.next(true, false);
        return;
      }
      this.unavailable(
        'Трек сейчас недоступен. Нажмите воспроизведение, чтобы попробовать ещё раз.',
      );
      return;
    }

    const wasPlaying = this.playing;
    const wasLoading = this.loading;
    const incomingTime = Number(snap.time) || 0;
    if (this.nativeSeekTarget !== undefined) {
      const reached = Math.abs(incomingTime - this.nativeSeekTarget) <= 2.5;
      if (reached || performance.now() >= this.nativeSeekLockUntil) {
        this.nativeSeekTarget = undefined;
        this.nativeTime = incomingTime;
      }
    } else {
      this.nativeTime = incomingTime;
    }
    if (Number(snap.duration) > 0) this.nativeDuration = Number(snap.duration);
    this.nativeBuffered = Number(snap.buffered) || 0;
    if (snap.spectrum) this.nativeSpectrum = snap.spectrum;
    this.playing = Boolean(snap.playing);
    this.loading = Boolean(snap.loading);

    if (this.playing && !wasPlaying) {
      this.clearWaveLoadTimer();
      this.mode = 'full';
      this.consecutiveErrors = 0;
      this.change();
      this.mediaState();
      this.dispatchEvent(new Event('playing'));
      this.schedulePrefetch();
    } else if (!this.playing && wasPlaying && !snap.ended) {
      this.change();
      this.mediaState();
      this.dispatchEvent(new Event('pause'));
    } else if (this.loading !== wasLoading) {
      this.change();
    }

    this.dispatchEvent(new Event('bufferprogress'));
    this.tick();
    this.updateNativeCrossfade();

    if (snap.ended && !this.nativeEndedHandled) {
      this.nativeEndedHandled = true;
      this.playing = false;
      this.nativeWantedPlay = false;
      const endedTrack = this.current;
      this.dispatchEvent(new CustomEvent('ended', { detail: endedTrack }));
      this.next(true);
    }
  }

  updateNativeCrossfade() {
    if (!this.nativeActive || !this.playing) return;
    const idx = this.followingIndex();
    const nextTrack = idx === null || idx === this.index ? undefined : this.queue[idx];
    if (!nextTrack) return;
    const nextId = getTrackId(nextTrack);
    const dur = this.duration;
    if (!dur || !Number.isFinite(dur)) return;
    const remaining = dur - this.nativeTime;
    if (!this.nativeAudio?.preload || this.nativeEndedHandled) return;
    const seq = this.sequence;
    const failInfo = this.nativePreloadFails.get(nextId);
    const canTryPreload =
      !failInfo || (failInfo.count < 2 && performance.now() >= failInfo.retryAt);
    if (this.nativePreloadedId !== nextId && this.nativePreparingId !== nextId && canTryPreload) {
      const token = this.queueToken;
      this.nativePreloadedId = '';
      this.nativePreparingId = nextId;
      void this.nativeAudio
        .preload(this.buildNativeRequest(nextTrack, 0, false, false))
        .then((result) => {
          if (seq !== this.sequence || token !== this.queueToken || this.nativePreparingId !== nextId) return;
          if (result?.ok) {
            this.nativePreloadedId = nextId;
            this.nativePreloadFails.delete(nextId);
            this.updateNativeCrossfade();
          } else {
            const prev = this.nativePreloadFails.get(nextId)?.count || 0;
            this.nativePreloadFails.set(nextId, {
              count: prev + 1,
              retryAt: performance.now() + 3000,
            });
          }
        })
        .catch(() => {
          if (seq !== this.sequence) return;
          const prev = this.nativePreloadFails.get(nextId)?.count || 0;
          this.nativePreloadFails.set(nextId, {
            count: prev + 1,
            retryAt: performance.now() + 3000,
          });
        })
        .finally(() => {
          if (seq === this.sequence && token === this.queueToken && this.nativePreparingId === nextId) this.nativePreparingId = '';
        });
    }
    if (
      !this.fadeSeconds ||
      this.nativePreloadedId !== nextId ||
      this.nativeCrossfadeTriggered ||
      remaining > this.fadeSeconds ||
      remaining < 0.15
    )
      return;
    const pending = { id: nextId, seq, duration: remaining };
    this.nativePendingFade = pending;
    this.nativeCrossfadeTriggered = true;
    const retry = () => {
      if (this.nativePendingFade !== pending) return;
      this.nativePendingFade = undefined;
      this.nativeCrossfadeTriggered = false;
    };
    void this.nativeAudio
      .crossfade(remaining, nextId)
      .then((started) => {
        if (!started || !this.promoteNative(pending, nextId)) retry();
      })
      .catch(retry);
  }

  promoteNative(pending, id) {
    const index = this.followingIndex();
    if (
      !pending ||
      this.nativePendingFade !== pending ||
      pending.seq !== this.sequence ||
      !this.nativeActive ||
      pending.id !== id ||
      getTrackId(this.queue[index]) !== id
    )
      return false;
    this.nativePendingFade = undefined;
    this.commitCrossfade(index, pending.duration);
    return true;
  }

  handleNativeMediaKey(action, value) {
    switch (action) {
      case 'play':
        if (!this.playing) this.resume();
        break;
      case 'pause':
        if (this.playing) this.pause();
        break;
      case 'toggle':
        this.toggle();
        break;
      case 'stop':
        this.stop();
        break;
      case 'next':
        this.next();
        break;
      case 'previous':
        this.previous();
        break;
      case 'seek':
        if (Number.isFinite(value)) this.seek(value);
        break;
    }
  }

  announceTrack(track) {
    this.runId = crypto.randomUUID();
    this.confirmedPosition = this.nativeActive ? this.nativeTime : (this.restoredPosition ?? 0);
    this.rhythmBaseline = 0;
    this.lastBeat = 0;
    this.beatInterval = 0;
    this.listening.reset(this.time, performance.now());
    this.finished = false;
    const sequence = this.sequence;
    const coverUrl = getTrackCover(track);

    void coverPalette(artworkSize(coverUrl, 56)).then((palette) => {
      if (sequence !== this.sequence) return;
      this.palette = palette;
      document.documentElement.style.setProperty(
        '--cover-color',
        `rgb(${palette.primary.join(' ')})`,
      );
      this.dispatchEvent(new CustomEvent('palettechange', { detail: palette }));
    });

    if ('mediaSession' in navigator && 'MediaMetadata' in window) {
      try {
        navigator.mediaSession.metadata = new MediaMetadata({
          title: track.title || '',
          artist: getTrackArtists(track)
            .map((a) => a.name)
            .join(', '),
          album: track.album || '',
          artwork: coverUrl ? [{ src: coverUrl, sizes: '500x500', type: 'image/jpeg' }] : [],
        });
      } catch {
        /* Ignore invalid MediaMetadata fields. */
      }
    }

    this.dispatchEvent(new CustomEvent('trackchange', { detail: track }));
    this.change();
    this.preloadUpcomingCovers();
  }

  preloadUpcomingCovers() {
    if (typeof Image === 'undefined' || !Array.isArray(this.queue) || this.queue.length < 2) {
      return;
    }
    const seen = new Set();
    for (let offset = 1; offset <= 3; offset++) {
      const idx = this.index + offset;
      if (idx < 0 || idx >= this.queue.length) break;
      const raw = getTrackCover(this.queue[idx]);
      if (!raw) continue;
      for (const sz of [250, 500]) {
        const url = artworkSize(raw, sz);
        if (!url || seen.has(url)) continue;
        seen.add(url);
        const img = new Image();
        img.decoding = 'async';
        img.referrerPolicy = 'no-referrer';
        img.src = url;
      }
    }
  }

  resume() {
    if (this.remote) {
      if (!this.remote.playing) this.remoteControl?.('toggle');
      return;
    }
    if (this.restoredPosition !== undefined && this.current) {
      const pos = this.restoredPosition;
      this.restoredPosition = undefined;
      if (
        (this.nativeAvailable || this.nativeReady) &&
        !this.offlineSource?.(getTrackId(this.current))
      ) {
        this.loading = true;
        this.mode = 'loading';
        this.nativeActive = true;
        this.nativeWantedPlay = true;
        this.change();
        void this.startNativeTrack(this.current, pos, true, false);
        return;
      }
      this.retryTime = pos;
      this.loading = true;
      this.mode = 'loading';
      this.audio.src = this.resolveStreamUrl(this.current, false);
      if (this.retryTime > 0.25) {
        this.resumeAfterSeek = true;
        this.audio.load();
        this.change();
        return;
      }
      this.change();
    }
    if (this.mode === 'unavailable') {
      this.load();
      return;
    }
    if (this.nativeActive) {
      this.nativeWantedPlay = true;
      void this.nativeAudio?.resume?.().catch(() => {});
      this.change();
      return;
    }
    if (this.fadeSeconds > 0) this.connectVisualAudio();
    const attempt = this.sequence;
    const source = this.audio.src;
    const start = this.audio.play();
    this.change();
    this.watchWaveLoad();
    if (start && typeof start.catch === 'function') {
      void start.catch((error) => {
        if (attempt !== this.sequence || source !== this.audio.src || error?.name === 'AbortError')
          return;
        this.clearWaveLoadTimer();
        this.loading = false;
        this.playing = false;
        this.change();
        if (error?.name === 'NotAllowedError') {
          this.dispatchEvent(
            new CustomEvent('playererror', {
              detail: 'Нажмите воспроизведение ещё раз, чтобы браузер разрешил звук.',
            }),
          );
        }
      });
    }
  }

  schedulePrefetch() {
    if (!this.onPrefetch || this.prefetchedSequence === this.sequence || !this.queue.length) return;
    this.clearPrefetchTimer();
    const seq = this.sequence;
    const run = () => {
      this.prefetchTimer = undefined;
      if (seq !== this.sequence || (!this.playing && !this.loading)) return;
      const upcoming = [];
      const len = this.queue.length;
      const count = !this.context && this.repeat === 'one' ? 0 : 6;
      for (let offset = 1; offset <= count && offset < len; offset++) {
        const idx = this.index + offset;
        if (idx < len) {
          upcoming.push(this.queue[idx]);
        } else if (!this.context && this.repeat === 'all') {
          const wrapped = idx % len;
          if (wrapped !== this.index) upcoming.push(this.queue[wrapped]);
        }
      }
      this.prefetchedSequence = seq;
      try {
        this.onPrefetch(upcoming, this.nativeActive);
      } catch {
        /* Ignore prefetch callback errors. */
      }
    };
    if (PREFETCH_DELAY_MS <= 0) run();
    else this.prefetchTimer = setTimeout(run, PREFETCH_DELAY_MS);
  }

  clearPrefetchTimer() {
    clearTimeout(this.prefetchTimer);
    this.prefetchTimer = undefined;
  }

  watchWaveLoad() {
    if (
      !this.context ||
      !this.current ||
      !this.loading ||
      this.audio.paused ||
      this.pendingSeek !== undefined ||
      this.waveLoadTimer !== undefined
    )
      return;
    this.waveLoadTimer = setTimeout(() => {
      this.waveLoadTimer = undefined;
      this.audio.pause();
      this.audio.removeAttribute('src');
      this.audio.load();
      this.unavailable('Трек не успел загрузиться. Переходим к следующему.');
    }, WAVE_LOAD_TIMEOUT_MS);
  }

  clearWaveLoadTimer() {
    clearTimeout(this.waveLoadTimer);
    this.waveLoadTimer = undefined;
  }

  unavailable(message) {
    this.clearWaveLoadTimer();
    this.clearPrefetchTimer();
    this.loading = false;
    this.playing = false;
    this.mode = 'unavailable';
    this.change();
    this.mediaState();
    if (this.errorSequence === this.sequence) return;
    this.errorSequence = this.sequence;
    this.dispatchEvent(new CustomEvent('playererror', { detail: message }));
  }

  canAutoSkipAfterError() {
    if (this.queue.length <= 1) return false;
    const nextIdx = nextIndex(
      this.index,
      this.queue.length,
      this.context ? 'off' : this.repeat,
      false,
      true,
    );
    return nextIdx !== null && nextIdx !== this.index;
  }

  connectVisualAudio() {
    const currentId = getTrackId(this.current);
    if (
      this.offlineSource?.(currentId) ||
      this.connectingAudio ||
      typeof AudioContext === 'undefined'
    )
      return;
    this.connectingAudio = true;
    try {
      const context = (this.audioContext ??= new AudioContext());
      void context
        .resume()
        .then(() => {
          if (context.state !== 'running' || this.analyser) return;
          const analyser = context.createAnalyser();
          analyser.fftSize = 1024;
          analyser.smoothingTimeConstant = 0.48;
          this.mixer = context.createGain();
          this.mixer.connect(analyser);
          analyser.connect(context.destination);
          this.analyser = analyser;
          this.frequencies = new Uint8Array(analyser.frequencyBinCount);
          this.attachAudio(this.audio);
          if (this.spare) this.attachAudio(this.spare);
          this.applyVolumes();
        })
        .catch(() => {
          /* Regular media playback stays available if Web Audio is denied. */
        })
        .finally(() => {
          this.connectingAudio = false;
        });
    } catch {
      this.connectingAudio = false;
    }
  }

  visualAudio() {
    if (this.nativeActive) {
      return this.playing
        ? { ...this.nativeSpectrum }
        : { bass: 0, mids: 0, highs: 0, pulse: 0, pace: 0 };
    }
    if (
      !this.playing ||
      !this.analyser ||
      !this.frequencies ||
      this.audioContext?.state !== 'running'
    ) {
      return { bass: 0, mids: 0, highs: 0, pulse: 0, pace: 0 };
    }
    this.analyser.getByteFrequencyData(this.frequencies);
    const binHz = this.audioContext.sampleRate / this.analyser.fftSize;
    const bassEnd = Math.max(3, Math.round(210 / binHz));
    const midEnd = Math.min(this.frequencies.length, Math.round(2200 / binHz));
    const highEnd = Math.min(this.frequencies.length, Math.round(9500 / binHz));
    const meanLevel = (start, end) => {
      if (end <= start) return 0;
      let sum = 0;
      for (let i = start; i < end; i++) sum += this.frequencies[i];
      return Math.pow(sum / ((end - start) * 255), 1.3);
    };
    const bass = meanLevel(1, bassEnd);
    const mids = meanLevel(bassEnd, midEnd);
    const highs = meanLevel(midEnd, highEnd);
    const rhythm = bass * 0.56 + mids * 0.28 + highs * 0.16;
    const now = performance.now();
    const since = now - this.lastBeat;
    if (rhythm > 0.16 && rhythm > this.rhythmBaseline + 0.047 && since > 220) {
      if (this.lastBeat && since < 950) {
        this.beatInterval = this.beatInterval ? 0.7 * this.beatInterval + 0.3 * since : since;
      }
      this.lastBeat = now;
    }
    this.rhythmBaseline += (rhythm - this.rhythmBaseline) * 0.16;
    return {
      bass,
      mids,
      highs,
      pulse: this.lastBeat ? Math.exp(-(now - this.lastBeat) / 125) : 0,
      pace:
        this.beatInterval && since < 1500
          ? Math.max(0, Math.min(1, (680 - this.beatInterval) / 410))
          : 0,
    };
  }

  attachAudio(audio) {
    const context = this.audioContext;
    if (!context || !this.mixer || this.audioGains.has(audio)) return;
    try {
      const gain = context.createGain();
      context.createMediaElementSource(audio).connect(gain);
      gain.connect(this.mixer);
      this.audioGains.set(audio, gain);
    } catch {
      /* Fallback to element volume if MediaElementSource cannot attach. */
    }
  }

  resolveStreamUrl(track, refresh = false) {
    if (!track) return '';
    const id = getTrackId(track);
    const offline = this.offlineSource?.(id);
    if (offline) return offline;
    if (track.stream_url) return track.stream_url;
    if (
      track.source === 'local' ||
      (track.job_id && !refresh && this.isDownloaded?.(track.job_id))
    ) {
      return `/api/stream/${encodeURIComponent(track.job_id || id)}`;
    }
    const params = new URLSearchParams();
    params.set('mode', 'listener');
    if (refresh) params.set('refresh', '1');
    if (track.title) params.set('title', track.title);
    if (track.artist) params.set('artist', track.artist);
    const dur = getTrackDuration(track);
    if (dur > 0) params.set('duration', String(dur));
    if (track.source_url) params.set('source_url', track.source_url);
    const qs = params.toString();
    return `/api/music/stream/${encodeURIComponent(id)}${qs ? `?${qs}` : ''}`;
  }

  scheduleFullBuffer() {
    if (
      this.fullBlob ||
      this.fullRequest ||
      this.seekObjectUrl ||
      this.nativeActive ||
      this.remote ||
      !this.current ||
      this.offlineSource?.(getTrackId(this.current)) ||
      typeof window === 'undefined'
    )
      return;
    clearTimeout(this.fullTimer);
    const audio = this.audio;
    const seq = this.sequence;
    this.fullTimer = setTimeout(async () => {
      if (
        this.sequence !== seq ||
        audio !== this.audio ||
        audio.paused ||
        this.seekDownload ||
        this.seekObjectUrl ||
        this.nativeActive ||
        this.remote
      )
        return;
      const url = new URL(audio.src, location.href);
      if (url.origin !== location.origin || !url.pathname.startsWith('/api/')) return;
      const controller = new AbortController();
      this.fullRequest = controller;
      try {
        const response = await fetch(url, { signal: controller.signal });
        if (
          response.status !== 200 ||
          !response.headers.get('Content-Type')?.startsWith('audio/') ||
          Number(response.headers.get('Content-Length')) > 80 * 1024 * 1024
        )
          return;
        const blob = await response.blob();
        if (
          !blob.size ||
          controller.signal.aborted ||
          this.sequence !== seq ||
          audio !== this.audio
        )
          return;
        // Do not reload the element while playing. Use the complete blob on the next seek.
        this.fullBlob = blob;
        this.dispatchEvent(new Event('bufferprogress'));
      } catch {
        // Playback continues on the original stream.
      } finally {
        if (this.fullRequest === controller) this.fullRequest = undefined;
      }
    }, FULL_BUFFER_DELAY_MS);
  }

  clearSeek() {
    this.nativeSeekTarget = undefined;
    this.nativeSeekLockUntil = 0;
    clearTimeout(this.fullTimer);
    this.fullRequest?.abort();
    this.fullRequest = undefined;
    this.fullBlob = undefined;
    this.seekDownload?.abort();
    this.seekDownload = undefined;
    if (this.seekObjectUrl) URL.revokeObjectURL(this.seekObjectUrl);
    this.seekObjectUrl = undefined;
    this.pendingSeek = undefined;
    this.seekingTo = undefined;
  }

  applyPendingSeek() {
    const target = this.pendingSeek;
    if (
      target === undefined ||
      this.seekingTo === target ||
      this.seekDownload ||
      (this.audio.readyState === 0 && !Number.isFinite(this.audio.duration))
    ) {
      return;
    }
    if (this.fullBlob && !this.seekObjectUrl) {
      const playing = !this.audio.paused || this.resumeAfterSeek;
      this.seekObjectUrl = URL.createObjectURL(this.fullBlob);
      this.audio.pause();
      this.audio.src = this.seekObjectUrl;
      if (playing) {
        if (target > 0.25) {
          this.resumeAfterSeek = true;
          this.audio.load();
        } else {
          this.resume();
        }
      }
      return;
    }
    const { seekable, duration } = this.audio;
    const isLocalRangeStream =
      typeof this.audio.src === 'string' &&
      (this.audio.src.includes('/api/music/stream/') || this.audio.src.includes('/api/stream/'));
    let canSeek = Boolean(
      this.seekObjectUrl ||
      this.offlineSource?.(getTrackId(this.current)) ||
      !seekable ||
      (isLocalRangeStream && Number.isFinite(duration) && duration > 0),
    );
    for (let index = 0; seekable && index < seekable.length; index++) {
      if (target >= seekable.start(index) && target <= seekable.end(index) + 0.3) canSeek = true;
    }
    if (!canSeek || !Number.isFinite(duration)) {
      this.downloadForSeek();
      return;
    }
    const position = Math.min(target, duration);
    if (Math.abs(this.audio.currentTime - position) < 0.01) {
      this.pendingSeek = undefined;
      return;
    }
    this.pendingSeek = position;
    this.seekingTo = position;
    this.audio.currentTime = position;
    if (!this.audio.seeking && Math.abs(this.audio.currentTime - position) < 0.01) {
      this.pendingSeek = undefined;
      this.seekingTo = undefined;
    }
  }

  downloadForSeek() {
    const track = this.current;
    if (
      !track ||
      this.remote ||
      this.seekDownload ||
      this.seekObjectUrl ||
      this.offlineSource?.(getTrackId(track))
    )
      return;
    this.fullRequest?.abort();
    const controller = new AbortController();
    const audio = this.audio;
    const resume = !audio.paused || audio.ended || (this.loading && !this.playing);
    this.seekDownload = controller;
    this.change();
    const signal =
      typeof AbortSignal !== 'undefined' && typeof AbortSignal.any === 'function'
        ? AbortSignal.any([controller.signal, AbortSignal.timeout(45000)])
        : controller.signal;
    void fetch(this.resolveStreamUrl(track, false), { signal })
      .then(async (response) => {
        if (!response.ok || !response.headers.get('Content-Type')?.startsWith('audio/')) {
          throw new Error('Audio unavailable');
        }
        const body = await response.blob();
        if (controller.signal.aborted) return;
        this.seekObjectUrl = URL.createObjectURL(body);
        const shouldPlay = !audio.paused || this.resumeAfterSeek || (resume && audio.ended);
        this.seekingTo = undefined;
        audio.pause();
        audio.src = this.seekObjectUrl;
        this.seekDownload = undefined;
        if (shouldPlay) {
          if ((this.pendingSeek ?? 0) > 0.25) {
            this.resumeAfterSeek = true;
            audio.load();
          } else {
            this.resume();
          }
        }
      })
      .catch(() => {
        if (controller.signal.aborted) return;
        this.seekDownload = undefined;
        this.pendingSeek = undefined;
        this.seekingTo = undefined;
        this.change();
        this.tick();
        this.dispatchEvent(
          new CustomEvent('playbacknotice', {
            detail: 'Не удалось загрузить выбранный участок трека.',
          }),
        );
      });
  }

  applyVolumes(progress = 0) {
    const set = (audio, level) => {
      const clamped = Math.max(0, Math.min(1, level * this.masterVolume));
      const gain = this.audioGains.get(audio);
      if (gain) {
        audio.volume = 1;
        gain.gain.value = clamped;
      } else {
        audio.volume = clamped;
      }
    };
    set(this.audio, 1 - progress);
    if (this.spare) set(this.spare, progress);
  }

  setCrossfade(seconds) {
    this.fadeSeconds = Math.max(0, Math.min(8, Math.round(seconds * 2) / 2 || 0));
    if (this.nativeAvailable) {
      void this.nativeAudio?.setCrossfade?.(this.fadeSeconds).catch(() => {});
    }
    if (this.fadeSeconds > 0 && this.playing && !this.nativeActive) this.connectVisualAudio();
    this.cancelCrossfade();
    this.updateCrossfade();
  }

  followingIndex() {
    return nextIndex(
      this.index,
      this.queue.length,
      this.context ? 'off' : this.repeat,
      false,
      true,
    );
  }

  updateCrossfade() {
    if (this.nativeActive) return;
    if (this.fade) {
      const progress = Math.min(1, Math.max(0, this.audio.currentTime / this.fade.duration));
      this.applyVolumes(1 - progress);
      if (progress >= 1 || this.spare.ended) this.cancelCrossfade();
      else if (!this.fadeFrame && typeof requestAnimationFrame === 'function') {
        this.fadeFrame = requestAnimationFrame(() => {
          this.fadeFrame = 0;
          this.updateCrossfade();
        });
      }
      return;
    }
    if (this.pendingSeek !== undefined || !this.playing || this.audio.paused || this.audio.seeking)
      return;
    const index = this.followingIndex();
    const track = index === null || index === this.index ? undefined : this.queue[index];
    if (!track) {
      if (this.prepared) this.cancelCrossfade();
      return;
    }
    const nextId = getTrackId(track);
    if (this.prepared && this.prepared.trackId !== nextId) this.cancelCrossfade();
    const duration =
      Number.isFinite(this.audio.duration) && this.audio.duration + 4 >= this.duration
        ? this.audio.duration
        : this.duration;
    const remaining = duration - this.audio.currentTime;
    const threshold = Math.max(25, this.fadeSeconds + 18);

    if (!this.prepared && Number.isFinite(remaining) && remaining <= threshold && remaining > 0) {
      if (!this.spare) {
        this.spare = new Audio();
        this.spare.preload = 'auto';
        this.bindAudio(this.spare);
        this.attachAudio(this.spare);
      }
      this.prepared = { audio: this.spare, trackId: nextId, starting: false, failed: false };
      this.applyVolumes();
      this.spare.src = this.resolveStreamUrl(track, false);
      this.spare.load();
    }

    const prepared = this.prepared;
    if (!this.fadeSeconds || !prepared || prepared.failed || !Number.isFinite(remaining)) return;

    if (
      prepared.starting ||
      remaining > this.fadeSeconds ||
      remaining < 0.3 ||
      prepared.audio.readyState < 3
    )
      return;
    prepared.starting = true;
    void prepared.audio
      .play()
      .then(() => {
        if (this.prepared !== prepared || prepared.failed) return;
        if (this.audio.paused || this.audio.ended) {
          this.cancelCrossfade();
          return;
        }
        const left = duration - this.audio.currentTime;
        if (left < 0.15) {
          this.cancelCrossfade();
          return;
        }
        const next = this.followingIndex();
        if (getTrackId(this.queue[next]) !== prepared.trackId) {
          this.cancelCrossfade();
          return;
        }
        this.commitCrossfade(next, left);
        this.updateCrossfade();
      })
      .catch(() => {
        if (this.prepared === prepared) {
          prepared.failed = true;
          this.fade = undefined;
          prepared.audio.pause();
          this.applyVolumes();
        }
      });
  }

  cancelCrossfade() {
    if (this.fade && this.spare) {
      this.spare.pause();
      this.spare.removeAttribute('src');
      this.spare.load();
    }
    const prepared = this.prepared;
    this.prepared = undefined;
    this.fade = undefined;
    if (this.fadeFrame) {
      cancelAnimationFrame(this.fadeFrame);
      this.fadeFrame = 0;
    }
    if (prepared) {
      prepared.audio.pause();
      prepared.audio.removeAttribute('src');
      prepared.audio.load();
    }
    this.applyVolumes();
  }

  commitCrossfade(index, duration) {
    this.queueUndo = null;
    const endedTrack = this.current;
    this.finish(true);
    this.clearWaveLoadTimer();
    this.clearPrefetchTimer();
    this.clearSeek();
    this.index = index;
    if (this.nativeActive) {
      this.nativeTime = 0;
      this.nativeDuration = getTrackDuration(this.current);
      this.nativeBuffered = 0;
      this.nativePreparingId = '';
      this.nativePreloadedId = '';
      this.nativePreloadFails?.clear?.();
      this.nativeCrossfadeTriggered = false;
      this.nativeEndedHandled = false;
    } else {
      this.spare = this.audio;
      this.audio = this.prepared.audio;
      this.prepared = undefined;
      this.fade = { duration };
      this.applyVolumes(1);
    }
    void this.enrichCurrentCredits(this.current);
    this.lastTransition = {
      kind: 'crossfade',
      from: endedTrack,
      to: this.current,
      durationMs: Math.round(duration * 1000),
    };
    this.sequence++;
    this.retryCount = 0;
    this.retryTime = 0;
    this.resumeAfterSeek = false;
    this.pendingSeek = undefined;
    this.restoredPosition = undefined;
    this.mode = 'full';
    this.playing = true;
    this.loading = false;
    this.dispatchEvent(new CustomEvent('ended', { detail: endedTrack }));
    this.announceTrack(this.queue[index]);
    if (!this.nativeActive) this.scheduleFullBuffer();
    this.mediaState();
    this.dispatchEvent(new Event('playing'));
    this.schedulePrefetch();
    this.tick();
    return true;
  }

  pause() {
    this.resumeAfterSeek = false;
    if (this.remote) {
      if (this.remote.playing) this.remoteControl?.('toggle');
      return;
    }
    this.clearWaveLoadTimer();
    this.clearPrefetchTimer();
    this.cancelCrossfade();
    if (this.nativeActive) {
      this.nativeWantedPlay = false;
      this.playing = false;
      this.loading = false;
      void this.nativeAudio?.pause?.().catch(() => {});
      this.change();
      this.mediaState();
      this.dispatchEvent(new Event('pause'));
      return;
    }
    this.audio.pause();
  }

  toggle() {
    if (this.remote) {
      this.remoteControl?.('toggle');
      return;
    }
    if (this.current) {
      if (this.nativeActive) {
        if (this.nativeWantedPlay) this.pause();
        else this.resume();
        return;
      }
      if (this.audio.paused) this.resume();
      else this.pause();
    }
  }

  next(ended = false, feedback = true) {
    if (this.remote) {
      if (!ended) this.remoteControl?.('next');
      return;
    }
    if (feedback) this.finish(ended, !ended);
    else this.finished = true;
    const index = nextIndex(
      this.index,
      this.queue.length,
      this.context ? 'off' : this.repeat,
      false,
      ended,
    );
    if (index === null) {
      this.clearWaveLoadTimer();
      this.clearPrefetchTimer();
      this.cancelCrossfade();
      this.audio.pause();
      this.playing = false;
      this.loading = false;
      this.change();
      this.mediaState();
      if (this.context) this.dispatchEvent(new Event('waveend'));
      return;
    }
    this.index = index;
    this.load(true, 0, true);
  }

  // All manual edits replace the queue atomically. Never reload the audible track.
  queueChanged() {
    const next = this.queue[this.followingIndex()];
    const id = getTrackId(next);
    if ((this.nativePreparingId && this.nativePreparingId !== id) ||
        (this.nativePreloadedId && this.nativePreloadedId !== id)) {
      this.queueToken = crypto.randomUUID();
      this.nativePreparingId = this.nativePreloadedId = '';
      this.nativePendingFade = undefined;
      this.nativeCrossfadeTriggered = false;
      void this.nativeAudio?.preload?.({ trackId: '', streamUrl: '' }).catch(() => {});
    }
    if (this.nativeActive) this.updateNativeCrossfade();
    if (this.prepared && this.prepared.trackId !== getTrackId(next)) this.cancelCrossfade();
    this.clearPrefetchTimer();
    this.prefetchedSequence = -1;
    if (this.playing) this.schedulePrefetch();
    this.updateCrossfade();
    this.change();
  }

  get canEditQueue() {
    return !this.remote && !this.context;
  }

  editUpcoming(upcoming, originalOrder) {
    this.queueUndo = { queue: this.queue, originalOrder: this.originalOrder };
    this.queue = [...this.queue.slice(0, this.index + 1), ...upcoming];
    this.originalOrder = this.shuffle ? originalOrder : [...this.queue];
    this.queueChanged();
    return true;
  }

  enqueueTrack(track, next = false) {
    const id = getTrackId(track);
    if (this.context === 'wave') return this.enqueueTracks([track], next) > 0;
    if (!this.canEditQueue || !id) return false;
    if (!this.current) {
      this.restore(track, [track]);
      return true;
    }
    if (getTrackId(this.current) === id) return false;
    const upcoming = this.queue.slice(this.index + 1);
    const index = upcoming.findIndex((item) => getTrackId(item) === id);
    if (index >= 0 && (!next || index === 0)) return false;
    // A replay of an earlier song gets its own occurrence in the original order.
    const item = index < 0 ? { ...track } : upcoming.splice(index, 1)[0];
    const order = this.originalOrder.filter((t) => t !== item);
    if (next) {
      upcoming.unshift(item);
      const pending = new Set(upcoming);
      const at = order.findIndex((t) => pending.has(t));
      order.splice(at < 0 ? order.length : at, 0, item);
    } else {
      upcoming.push(item);
      order.push(item);
    }
    return this.editUpcoming(upcoming, order);
  }

  enqueueTracks(tracks, next = false) {
    if (this.remote || !Array.isArray(tracks)) return 0;
    const currentId = getTrackId(this.current);
    const seen = new Set();
    const filteredItems = [];
    for (const track of tracks) {
      const id = getTrackId(track);
      if (!id || id === currentId || seen.has(id)) continue;
      seen.add(id);
      filteredItems.push({ ...track });
    }
    if (!filteredItems.length) return 0;
    if (!this.current) {
      this.play(filteredItems[0], filteredItems);
      return filteredItems.length;
    }
    // Keep listener choices when a filter replaces automatic recommendations.
    if (this.context === 'wave') {
      for (const track of filteredItems) track.manualQueueEntry = true;
    } else {
      this.context = undefined;
    }
    const removed = new Set();
    const filteredUpcoming = this.queue.slice(this.index + 1).filter((track) => {
      if (!seen.has(getTrackId(track))) return true;
      removed.add(track);
      return false;
    });

    const nextUpcoming = next
      ? [...filteredItems, ...filteredUpcoming]
      : [...filteredUpcoming, ...filteredItems];
    const order = this.originalOrder.filter((t) => !removed.has(t));
    if (next) {
      const pendingSet = new Set(filteredUpcoming);
      const at = order.findIndex((t) => pendingSet.has(t));
      order.splice(at < 0 ? order.length : at, 0, ...filteredItems);
    } else {
      order.push(...filteredItems);
    }
    this.editUpcoming(nextUpcoming, order);
    return filteredItems.length;
  }

  moveQueued(from, to) {
    if (
      !this.canEditQueue ||
      !Number.isInteger(from) ||
      !Number.isInteger(to) ||
      from <= this.index ||
      to <= this.index ||
      from === to ||
      !this.queue[from] ||
      !this.queue[to]
    )
      return false;
    const upcoming = this.queue.slice(this.index + 1);
    const [item] = upcoming.splice(from - this.index - 1, 1);
    upcoming.splice(to - this.index - 1, 0, item);
    const order = this.originalOrder.filter((t) => t !== item);
    order.splice(order.indexOf(this.queue[to]) + Number(from < to), 0, item);
    return this.editUpcoming(upcoming, order);
  }

  removeQueued(index) {
    if (!this.canEditQueue || !Number.isInteger(index) || index <= this.index || !this.queue[index])
      return false;
    const upcoming = this.queue.slice(this.index + 1);
    const [item] = upcoming.splice(index - this.index - 1, 1);
    return this.editUpcoming(
      upcoming,
      this.originalOrder.filter((t) => t !== item),
    );
  }

  clearUpcoming() {
    if (!this.canEditQueue || this.index + 1 >= this.queue.length) return false;
    const removed = new Set(this.queue.slice(this.index + 1));
    return this.editUpcoming(
      [],
      this.originalOrder.filter((t) => !removed.has(t)),
    );
  }

  undoQueueEdit() {
    if (!this.queueUndo || this.remote || (!this.canEditQueue && this.context !== 'wave')) return false;
    this.queue = this.queueUndo.queue;
    this.originalOrder = this.queueUndo.originalOrder;
    this.queueUndo = null;
    this.queueChanged();
    return true;
  }

  playQueued(index) {
    if (this.remote) {
      this.remoteControl?.('queued', index);
      return;
    }
    if (!Number.isInteger(index) || index < 0 || !this.queue[index]) return;
    if (index === this.index) {
      if (this.mode === 'unavailable') {
        const curId = getTrackId(this.queue[index]);
        if (curId) this.unavailableIds.delete(curId);
        this.consecutiveErrors = 0;
        if (this.restoredPosition !== undefined) this.resume();
        else this.load(true, 0, false);
        return;
      }
      this.toggle();
      return;
    }
    const targetId = getTrackId(this.queue[index]);
    if (targetId) this.unavailableIds.delete(targetId);
    this.consecutiveErrors = 0;
    this.finish(false);
    this.index = index;
    this.load(true, 0, true);
  }

  previous(restartCurrent = true) {
    if (this.remote) {
      this.remoteControl?.('previous', restartCurrent ? 1 : 0);
      return;
    }
    if (restartCurrent && this.time > 3) {
      this.seek(0);
      return;
    }
    if (this.index > 0) {
      this.finish(false);
      this.index--;
      this.load();
    } else {
      this.seek(0);
    }
  }

  seek(time) {
    if (!Number.isFinite(time)) return;
    if (this.remote) {
      this.remoteControl?.('seek', time);
      return;
    }
    if (!this.current) return;
    if (this.restoredPosition !== undefined) {
      this.restoredPosition = Math.max(0, Math.min(this.duration, time));
      this.tick();
      this.dispatchEvent(new Event('resume-position'));
      return;
    }
    if (this.nativeActive) {
      const clamped = Math.max(0, Math.min(this.duration || time, time));
      this.confirmedPosition = clamped;
      this.nativeTime = clamped;
      this.nativeSeekTarget = clamped;
      this.nativeSeekLockUntil = performance.now() + 2000;
      this.nativeCrossfadeTriggered = false;
      if (this.nativePendingStart) this.nativePendingPosition = clamped;
      else void this.nativeAudio?.seek?.(clamped).catch(() => {});
      this.listening.anchor(clamped, performance.now());
      this.tick();
      this.dispatchEvent(new Event('seeked'));
      return;
    }
    this.confirmedPosition = this.pendingSeek = Math.max(0, Math.min(this.duration || time, time));
    this.applyPendingSeek();
    this.tick();
  }

  setVolume(value) {
    if (this.remote) {
      this.remoteControl?.('volume', value);
      return;
    }
    const volume = Math.max(0, Math.min(1, Number(value) || 0));
    if (volume === this.masterVolume) return;
    this.masterVolume = volume;
    if (this.nativeAvailable && this.nativeAudio?.setVolume) {
      if (this._volInFlight) {
        this._volPending = volume;
      } else {
        const flush = (v) => {
          this._volInFlight = true;
          Promise.resolve(this.nativeAudio.setVolume(v))
            .catch(() => {})
            .finally(() => {
              const next = this._volPending;
              this._volPending = null;
              if (next !== null && next !== v) {
                flush(next);
              } else {
                this._volInFlight = false;
              }
            });
        };
        flush(volume);
      }
    }
    if (this.fade) this.updateCrossfade();
    else this.applyVolumes();
    this.dispatchEvent(new CustomEvent('change', { detail: { reason: 'volume' } }));
  }

  toggleRepeat() {
    if (this.remote) {
      this.remoteControl?.('repeat');
      return;
    }
    this.repeat = this.repeat === 'off' ? 'all' : this.repeat === 'all' ? 'one' : 'off';
    this.queueChanged();
  }

  toggleShuffle() {
    if (this.remote) {
      this.remoteControl?.('shuffle');
      return;
    }
    if (this.context) return;
    this.queueUndo = null;
    this.shuffle = !this.shuffle;
    if (this.shuffle) {
      this.queue = [...this.queue];
      this.shuffleAhead();
    } else {
      const order = new Map(this.originalOrder.map((track, idx) => [track, idx]));
      const remaining = this.queue
        .slice(this.index + 1)
        .sort((a, b) => (order.get(a) ?? 0) - (order.get(b) ?? 0));
      this.queue = [...this.queue.slice(0, this.index + 1), ...remaining];
    }
    this.queueChanged();
  }

  shuffleAhead() {
    for (let index = this.queue.length - 1; index > this.index + 1; index--) {
      const other = this.index + 1 + Math.floor(Math.random() * (index - this.index));
      [this.queue[index], this.queue[other]] = [this.queue[other], this.queue[index]];
    }
  }

  change() {
    this.dispatchEvent(new Event('change'));
  }

  tick() {
    const isPlayingNow = this.nativeActive ? this.playing : !this.audio.paused;
    const isSeekingNow = this.nativeActive ? false : this.audio.seeking;
    this.listening.sample(this.time, performance.now(), isPlayingNow, isSeekingNow);
    if (isPlayingNow && !isSeekingNow && this.pendingSeek === undefined && this.time > 0) {
      this.confirmedPosition = this.time;
    }
    this.dispatchEvent(new Event('timeupdate'));
    this.dispatchEvent(new Event('tick'));
  }

  finish(ended, manual = !ended) {
    if (!this.current || this.finished) return;
    this.tick();
    this.finished = true;
    const dur = getTrackDuration(this.current) || this.duration;
    const ratio = this.listening.ratio(dur);
    const secs = this.listening.seconds;
    if (this.mode !== 'full' || secs < 0.5) return;
    if (ratio >= 0.8) {
      this.reaction('completed');
    } else if (ratio >= 0.7 || (ended && ratio >= 0.5)) {
      this.reaction('played');
    } else if (manual && secs < 10 && ratio < 0.33) {
      this.reaction('early_skip');
    } else if (manual && ratio < 0.7) {
      this.reaction('mid_skip');
    }
  }

  reaction(action) {
    if (this.current) {
      this.dispatchEvent(
        new CustomEvent('reaction', {
          detail: {
            track_id: getTrackId(this.current),
            run_id: this.runId,
            action,
            listen_ratio: this.listening.ratio(getTrackDuration(this.current)),
            listened_sec: this.listening.seconds,
            session_id: this.context,
          },
        }),
      );
    }
  }

  resetWaveRecommendations() {
    if (this.context !== 'wave' || !this.current) return;
    const manual = this.queue.slice(this.index + 1).filter((t) => t.manualQueueEntry);
    this.replaceAhead([this.current, ...manual]);
  }

  appendWaveTracks(moreTracks = []) {
    if (!Array.isArray(moreTracks) || !moreTracks.length) return 0;
    const existingIds = new Set(this.queue.slice(Math.max(0, this.index - 15)).map(getTrackId));
    const unique = moreTracks.filter((t) => {
      const id = getTrackId(t);
      if (!id || existingIds.has(id)) return false;
      existingIds.add(id);
      return true;
    });
    if (!unique.length) return 0;
    this.queue = [...this.queue, ...unique];
    this.originalOrder = [...this.originalOrder, ...unique];
    this.queueChanged();
    return unique.length;
  }

  replaceAhead(list) {
    const current = this.current;
    if (!current || !list?.length || getTrackId(list[0]) !== getTrackId(current)) return;
    const before = this.queue.slice(Math.max(0, this.index - 10), this.index);
    this.queue = [...before, ...list];
    this.index = before.length;
    this.queueUndo = null;
    this.originalOrder = [...this.queue];
    this.queueChanged();
  }

  mediaState() {
    if ('mediaSession' in navigator) {
      navigator.mediaSession.playbackState = this.playing ? 'playing' : 'paused';
    }
  }
}
