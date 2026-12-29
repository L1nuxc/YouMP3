(function () {
  if (window.desktop || window.top !== window || location.origin !== '__DESKTOP_ORIGIN__') return;
  const post = window.fetch.bind(window);
  const headers = {
    'Content-Type': 'application/json',
    'X-YouMP3-Desktop-Token': '__DESKTOP_TOKEN__',
  };

  async function invoke(cmd, args) {
    const response = await post('/api/desktop/invoke', {
      method: 'POST', headers, mode: 'same-origin', redirect: 'error',
      body: JSON.stringify({ cmd, args: args || {} }),
    });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || cmd);
    return result;
  }

  // POST lets us keep the session secret out of URLs and access logs.
  async function listen() {
    try {
      const response = await post('/api/desktop/events', {
        method: 'POST', headers, mode: 'same-origin', redirect: 'error',
      });
      if (!response.ok) throw new Error('Desktop event stream unavailable');
      const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
      let pending = '';
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        const lines = (pending + value).split('\n');
        pending = lines.pop();
        for (const line of lines) {
          if (!line.startsWith('data:')) continue;
          const [event, data] = JSON.parse(line.slice(5));
          if (event === 'native-state') window.__yoump3NativePlayerState(data);
          if (event === 'media-key') window.__yoump3MediaKey(...data);
          if (event === 'window-maximized') window.__yoump3OnWindowMaximized(data);
          if (event === 'flush-before-exit') window.__yoump3RunFlushBeforeExit();
        }
      }
    } catch (error) {
      console.warn('Desktop events disconnected', error);
    }
    setTimeout(listen, 500);
  }

  var maxCallbacks = [];
  var nativeStateCallbacks = [];
  var mediaKeyCallbacks = [];

  window.__yoump3OnWindowMaximized = function (value) {
    var v = Boolean(value);
    for (var i = 0; i < maxCallbacks.length; i++) {
      try {
        maxCallbacks[i](v);
      } catch (_) {}
    }
  };

  window.__yoump3NativePlayerState = function (snapshot) {
    for (var i = 0; i < nativeStateCallbacks.length; i++) {
      try {
        nativeStateCallbacks[i](snapshot);
      } catch (_) {}
    }
  };

  window.__yoump3MediaKey = function (action, value) {
    for (var i = 0; i < mediaKeyCallbacks.length; i++) {
      try {
        mediaKeyCallbacks[i](action, value);
      } catch (_) {}
    }
  };

  window.__yoump3RunFlushBeforeExit = function () {
    Promise.all([
      typeof window.yoump3FlushGames === 'function' ? window.yoump3FlushGames() : null,
      typeof window.yoump3FlushPreferences === 'function' ? window.yoump3FlushPreferences() : null,
    ])
      .catch(function () {})
      .finally(function () {
        invoke('confirm_exit_flush').catch(function () {});
      });
  };

  Object.defineProperty(window, 'desktop', {
    value: Object.freeze({
      windowControl: function (action) {
        return invoke('window_control', { action: String(action) });
      },
      onWindowMaximized: function (callback) {
        if (typeof callback === 'function') maxCallbacks.push(callback);
      },
      updateState: function () {
        return invoke('updates_state');
      },
      checkUpdate: function () {
        return invoke('updates_check');
      },
      downloadUpdate: function () {
        return invoke('updates_download');
      },
      installUpdate: function () {
        return invoke('updates_install');
      },
      chooseFolder: function () {
        return invoke('choose_folder');
      },
      readClipboard: function () {
        return invoke('clipboard_read');
      },
      writeClipboard: function (text) {
        return invoke('clipboard_write', { text: String(text == null ? '' : text) });
      },
      openSource: function (url) {
        return invoke('open_source', { url: String(url) });
      },
      openAuthUrl: function (url) {
        return invoke('open_auth_url', { url: String(url) });
      },
      fetchGenius: function (req) {
        return invoke('fetch_genius_page', { req: req || {} });
      },
      exportTracks: function (ids) {
        return invoke('export_tracks', { ids: ids });
      },
      showFile: function (id) {
        return invoke('show_file', { id: String(id) });
      },
      createBackup: function () {
        return invoke('backup_create');
      },
      restoreBackup: function () {
        return invoke('backup_restore');
      },
      hideToTray: function (unloadWebview) {
        return invoke('window_hide_to_tray', { unloadWebview: Boolean(unloadWebview) });
      },
      setMinimizeToTray: function (enabled) {
        return invoke('window_set_minimize_to_tray', { enabled: Boolean(enabled) });
      },
      nativeAudio: Object.freeze({
        capabilities: function () {
          return invoke('native_audio_capabilities');
        },
        play: function (req) {
          return invoke('native_audio_play', { req: req });
        },
        preload: function (req) {
          return invoke('native_audio_preload', { req: req });
        },
        crossfade: function (durationSec, trackId) {
          return invoke('native_audio_crossfade', { trackId, durationSec: Number(durationSec) || 0 });
        },
        pause: function () {
          return invoke('native_audio_pause');
        },
        resume: function () {
          return invoke('native_audio_resume');
        },
        stop: function () {
          return invoke('native_audio_stop');
        },
        seek: function (time) {
          return invoke('native_audio_seek', { time: Number(time) || 0 });
        },
        setVolume: function (volume) {
          var v = Number(volume) || 0;
          var ipc = window.__TAURI_INTERNALS__;
          if (ipc && typeof ipc.invoke === 'function') {
            return ipc.invoke('native_audio_set_volume', { volume: v }).catch(function () {
              return invoke('native_audio_set_volume', { volume: v });
            });
          }
          return invoke('native_audio_set_volume', { volume: v });
        },
        setCrossfade: function (seconds) {
          return invoke('native_audio_set_crossfade', { seconds: Number(seconds) || 0 });
        },
        state: function () {
          return invoke('native_audio_state');
        },
        onState: function (cb) {
          if (typeof cb === 'function') nativeStateCallbacks.push(cb);
        },
        onMediaKey: function (cb) {
          if (typeof cb === 'function') mediaKeyCallbacks.push(cb);
        },
      }),
    }),
    configurable: false,
    writable: false,
  });

  void listen();

  // WebView2 can discard Electron's nonstandard CSS property.
  function isInDragRegion(target) {
    var el = target instanceof Element ? target : target && target.parentElement;
    if (!el) return false;
    var interactive = el.closest(
      'button, a, input, textarea, select, option, label, [role="button"], [contenteditable="true"], .window-controls, .volume-group, .player-range, [data-no-drag]',
    );
    if (interactive) return false;
    while (el && el !== document.documentElement) {
      var style = window.getComputedStyle(el);
      var region = style.getPropertyValue('-webkit-app-region').trim() || style.webkitAppRegion || '';
      if (region === 'no-drag') return false;
      if (region === 'drag') return true;
      el = el.parentElement;
    }
    return Boolean(target.closest?.('.titlebar, .expanded-header'));
  }

  document.addEventListener(
    'mousedown',
    function (event) {
      if (event.button !== 0 || event.detail > 1) return;
      if (isInDragRegion(event.target)) {
        const ipc = window.__TAURI_INTERNALS__;
        const drag = () => invoke('window_start_dragging');
        void (ipc ? ipc.invoke('window_start_dragging').catch(drag) : drag()).catch(console.warn);
      }
    },
    true,
  );

  document.addEventListener(
    'dblclick',
    function (event) {
      if (event.button !== 0) return;
      if (isInDragRegion(event.target)) {
        invoke('window_control', { action: 'maximize' }).catch(function () {});
      }
    },
    true,
  );

  // Port of desktop/zoom.cjs shortcuts (Ctrl+=, Ctrl+-, Ctrl+0, range -5..5)
  var zoomLevel = 0;
  document.addEventListener(
    'keydown',
    function (event) {
      if (!event.ctrlKey || event.altKey || event.metaKey) return;
      var change = null;
      if (
        event.code === 'Equal' ||
        event.code === 'NumpadAdd' ||
        event.key === '=' ||
        event.key === '+'
      ) {
        change = 1;
      } else if (
        event.code === 'Minus' ||
        event.code === 'NumpadSubtract' ||
        event.key === '-'
      ) {
        change = -1;
      } else if (event.code === 'Digit0' || event.code === 'Numpad0' || event.key === '0') {
        change = 0;
      } else {
        return;
      }
      event.preventDefault();
      zoomLevel = change === 0 ? 0 : Math.max(-5, Math.min(5, zoomLevel + change));
      var factor = Math.pow(1.2, zoomLevel);
      invoke('window_set_zoom', { factor: factor }).catch(function () {});
    },
    true,
  );

  // Signal main window ready to reveal and close splash after first painted frame.
  var revealed = false;
  function notifyReady() {
    if (revealed) return;
    revealed = true;
    var reveal = function () {
      invoke('reveal_main_window').catch(function () {});
    };
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(function () {
        requestAnimationFrame(reveal);
      });
    } else {
      setTimeout(reveal, 16);
    }
  }
  if (document.readyState === 'complete' || document.readyState === 'interactive') {
    notifyReady();
  } else {
    window.addEventListener('DOMContentLoaded', notifyReady, { once: true });
  }
})();
