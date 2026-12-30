// The desktop server uses a random port. A backend copy keeps UI state stable
// across launches; localStorage remains a synchronous mirror for UI modules.
const keys = new Set([
  'workspace-state',
  'page-scrolls',
  'playback-listener',
  'history-paused-listener',
  'repeat',
  'shuffle',
  'volume',
  'intro-complete',
  'seek-step',
  'sidebar-collapsed',
  'music-crossfade',
  'catalog-sources',
  'wave-sources',
  'wave-settings',
  'genius-api-token',
  'custom-hotkeys',
  'window-bounds',
]);
const original = Storage.prototype.setItem;
let snapshot = {},
  timer,
  chain = Promise.resolve(),
  loaded = false,
  warned = false;
let restoring = false;
let switching = false;
let profile = '';
function clearMirror() {
  for (const key of keys) localStorage.removeItem(key);
  localStorage.removeItem('ym.offline_mode');
  localStorage.removeItem('ym.lyrics_offset.v1');
  sessionStorage.removeItem('yoump3-restore-notice');
}
window.yoump3ProfileChanged = () => {
  if (switching) return;
  switching = restoring = true;
  clearTimeout(timer);
  document.documentElement.style.visibility = 'hidden';
  window.dispatchEvent(new Event('yoump3-profile-changing'));
  try {
    clearMirror();
  } finally {
    location.replace(location.pathname);
  }
};

// Pin API requests to the library this document opened, including delayed saves.
const request = window.fetch.bind(window);
window.fetch = async (input, init) => {
  const url = new URL(input instanceof Request ? input.url : input, location.href);
  if (url.origin !== location.origin || !url.pathname.startsWith('/api/'))
    return request(input, init);
  if (switching) throw new DOMException('Аккаунт изменился', 'AbortError');
  const headers = new Headers(
    init?.headers ?? (input instanceof Request ? input.headers : undefined),
  );
  if (profile) headers.set('X-YouMP3-Profile', profile);
  const response = await request(input, { ...init, headers });
  const epoch = response.headers.get('x-yoump3-profile');
  if (response.headers.has('x-yoump3-profile-changed') || (profile && epoch && profile !== epoch)) {
    window.yoump3ProfileChanged();
    throw new DOMException('Аккаунт изменился', 'AbortError');
  }
  if (epoch) profile = epoch;
  return response;
};
async function remotePreferences() {
  const response = await fetch('/api/preferences');
  if (!response.ok) throw Error('Preferences unavailable');
  const value = await response.json();
  if (!value || typeof value !== 'object' || Array.isArray(value))
    throw Error('Invalid preferences');
  return value;
}
window.refreshMusicPreferences = async () => {
  const keys = ['wave-settings', 'wave-sources', 'history-paused-listener'];
  const before = { ...snapshot };
  const remote = await remotePreferences();
  if (switching || restoring) return;
  let changed = false;
  for (const key of keys) {
    if (typeof remote[key] !== 'string' || snapshot[key] !== before[key] || snapshot[key] === remote[key]) continue;
    snapshot[key] = remote[key];
    original.call(localStorage, key, remote[key]);
    changed = true;
  }
  if (changed) window.dispatchEvent(new Event('cloud-tuning'));
};
function mirror(values) {
  for (const [key, value] of Object.entries(values))
    if (keys.has(key) && typeof value === 'string') original.call(localStorage, key, value);
}
window.yoump3ReloadPreferences = async () => {
  snapshot = await remotePreferences();
  mirror(snapshot);
  loaded = true;
};
try {
  for (const key of keys) localStorage.removeItem(key);
  await window.yoump3ReloadPreferences();
} catch {}
// During a desktop restore the server replaces the preferences file. The old
// renderer must not send its stale player position over the restored session.
window.yoump3Restoring = (active) => {
  if (switching) return;
  restoring = active;
  clearTimeout(timer);
  if (!active) timer = setTimeout(flush, 1200);
};
function flush() {
  clearTimeout(timer);
  if (restoring) return chain;
  chain = chain
    .catch(() => {})
    .then(async () => {
      if (!loaded) {
        const remote = await remotePreferences();
        snapshot = { ...remote, ...snapshot };
        mirror(snapshot);
        loaded = true;
      }
      const body = JSON.stringify(snapshot);
      const response = await fetch('/api/preferences', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body,
      });
      if (!response.ok) throw Error('Preferences not saved');
      warned = false;
    })
    .catch(() => {
      if (!warned) {
        warned = true;
        window.dispatchEvent(new Event('yoump3-preferences-error'));
      }
      timer = setTimeout(flush, 5000);
    });
  return chain;
}
Storage.prototype.setItem = function (key, value) {
  if (switching && this === localStorage) return;
  original.call(this, key, value);
  if (this === localStorage && keys.has(key) && snapshot[key] !== String(value)) {
    snapshot[key] = String(value);
    clearTimeout(timer);
    timer = setTimeout(flush, 1200);
  }
};
window.yoump3FlushPreferences = flush;
window.addEventListener('pagehide', () => {
  if (restoring) {
    for (const key of keys) localStorage.removeItem(key);
    return;
  }
  window.dispatchEvent(new Event('yoump3-before-pagehide'));
  if (loaded)
    void fetch('/api/preferences', {
      method: 'POST',
      keepalive: true,
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(snapshot),
    }).catch(() => {});
});
