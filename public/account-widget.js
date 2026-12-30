const GOOGLE_G_SVG = `<svg width="15" height="15" viewBox="0 0 24 24" aria-hidden="true">
  <path fill="#4285F4" d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92c-.26 1.37-1.04 2.53-2.21 3.31v2.77h3.57c2.08-1.92 3.28-4.74 3.28-8.09z"/>
  <path fill="#34A853" d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84C3.99 20.53 7.7 23 12 23z"/>
  <path fill="#FBBC05" d="M5.84 14.09c-.22-.66-.35-1.36-.35-2.09s.13-1.43.35-2.09V7.07H2.18C1.43 8.55 1 10.22 1 12s.43 3.45 1.18 4.93l3.66-2.84z"/>
  <path fill="#EA4335" d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15C17.45 2.09 14.97 1 12 1 7.7 1 3.99 3.47 2.18 7.07l3.66 2.84c.87-2.6 3.3-4.53 6.16-4.53z"/>
</svg>`;

function esc(value) {
  return String(value ?? '').replace(
    /[&<>"']/g,
    (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c],
  );
}

function formatSyncTime(ts) {
  if (!ts) return 'Ещё не синхронизировано';
  const diffSec = Math.floor((Date.now() - ts) / 1000);
  if (diffSec < 60) return 'Только что';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} мин назад`;
  return new Intl.DateTimeFormat('ru-RU', {
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
  }).format(ts);
}

export function mountAccountWidget({ slot, api, onToast, onSynced }) {
  if (!slot) return null;

  let authState = {
    configured: false,
    signedIn: false,
    user: null,
    status: 'idle',
    lastSyncedAt: null,
    error: '',
  };
  let editingConfig = false;
  let initialized = false;
  let pollTimer = null;
  const settings = document.querySelector('#account-settings-slot');
  let successTimer;
  let syncing = false;

  const pill = document.createElement('button');
  pill.type = 'button';
  pill.className = 'account-widget-pill';
  pill.setAttribute('aria-haspopup', 'dialog');
  pill.setAttribute('aria-expanded', 'false');
  slot.append(pill);

  const popover = document.createElement('section');
  popover.className = 'music-popover account-widget-popover';
  popover.setAttribute('popover', 'auto');
  popover.setAttribute('role', 'dialog');
  popover.setAttribute('aria-label', 'Аккаунт Google');
  document.body.append(popover);

  function renderPill() {
    if (authState.signedIn && authState.user) {
      const name = authState.user.displayName || authState.user.email || 'Google';
      const initial = name.slice(0, 1).toUpperCase();
      const avatar = authState.user.photoURL
        ? `<img src="${esc(authState.user.photoURL)}" alt="" referrerpolicy="no-referrer" />`
        : `<span>${esc(initial)}</span>`;
      const dotClass =
        authState.status === 'syncing'
          ? 'is-syncing'
          : authState.status === 'offline' || authState.status === 'error'
            ? 'is-error'
            : 'is-ok';
      pill.innerHTML = `<span class="aw-avatar">${avatar}<span class="aw-dot ${dotClass}"></span></span><span class="aw-pill-name">${esc(name.split(' ')[0])}</span>`;
      pill.title = `${name} · ${formatSyncTime(authState.lastSyncedAt)}`;
    } else {
      pill.innerHTML = `${GOOGLE_G_SVG}<span class="aw-pill-name">Войти</span>`;
      pill.title = authState.configured ? 'Войти через Google' : 'Подключить Firebase';
    }
  }

  function renderPopover() {
    if (settings) {
      if (authState.signedIn) settings.innerHTML = signedContent(false);
      else
        settings.innerHTML =
          '<div class="pref-row"><div>Гостевая библиотека<p>Войдите, чтобы открыть свои лайки и плейлисты. Гостевые треки останутся на этом устройстве.</p></div><button type="button" data-aw-connect>Войти</button></div>';
    }
    if (editingConfig || !authState.configured) {
      popover.innerHTML = `
        <header class="aw-header">
          <strong>Подключить Firebase</strong>
          ${authState.configured ? '<button type="button" class="aw-link" data-aw-cancel-cfg>Отмена</button>' : ''}
        </header>
        <p class="aw-hint">Вставьте <code>firebaseConfig</code> из Firebase Console (см. <code>docs/firebase-setup.md</code>).</p>
        <textarea id="aw-config-input" rows="5" placeholder='const firebaseConfig = { apiKey: "...", authDomain: "...", projectId: "..." };'></textarea>
        <div class="aw-actions">
          <button type="button" class="music-btn-primary" data-aw-save-cfg>Сохранить конфиг</button>
        </div>
      `;
    } else if (!authState.signedIn) {
      popover.innerHTML = `
        <header class="aw-header">
          <strong>Синхронизация YouMP3</strong>
        </header>
        <p class="aw-hint">У каждого аккаунта своя библиотека. Гостевые лайки и плейлисты останутся на этом устройстве.</p>
        <button type="button" class="aw-google-btn" data-aw-login>
          ${GOOGLE_G_SVG}<span>Войти через Google</span>
        </button>
        <div class="aw-foot">
          <button type="button" class="aw-link" data-aw-edit-cfg>Изменить конфиг Firebase</button>
        </div>
      `;
    } else {
      popover.innerHTML = signedContent(true);
    }
    if (popover.matches(':popover-open')) positionPopover();
  }

  function signedContent(inMenu) {
    const u = authState.user || {};
    const statusText =
      authState.status === 'syncing'
        ? 'Синхронизация…'
        : authState.status === 'offline'
          ? 'Офлайн — изменения сохранены локально'
          : authState.status === 'error'
            ? authState.error || 'Ошибка синхронизации'
            : formatSyncTime(authState.lastSyncedAt);
    return `
        <div class="aw-user-card">
          <span class="aw-avatar is-lg">${u.photoURL ? `<img src="${esc(u.photoURL)}" alt="" referrerpolicy="no-referrer" />` : `<span>${esc((u.displayName || u.email || 'G')[0].toUpperCase())}</span>`}</span>
          <div class="aw-user-meta">
            <strong title="${esc(u.displayName)}">${esc(u.displayName || 'Аккаунт Google')}</strong>
            <small title="${esc(u.email)}">${esc(u.email || '')}</small>
          </div>
        </div>
        <div class="aw-actions pref-row">
          <div><strong>Синхронизация</strong>
          <div role="status" class="aw-sync-line${authState.status === 'error' ? ' is-error' : ''}">${esc(statusText + pendingText())}</div></div>
          <button type="button" aria-label="Синхронизировать" class="music-btn-secondary" data-aw-sync${authState.status === 'syncing' ? ' disabled' : ''}><span>Синхронизировать</span></button>
        </div>
        ${inMenu ? '<button type="button" class="aw-link" data-aw-settings>Настройки аккаунта</button>' : ''}
        <div class="aw-links">
        <button type="button" class="aw-link" data-aw-login>Сменить аккаунт</button>
        <button type="button" class="aw-link" data-aw-logout ${syncing ? 'disabled' : ''}>Выйти</button></div>`;
  }

  function positionPopover() {
    const r = pill.getBoundingClientRect();
    const w = popover.offsetWidth || 300;
    popover.style.left = Math.max(12, Math.min(r.right - w, window.innerWidth - w - 12)) + 'px';
    popover.style.top =
      Math.max(10, Math.min(r.bottom + 8, window.innerHeight - popover.offsetHeight - 10)) + 'px';
  }

  function pendingText() {
    const retry = authState.retryAt > Date.now() ? ' · Повтор ' + new Date(authState.retryAt).toLocaleString('ru-RU') : '';
    const last = authState.error && authState.lastSyncedAt ? ' · ' + formatSyncTime(authState.lastSyncedAt) : '';
    return last + ' · Ожидают отправки ' + (authState.pending || 0) + retry;
  }
  async function refreshState() {
    try {
      const next = await api('/api/auth/state');
      if (initialized && next.user?.uid !== authState.user?.uid) {
        window.yoump3ProfileChanged();
        return;
      }
      const synced = next.lastSyncedAt && next.lastSyncedAt !== authState.lastSyncedAt;
      initialized = true;
      authState = next;
      const queue = document.getElementById('cloud-queue');
      if (queue) queue.hidden = !next.signedIn;
      renderPill();
      if (!editingConfig) renderPopover();
      if (synced) onSynced?.();
    } catch {
      /* ignore transient */
    }
  }

  function startLoginPolling() {
    clearInterval(pollTimer);
    let attempts = 0;
    pollTimer = setInterval(async () => {
      attempts++;
      await refreshState();
      if (attempts > 60) {
        clearInterval(pollTimer);
        pollTimer = null;
      }
    }, 2000);
  }

  pill.addEventListener('click', () => {
    if (popover.matches(':popover-open')) {
      popover.hidePopover();
      return;
    }
    editingConfig = false;
    renderPopover();
    popover.showPopover();
    positionPopover();
  });

  popover.addEventListener('beforetoggle', (e) => {
    pill.setAttribute('aria-expanded', String(e.newState === 'open'));
  });

  settings?.addEventListener('click', handleAction);
  popover.addEventListener('click', handleAction);
  async function handleAction(event) {
    if (event.target.closest('[data-aw-connect]')) return pill.click();
    if (event.target.closest('[data-aw-settings]')) {
      popover.hidePopover();
      document.querySelector('button[data-page="settings"]').click();
      document.querySelector('#workspace').scrollTop = 0;
      return;
    }
    if (event.target.closest('[data-aw-edit-cfg]')) {
      editingConfig = true;
      renderPopover();
      return;
    }
    if (event.target.closest('[data-aw-cancel-cfg]')) {
      editingConfig = false;
      renderPopover();
      return;
    }
    if (event.target.closest('[data-aw-save-cfg]')) {
      const raw = popover.querySelector('#aw-config-input')?.value || '';
      try {
        authState = await api('/api/auth/config', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ config: raw }),
        });
        editingConfig = false;
        renderPill();
        renderPopover();
        onToast?.('Firebase конфиг сохранён');
      } catch (err) {
        onToast?.(err?.message || 'Некорректный firebaseConfig');
      }
      return;
    }
    if (event.target.closest('[data-aw-login]')) {
      try {
        await window.yoump3FlushPreferences?.();
        const res = await api('/api/auth/google/start', { method: 'POST' });
        if (window.desktop?.openAuthUrl) {
          await window.desktop.openAuthUrl(res.authUrl);
        } else {
          window.open(res.authUrl, '_blank', 'noopener');
        }
        onToast?.('Завершите вход в браузере…');
        startLoginPolling();
      } catch (err) {
        onToast?.(err?.message || 'Не удалось начать вход через Google');
      }
      return;
    }
    if (event.target.closest('[data-aw-sync]')) {
      if (syncing) return;
      syncing = true;
      clearTimeout(successTimer);
      authState.status = 'syncing';
      showSyncState();
      try {
        authState = await api('/api/auth/sync', { method: 'POST' });
        if (authState.status === 'synced') onSynced?.();
        else if (authState.status === 'syncing') authState.status = 'idle';
      } catch (err) {
        authState.status = 'error';
        authState.error = err?.message || 'Ошибка синхронизации';
      } finally {
        syncing = false;
        const done = authState.status === 'synced';
        showSyncState(done);
        if (done) successTimer = setTimeout(() => showSyncState(), 1150);
      }
      return;
    }
    if (event.target.closest('[data-aw-logout]')) {
      try {
        await window.yoump3FlushPreferences?.();
        const latest = await api('/api/auth/state');
        if (latest.pending && !confirm('Изменения на этом ПК дождутся следующего входа в этот аккаунт. Выйти?')) return;
        await api('/api/auth/logout', { method: 'POST' });
        window.yoump3ProfileChanged();
      } catch (err) {
        onToast?.(err?.message || 'Не удалось выйти');
      }
    }
  }

  function showSyncState(done = false) {
    renderPill();
    for (const host of [settings, popover]) {
      const sync = host?.querySelector('[data-aw-sync]');
      if (!sync) continue;
      sync.disabled = syncing || done;
      sync.classList.toggle('sync-busy', syncing);
      sync.classList.toggle('sync-done', done);
      host.querySelector('[data-aw-logout]').disabled = syncing;
      const line = host.querySelector('.aw-sync-line');
      line.classList.toggle('is-error', authState.status === 'error');
      line.textContent = syncing
        ? 'Синхронизация…'
        : authState.status === 'error'
          ? authState.error || 'Ошибка синхронизации'
          : authState.status === 'offline'
            ? 'Нет подключения'
            : formatSyncTime(authState.lastSyncedAt);
      line.textContent += pendingText();
    }
  }
  let ticks = 0;
  setInterval(() => {
    if (
      authState.signedIn &&
      !syncing &&
      !pollTimer &&
      !document.hidden &&
      (authState.status === 'syncing' || ++ticks % 15 === 0)
    )
      void refreshState();
  }, 2000);
  let lastCheck = Date.now();
  function resume() {
    if (!authState.signedIn || syncing || Date.now() - lastCheck < 60000) return;
    lastCheck = Date.now();
    void api('/api/auth/sync', { method: 'POST' }).then(refreshState).catch(() => {});
  }
  window.addEventListener('online', resume);
  window.addEventListener('focus', () => {
    resume();
    if (!syncing && !editingConfig) void refreshState();
  });
  renderPill();
  void refreshState();

  return { refreshState, getState: () => authState };
}
