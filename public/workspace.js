import { createIcon as icon } from './icons.js';
import { closeActiveSpringSelect, mountNativeSpringSelect } from './ym-spring-controls.js';
import { mountJellySlider } from './ym-jelly-slider.js';
import { HOTKEY_ACTIONS, formatBinding, loadHotkeys } from './hotkeys.js';
import { releaseNotes } from './release-notes.js';

const $ = (s) => document.querySelector(s);
const all = (s) => [...document.querySelectorAll(s)];

const el = (tag, text, cls) => {
  const n = document.createElement(tag);
  if (text !== undefined) n.textContent = text;
  if (cls) n.className = cls;
  return n;
};

const read = (k, fallback) => {
  try {
    return JSON.parse(localStorage.getItem(k)) ?? fallback;
  } catch {
    return fallback;
  }
};

const write = (k, v) => {
  try {
    localStorage.setItem(k, JSON.stringify(v));
  } catch {}
};

function button(text, fn, cls = '', symbol) {
  const b = el('button', undefined, cls);
  b.type = 'button';
  if (symbol) b.append(icon(symbol));
  if (text) b.append(el('span', text));
  b.onclick = fn;
  return b;
}

export function ask(title, message, options = {}) {
  return new Promise((resolve) => {
    const d = el('dialog', undefined, 'action-dialog');
    const form = el('form');
    const p = el('p', message);
    const actions = el('div', undefined, 'dialog-actions');
    form.append(el('h2', title), p);
    let input;
    if (options.input !== undefined) {
      input = el('input');
      input.value = options.input;
      input.maxLength = options.maxLength || 200;
      input.setAttribute('aria-label', options.label || title);
      form.append(input);
    }
    actions.append(
      button('Отмена', () => d.close()),
      button(options.confirm || 'Продолжить', () => form.requestSubmit(), 'primary'),
    );
    form.append(actions);
    let confirmed = !options.hold;
    if (options.hold) {
      const accept = actions.lastElementChild;
      accept.onclick = null;
      accept.classList.add('hold-confirm');
      let timeout;
      const cancel = () => {
        clearTimeout(timeout);
        timeout = null;
        accept.classList.remove('holding');
      };
      const start = () => {
        if (timeout) return;
        accept.classList.add('holding');
        timeout = setTimeout(() => {
          if (!d.open) return;
          confirmed = true;
          form.requestSubmit();
        }, 1400);
      };
      accept.onpointerdown = (event) => {
        if (event.button === 0 && event.isPrimary) start();
      };
      accept.onkeydown = (event) => {
        if (['Enter', ' '].includes(event.key)) {
          event.preventDefault();
          if (!event.repeat) start();
        }
      };
      for (const event of ['pointerup', 'pointerleave', 'pointercancel', 'blur', 'keyup'])
        accept.addEventListener(event, cancel);
      window.addEventListener('blur', cancel);
      d.addEventListener(
        'close',
        () => {
          cancel();
          window.removeEventListener('blur', cancel);
        },
        { once: true },
      );
    }
    form.onsubmit = (e) => {
      e.preventDefault();
      if (!confirmed) return;
      if (input && !input.value.trim()) return;
      d.returnValue = 'yes';
      d.close('yes');
    };
    d.append(form);
    document.body.append(d);
    d.addEventListener(
      'close',
      () => {
        const result = d.returnValue === 'yes' ? (input ? input.value.trim() : true) : false;
        d.remove();
        resolve(result);
      },
      { once: true },
    );
    d.setAttribute('closedby', 'any');
    d.showModal();
    input?.focus();
  });
}

let popup = null;
function closePopup(focus = false) {
  closeActiveSpringSelect();
  if (!popup) return;
  const current = popup;
  popup = null;
  current.node.classList.add('closing');
  current.owner?.setAttribute('aria-expanded', 'false');
  if (focus) current.owner?.focus();
  setTimeout(() => current.node.remove(), 130);
}

function cleanLabelText(select) {
  const label = select.closest('label');
  if (!label) return '';
  return [...label.childNodes]
    .filter((n) => n.nodeType === 3)
    .map((n) => n.textContent.trim())
    .filter(Boolean)
    .join(' ');
}

export function enhanceSelects() {
  for (const select of all('select:not([data-enhanced])').filter((s) => !s.hidden)) {
    mountNativeSpringSelect(select, cleanLabelText);
  }
}

document.addEventListener('pointerdown', (e) => {
  if (popup && !popup.node.contains(e.target) && !popup.owner?.contains(e.target)) closePopup();
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') closePopup(true);
});
window.addEventListener('resize', () => closePopup());
document.addEventListener(
  'scroll',
  (e) => {
    if (popup && (!e.target?.contains || !popup.node.contains(e.target))) closePopup();
  },
  true,
);

export function installWorkspace(ctx) {
  const { api, toast, report } = ctx;
  const post = (url, body = {}) =>
    api(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
  const guard =
    (fn) =>
    async (...args) => {
      try {
        await fn(...args);
      } catch (e) {
        report(e);
      }
    };

  // --- Local Audio Import (button + drag-and-drop) ---
  const importInput = $('#import');
  if (importInput) {
    importInput.multiple = true;
    importInput.onchange = async () => {
      await importFiles([...importInput.files]);
      importInput.value = '';
    };
  }
  async function importFiles(files) {
    let good = 0;
    for (const f of files) {
      try {
        if (f.size > 200 * 1048576) throw Error(f.name + ': максимум 200 МБ');
        await api('/api/import?name=' + encodeURIComponent(f.name), {
          method: 'POST',
          headers: { 'Content-Type': 'application/octet-stream', 'X-YouMP3-Mode': 'listener' },
          body: f,
        });
        good++;
      } catch (e) {
        report(e);
      }
    }
    await ctx.refresh();
    if (good) toast('Добавлено файлов: ' + good);
  }
  document.addEventListener('dragover', (e) => {
    if (e.dataTransfer?.types?.includes('Files')) {
      e.preventDefault();
      document.body.classList.add('file-drag');
    }
  });
  document.addEventListener('dragleave', (e) => {
    if (!e.relatedTarget) document.body.classList.remove('file-drag');
  });
  document.addEventListener('drop', (e) => {
    document.body.classList.remove('file-drag');
    if (e.dataTransfer?.files?.length) {
      e.preventDefault();
      void importFiles([...e.dataTransfer.files]);
    }
  });

  function savePreferences() {
    write('workspace-state', { page: ctx.pageName() });
  }

  // --- Settings: Storage, Backups, Trash ---
  const storageSection = $('#storage-settings');
  if (storageSection) {
    const storage = el('details', undefined, 'storage-details');
    storage.append(
      el('summary', 'Библиотека и резервные копии'),
      el(
        'p',
        'Копия сохраняет локальную музыку, плейлисты, избранное, альбомы и подписки. При восстановлении настройки заменяются, существующие плейлисты сохраняются.',
      ),
    );
    const storageInfo = el(
      'p',
      'Нажмите «Проверить файлы», чтобы узнать размер библиотеки и найти отсутствующие записи.',
      'muted',
    );
    storage.append(storageInfo);
    async function scan() {
      const r = await api('/api/storage');
      storageInfo.textContent =
        'Библиотека: ' +
        (r.bytes / 1048576).toFixed(1) +
        ' МБ · временные файлы: ' +
        (r.unused / 1048576).toFixed(1) +
        ' МБ · отсутствуют: ' +
        r.missing +
        ' · удалены: ' +
        r.deleted;
      await ctx.refresh();
      if (r.warnings?.length) toast(r.warnings.join('. '));
    }
    const restoredNotice = sessionStorage.getItem('yoump3-restore-notice');
    if (restoredNotice) {
      sessionStorage.removeItem('yoump3-restore-notice');
      try {
        const result = JSON.parse(restoredNotice);
        toast(
          `Восстановлено файлов — ${result.files}. Добавлено записей в коллекции — ${result.collections}.`,
        );
      } catch {}
    }
    const storageActions = el('div', undefined, 'settings-actions');
    storageActions.append(
      button(
        'Создать копию',
        guard(async () => {
          if (!window.desktop?.createBackup)
            return toast('Резервная копия с аудиофайлами доступна в приложении Windows.');
          await window.yoump3FlushPreferences?.();
          const r = await window.desktop.createBackup();
          if (r) toast('Копия создана: ' + r.folder);
        }),
        '',
        'folder',
      ),
      button(
        'Восстановить копию',
        guard(async () => {
          if (!window.desktop?.restoreBackup)
            return toast('Восстановление доступно в приложении Windows.');
          ctx.pausePlayback?.();
          ctx.audio?.pause();
          window.dispatchEvent(new CustomEvent('yoump3-audio-start', { detail: 'backup' }));
          await window.yoump3FlushPreferences?.();
          window.yoump3Restoring?.(true);
          let r;
          try {
            r = await window.desktop.restoreBackup();
          } finally {
            if (!r) window.yoump3Restoring?.(false);
          }
          if (r) {
            sessionStorage.setItem(
              'yoump3-restore-notice',
              JSON.stringify({ files: r.count, collections: r.collections || 0 }),
            );
            location.reload();
          }
        }),
      ),
      button('Проверить файлы', guard(scan)),
      button(
        'Очистить временные файлы',
        guard(async () => {
          await post('/api/storage/clean');
          await scan();
        }),
      ),
      button(
        'Удалённые треки',
        guard(async () => {
          const items = await api('/api/jobs?trash=1');
          if (!items.length) return toast('Удалённых треков нет.');
          const d = el('dialog', undefined, 'trash-dialog');
          d.append(el('h2', 'Удалённые треки'));
          for (const j of items) {
            const row = el('div', undefined, 'trash-row');
            row.append(
              el('span', j.title),
              button(
                'Восстановить',
                guard(async () => {
                  await post('/api/restore/' + j.id);
                  row.remove();
                  await ctx.refresh();
                }),
              ),
            );
            d.append(row);
          }
          const trashActions = el('div', undefined, 'dialog-actions');
          trashActions.append(
            button(
              'Очистить корзину',
              guard(async () => {
                if (
                  await ask(
                    'Удалить файлы навсегда?',
                    'Будут удалены только копии удалённых треков внутри библиотеки YouMP3.',
                    { confirm: 'Удерживайте для удаления', hold: true },
                  )
                ) {
                  await post('/api/storage/clean', { purge: true });
                  d.close();
                  await scan();
                }
              }),
              'danger',
            ),
            button('Закрыть', () => d.close()),
          );
          d.append(trashActions);
          d.addEventListener('close', () => d.remove(), { once: true });
          document.body.append(d);
          d.setAttribute('closedby', 'any');
          d.showModal();
        }),
      ),
    );
    storage.append(storageActions);
    storageSection.append(storage);
  }

  // --- Settings: Seek Step Jelly Slider ---
  const seekStepInput = $('#seek-step-setting');
  if (seekStepInput) {
    const savedStep = Math.max(
      5,
      Math.min(30, Math.round((Number(read('seek-step', 5)) || 5) / 5) * 5),
    );
    seekStepInput.value = String(savedStep);
    mountJellySlider(seekStepInput, {
      formatLabel: (v) => `${Number(v) || 5} с`,
      ariaValueText: (v) => `${Number(v) || 5} секунд`,
    });
    seekStepInput.addEventListener('input', () => {
      const val = Math.max(5, Math.min(30, Number(seekStepInput.value) || 5));
      write('seek-step', val);
    });
  }

  // --- Global Keyboard Shortcuts ---
  function showShortcuts() {
    const d = el('dialog', undefined, 'shortcuts-dialog');
    d.append(el('h2', 'Горячие клавиши'));
    const live = loadHotkeys();
    for (const action of HOTKEY_ACTIONS) {
      const row = el('p');
      row.append(el('kbd', formatBinding(live[action.id])), el('span', action.label));
      d.append(row);
    }
    for (const [key, label] of [
      ['Alt + ← / →', 'Навигация назад / вперёд (или кнопки мыши)'],
      ['Ctrl + F', 'Поиск в текущем разделе'],
      ['Escape', 'Закрыть меню или панель'],
      ['?', 'Эта подсказка'],
    ]) {
      const row = el('p');
      row.append(el('kbd', key), el('span', label));
      d.append(row);
    }
    const shortcutActions = el('div', undefined, 'dialog-actions');
    shortcutActions.append(button('Закрыть', () => d.close(), 'primary'));
    d.append(shortcutActions);
    d.addEventListener('close', () => d.remove(), { once: true });
    document.body.append(d);
    d.setAttribute('closedby', 'any');
    d.showModal();
  }

  document.addEventListener(
    'keydown',
    (e) => {
      if (
        e.defaultPrevented ||
        e.target.closest?.(
          '.custom-select,.select-popup,[role=separator],[role=tablist],[role=slider]',
        ) ||
        document.querySelector('dialog[open]')
      )
        return;
      const editing = Boolean(
        e.target.matches?.('input,textarea,select') || e.target.isContentEditable,
      );
      if (ctx.handlePlayerKey?.(e, read('seek-step', 5), { editing, online: false })) {
        e.preventDefault();
        e.stopImmediatePropagation();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.code === 'KeyK' && !e.altKey) {
        e.preventDefault();
        if (typeof window.yoump3QuickSearch === 'function') {
          window.yoump3QuickSearch();
          return;
        }
        ctx.openCatalog();
        const input = $('#catalog-search-input');
        input?.focus();
        input?.select();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.code === 'KeyF') {
        const currentPage = ctx.pageName();
        if (currentPage === 'home' || currentPage === 'discover') {
          e.preventDefault();
          if (currentPage === 'home') ctx.openCatalog();
          $('#catalog-search-input')?.focus();
        } else if (currentPage === 'favorites') {
          e.preventDefault();
          $('#favorites-search-input')?.focus();
        } else if (currentPage === 'library') {
          e.preventDefault();
          $('#listener-library-search')?.focus();
        }
        return;
      }
      if (!editing && !e.ctrlKey && !e.metaKey && !e.altKey && e.key === '?') {
        e.preventDefault();
        e.stopImmediatePropagation();
        showShortcuts();
      }
    },
    true,
  );

  // --- In-App Updater Popover & Settings Controls ---
  const updateLink = $('#sidebar-update');
  const notice = el('aside', undefined, 'music-popover update-panel');
  notice.popover = 'auto';
  notice.setAttribute('role', 'dialog');
  notice.setAttribute('aria-label', 'Обновление YouMP3');
  const changes = el('div', undefined, 'release-summary');
  changes.hidden = true;
  const history = el('details', undefined, 'release-history');
  history.append(el('summary', 'История версий'));
  function notesList(items) {
    const list = el('ul', undefined, 'release-list');
    for (const item of items) list.append(el('li', item));
    return list;
  }
  for (const [version, items] of Object.entries(releaseNotes)) {
    history.append(el('strong', 'YouMP3 ' + version), notesList(items));
  }
  $('#updates-settings')?.append(changes, history);
  if (updateLink) {
    updateLink.setAttribute('aria-haspopup', 'dialog');
    updateLink.popoverTargetElement = notice;
  }
  document.body.append(notice);
  const positionUpdate = () => {
    if (!updateLink || !notice.matches(':popover-open')) return;
    const r = updateLink.getBoundingClientRect();
    notice.style.left =
      Math.max(10, Math.min(r.right + 16, innerWidth - notice.offsetWidth - 12)) + 'px';
    notice.style.top = Math.max(10, r.bottom - notice.offsetHeight) + 'px';
  };
  new ResizeObserver(positionUpdate).observe(notice);
  notice.addEventListener('toggle', positionUpdate);
  window.addEventListener('resize', positionUpdate);
  let lastRenderedUpdateSig = '';
  let updateTimer;
  let updateRequest = 0;
  let lastNotesKey = '';
  const refreshLater = (ms) => {
    clearTimeout(updateTimer);
    if (!document.hidden) updateTimer = setTimeout(updateUpdates, ms);
  };
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) void updateUpdates();
    else clearTimeout(updateTimer);
  });
  window.addEventListener('focus', () => void updateUpdates());
  function updateVisibility(visible) {
    if (updateLink) updateLink.hidden = !visible;
    const dot = $('#update-dot');
    if (dot) dot.hidden = !visible;
    if (!visible && notice.matches(':popover-open')) notice.hidePopover();
  }
  async function updateUpdates() {
    const requestId = ++updateRequest;
    clearTimeout(updateTimer);
    if (!window.desktop?.updateState) {
      updateVisibility(false);
      if (lastRenderedUpdateSig !== 'no-desktop') {
        lastRenderedUpdateSig = 'no-desktop';
        const st = $('#update-status');
        if (st) st.textContent = 'Обновления доступны в установленном приложении Windows.';
        const act = $('#update-action');
        if (act) act.disabled = true;
      }
      return;
    }
    try {
      const s = await window.desktop.updateState();
      if (requestId !== updateRequest) return;
      // The desktop checks GitHub independently. This only reads its local state.
      if (s.status !== 'development') {
        refreshLater(
          s.status === 'downloading' ? 450 : ['idle', 'checking'].includes(s.status) ? 1600 : 30000,
        );
      }
      const sig = JSON.stringify(s);
      if (sig === lastRenderedUpdateSig) return;
      lastRenderedUpdateSig = sig;
      const visible = ['available', 'downloading', 'ready'].includes(s.status);
      updateVisibility(visible);
      const items =
        typeof s.notes === 'string'
          ? s.notes
              .slice(0, 1200)
              .split(/\r?\n/)
              .map((line) => line.replace(/^\s*[-*•]\s+/, '').trim())
              .filter(Boolean)
              .slice(0, 5)
          : [];
      const notesKey = JSON.stringify([visible, s.next, items]);
      if (lastNotesKey !== notesKey) {
        lastNotesKey = notesKey;
        changes.hidden = !visible || !items.length;
        changes.replaceChildren();
        if (!changes.hidden) {
          changes.append(el('strong', 'Что нового в ' + s.next), notesList(items));
        }
      }
      const lbl = updateLink?.querySelector('.sidebar-label');
      if (lbl) {
        lbl.textContent =
          s.status === 'downloading'
            ? (s.percent ? 'Загрузка ' + s.percent + '%' : 'Загрузка…')
            : s.status === 'ready'
              ? 'Установить'
              : 'Обновить';
      }
      const st = $('#update-status');
      if (st) {
        st.textContent =
          ['Версия ' + s.version, s.message].filter(Boolean).join(' · ') +
          (s.status === 'downloading' && s.percent ? ' ' + s.percent + '%' : '');
      }
      const action = $('#update-action');
      if (action) {
        action.textContent =
          s.status === 'available'
            ? 'Скачать обновление'
            : s.status === 'ready'
              ? 'Установить и перезапустить'
              : s.status === 'downloading'
                ? 'Загрузка…'
                : s.status === 'checking'
                  ? 'Проверяем…'
                  : 'Проверить обновления';
        action.disabled = ['development', 'checking', 'downloading'].includes(s.status);
        action.onclick = guard(async () => {
          action.disabled = true;
          refreshLater(250);
          try {
            const result =
              s.status === 'available'
                ? await window.desktop.downloadUpdate()
                : s.status === 'ready'
                  ? await window.desktop.installUpdate()
                  : await window.desktop.checkUpdate();
            if (result?.error) toast(result.error);
          } finally {
            lastRenderedUpdateSig = '';
            await updateUpdates();
          }
        });
      }
      if (visible) {
        notice.replaceChildren(
          el(
            'strong',
            (s.status === 'ready' ? 'Готово к установке · ' : 'Что нового в YouMP3 ') +
              (s.next || ''),
          ),
          ...(items.length ? [notesList(items)] : []),
          ...(!items.length || s.status !== 'available' || /не удалось/i.test(s.message)
            ? [el('p', s.message)]
            : []),
          button(
            s.status === 'ready'
              ? 'Установить'
              : s.status === 'downloading'
                ? s.percent
                  ? 'Загрузка ' + s.percent + '%'
                  : 'Загрузка…'
                : 'Скачать обновление',
            () => action?.click(),
            'primary',
          ),
          button('Позже', () => notice.hidePopover()),
        );
        const primary = notice.querySelector('.primary');
        if (primary) primary.disabled = s.status === 'downloading';
      }
    } catch {
      if (requestId !== updateRequest) return;
      updateVisibility(false);
      changes.hidden = true;
      lastNotesKey = '';
      lastRenderedUpdateSig = '';
      refreshLater(5000);
      const st = $('#update-status');
      if (st) st.textContent = 'Не удалось получить состояние обновления.';
    }
  }

  // --- Auto-enhance <select> elements ---
  enhanceSelects();
  let scheduled = false;
  new MutationObserver((records) => {
    let needsCheck = !!(popup && !popup.owner?.isConnected);
    if (!needsCheck) {
      for (const r of records) {
        for (const n of r.addedNodes) {
          if (
            n.nodeType === 1 &&
            (n.tagName === 'SELECT' || n.querySelector?.('select:not([data-enhanced])'))
          ) {
            needsCheck = true;
            break;
          }
        }
        if (needsCheck) break;
      }
    }
    if (needsCheck && !scheduled) {
      scheduled = true;
      requestAnimationFrame(() => {
        scheduled = false;
        enhanceSelects();
        if (popup && !popup.owner?.isConnected) closePopup();
      });
    }
  }).observe(document.body, { childList: true, subtree: true });

  window.addEventListener('yoump3-preferences-error', () =>
    toast('Не удалось сохранить настройки. Проверьте свободное место; запись будет повторена.'),
  );
  window.addEventListener('yoump3-before-pagehide', savePreferences);

  return {
    importFiles,
    updateUpdates,
    savePreferences,
  };
}
