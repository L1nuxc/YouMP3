import { artistKey } from './artist-search.js';
import { createIcon as icon } from './icons.js';
import { renderLibrary } from './library-view.js';
const $ = (s) => document.querySelector(s),
  all = (s) => [...document.querySelectorAll(s)];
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
function iconButton(symbol, label, fn) {
  const b = button('', fn, 'icon-button', symbol);
  b.title = label;
  b.setAttribute('aria-label', label);
  return b;
}
export function ask(title, message, options = {}) {
  return new Promise((resolve) => {
    const d = el('dialog', undefined, 'action-dialog'),
      form = el('form'),
      p = el('p', message),
      actions = el('div', undefined, 'dialog-actions');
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
    form.onsubmit = (e) => {
      e.preventDefault();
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
  if (!popup) return;
  const current = popup;
  popup = null;
  current.node.classList.add('closing');
  current.owner?.setAttribute('aria-expanded', 'false');
  if (focus) current.owner?.focus();
  setTimeout(() => current.node.remove(), 130);
}
function positionPopup(node, anchor) {
  const r = anchor.getBoundingClientRect(),
    height = Math.min(node.scrollHeight, 280, innerHeight - 30),
    width = Math.max(r.width, 190);
  node.style.width = Math.min(width, innerWidth - 20) + 'px';
  node.style.maxHeight = height + 'px';
  let left = Math.max(10, Math.min(innerWidth - width - 10, r.left));
  let top = r.bottom + height + 10 < innerHeight ? r.bottom + 7 : Math.max(10, r.top - height - 7);
  const hostDialog = node.parentElement?.tagName === 'DIALOG' ? node.parentElement : null;
  if (hostDialog && getComputedStyle(hostDialog).transform !== 'none') {
    const dr = hostDialog.getBoundingClientRect();
    left -= dr.left + hostDialog.clientLeft;
    top -= dr.top + hostDialog.clientTop;
  }
  node.style.left = left + 'px';
  node.style.top = top + 'px';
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
    select.dataset.enhanced = 'true';
    const wrap = el('span', undefined, 'custom-select'),
      trigger = button('', () => open(), 'select-trigger');
    select.before(wrap);
    wrap.append(select, trigger);
    select.hidden = true;
    select.tabIndex = -1;
    trigger.setAttribute('role', 'combobox');
    trigger.setAttribute('aria-haspopup', 'listbox');
    trigger.setAttribute('aria-expanded', 'false');
    const sync = () => {
      trigger.replaceChildren(
        el('span', select.selectedOptions[0]?.textContent || 'Выбрать'),
        icon('chevron'),
      );
      trigger.disabled = select.disabled;
      trigger.setAttribute(
        'aria-label',
        select.getAttribute('aria-label') || cleanLabelText(select) || select.id,
      );
    };
    sync();
    select.addEventListener('change', sync);
    select.addEventListener('sync-select', sync);
    const observer = new MutationObserver(sync);
    observer.observe(select, { attributes: true, childList: true, subtree: true });
    function open() {
      if (popup?.owner === trigger) return closePopup(true);
      closePopup();
      const list = el('div', undefined, 'select-popup');
      list.id = 'select-' + select.id + '-' + Math.random().toString(36).slice(2);
      list.setAttribute('role', 'listbox');
      trigger.setAttribute('aria-controls', list.id);
      trigger.setAttribute('aria-expanded', 'true');
      for (const option of select.options) {
        const b = button(
          option.textContent,
          () => {
            select.value = option.value;
            select.dispatchEvent(new Event('change', { bubbles: true }));
            closePopup(true);
          },
          'select-option',
        );
        b.setAttribute('role', 'option');
        b.setAttribute('aria-selected', String(option.selected));
        b.disabled = option.disabled;
        b.dataset.value = option.value;
        if (option.selected) b.append(icon('check'));
        list.append(b);
      }
      (select.closest('dialog') || document.body).append(list);
      positionPopup(list, trigger);
      popup = { node: list, owner: trigger };
      const selected =
        list.querySelector('[aria-selected=true]') || list.querySelector('button:not(:disabled)');
      selected?.focus();
      selected?.scrollIntoView({ block: 'nearest' });
      list.onkeydown = (e) => {
        const options = [...list.querySelectorAll('button:not(:disabled)')],
          i = options.indexOf(document.activeElement);
        if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) {
          e.preventDefault();
          options[
            e.key === 'Home'
              ? 0
              : e.key === 'End'
                ? options.length - 1
                : (i + (e.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length
          ]?.focus();
        } else if (e.key === 'Escape') {
          e.preventDefault();
          closePopup(true);
        } else if (e.key === 'Tab') closePopup();
      };
    }
    trigger.onkeydown = (e) => {
      if (['ArrowDown', 'ArrowUp'].includes(e.key)) {
        e.preventDefault();
        open();
      }
    };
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
  let selected = new Set(),
    view = read('library-view', 'grid'),
    collections = Object.assign(Object.create(null), read('collections', {})),
    signature = '',
    recentSig = '',
    queueSig = '',
    lastPrefsSig = '',
    inspectorSig = '',
    playingInfoSig = '',
    restored = false,
    currentList = [],
    queue = read('play-queue', []),
    manualQueue = false,
    repeat = read('repeat', 'off'),
    shuffle = read('shuffle', false),
    ab = { a: null, b: null, on: false },
    online = null,
    onlineQueue = [],
    widget = null,
    onlinePaused = true,
    onlineDuration = 0,
    onlinePosition = 0,
    onlineToken = 0;
  const isSoundCloud = () => online?.service === 'soundcloud';
  const pluralTracks = (n) =>
    n +
    ' ' +
    (n % 10 === 1 && n % 100 !== 11
      ? 'трек'
      : n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14)
        ? 'трека'
        : 'треков');
  const prefs = read('workspace-state', {}),
    filters = prefs.filters || {},
    positionByTrack = read('track-positions', {});
  let markSaved = 0;
  const api = ctx.api,
    post = (url, data = {}) =>
      api(url, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(data),
      }),
    toast = ctx.toast,
    report = ctx.report;
  const guard = (fn) => async () => {
    try {
      await fn();
    } catch (e) {
      report(e);
    }
  };
  const shuffled = (items) => {
    const out = items.slice();
    for (let i = out.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [out[i], out[j]] = [out[j], out[i]];
    }
    return out;
  };
  const live = () => ctx.jobs().filter((j) => !j.deletedAt),
    job = (id) => live().find((j) => j.id === id);
  const tools = el('div', undefined, 'library-extra'),
    views = el('div', undefined, 'view-switch'),
    viewButtons = new Map();
  const syncViewButtons = () => {
    for (const [id, btn] of viewButtons) {
      btn.classList.toggle('active', id === view);
      btn.setAttribute('aria-pressed', String(id === view));
    }
  };
  for (const [id, label] of [
    ['grid', 'Обложки'],
    ['list', 'Список'],
    ['table', 'Таблица'],
  ]) {
    const btn = iconButton(id, label, () => {
      view = id;
      write('library-view', view);
      syncViewButtons();
      signature = '';
      render();
    });
    viewButtons.set(id, btn);
    views.append(btn);
  }
  syncViewButtons();
  const collection = el('select');
  collection.id = 'collection-filter';
  collection.setAttribute('aria-label', 'Подборка');
  function collectionOptions() {
    const value = collection.value;
    collection.replaceChildren(
      new Option('Все подборки', ''),
      ...Object.keys(collections).map((name) => new Option(name, name)),
    );
    collection.value = value;
  }
  collectionOptions();
  collection.value = prefs.collection || '';
  collection.onchange = () => {
    signature = '';
    savePreferences();
    render();
  };
  tools.append(
    views,
    collection,
    button(
      'Новая подборка',
      guard(async () => {
        const name = await ask('Новая подборка', 'Название вашей подборки', {
          input: '',
          confirm: 'Создать',
          maxLength: 60,
        });
        if (!name) return;
        if (!Object.hasOwn(collections, name)) collections[name] = [];
        write('collections', collections);
        collectionOptions();
        collection.value = name;
        collection.dispatchEvent(new Event('sync-select'));
        signature = '';
        render();
      }),
      'text-button',
      'plus',
    ),
  );
  const hasActiveFilters = () => Object.values(filters).some((v) => String(v || '').trim() !== '');
  const filterToggle = button(
    'Фильтры',
    () => {
      filterRow.hidden = !filterRow.hidden;
    },
    'text-button',
  );
  const syncFilterToggle = () => filterToggle.classList.toggle('active', hasActiveFilters());
  tools.append(filterToggle);
  $('.library-tools').after(tools);
  const filterRow = el('div', undefined, 'advanced-filters');
  filterRow.hidden = !hasActiveFilters();
  for (const [id, label, placeholder] of [
    ['bpmMin', 'BPM от', '60'],
    ['bpmMax', 'BPM до', '180'],
    ['key', 'Тональность', 'F# minor'],
    ['durationMin', 'Длина от, сек', '0'],
    ['durationMax', 'Длина до, сек', '300'],
  ]) {
    const labelNode = el('label', label),
      input = el('input');
    input.id = 'filter-' + id;
    input.type = id === 'key' ? 'text' : 'number';
    if (id !== 'key') {
      input.min = 0;
      input.max = 86400;
    }
    input.placeholder = placeholder;
    input.value = filters[id] || '';
    input.oninput = () => {
      filters[id] = input.value;
      syncFilterToggle();
      signature = '';
      savePreferences();
      render();
    };
    labelNode.append(input);
    filterRow.append(labelNode);
  }
  filterRow.append(
    button(
      'Сбросить',
      () => {
        for (const input of filterRow.querySelectorAll('input')) input.value = '';
        for (const key of Object.keys(filters)) delete filters[key];
        syncFilterToggle();
        signature = '';
        savePreferences();
        render();
      },
      'text-button',
    ),
  );
  syncFilterToggle();
  tools.after(filterRow);
  const bulk = el('div', undefined, 'bulk-actions');
  bulk.hidden = true;
  const count = el('strong');
  bulk.append(
    count,
    button('Все', () => {
      selected = new Set(currentList.map((j) => j.id));
      syncSelection();
    }),
    button(
      'Теги',
      guard(async () => {
        const text = await ask(
          'Теги выбранных треков',
          'Теги через запятую. Они добавятся к существующим.',
          { input: '', confirm: 'Добавить' },
        );
        if (text === false) return;
        for (const id of selected) {
          const j = job(id);
          if (j) await post('/api/edit/' + id, { tags: [...(j.tags || []), ...text.split(',')] });
        }
        await ctx.refresh();
      }),
    ),
    button(
      'В подборку',
      guard(async () => {
        const name = await ask(
          'Добавить в подборку',
          'Укажите существующее название или создайте новое',
          { input: collection.value, confirm: 'Добавить', maxLength: 60 },
        );
        if (!name) return;
        const existingCol = Object.hasOwn(collections, name) ? collections[name] : [];
        collections[name] = [...new Set([...existingCol, ...selected])];
        write('collections', collections);
        collectionOptions();
        toast('Треки добавлены в «' + name + '»');
      }),
    ),
    button(
      'Экспорт',
      guard(async () => {
        const ids = [...selected];
        if (!ids.length) return;
        if (window.desktop?.exportTracks) {
          const result = await window.desktop.exportTracks(ids);
          if (result) toast('Экспортировано: ' + result.count);
          return;
        }
        for (const id of ids) {
          const a = el('a');
          a.href = '/api/files/' + id;
          a.download = '';
          document.body.append(a);
          a.click();
          a.remove();
          await new Promise((r) => setTimeout(r, 250));
        }
      }),
    ),
    button(
      'Удалить',
      guard(async () => {
        if (
          await ask('Удалить выбранные треки?', 'Их можно восстановить в настройках хранилища.', {
            confirm: 'Удалить',
          })
        )
          await trash([...selected]);
      }),
      'danger',
    ),
    iconButton('close', 'Снять выделение', () => {
      selected.clear();
      syncSelection();
    }),
  );
  filterRow.after(bulk);
  $('#import').multiple = true;
  $('#import').onchange = async () => {
    await importFiles([...$('#import').files]);
    $('#import').value = '';
  };
  async function importFiles(files) {
    const mode = document.body.dataset.mode;
    let good = 0;
    for (const f of files) {
      try {
        if (f.size > 200 * 1048576) throw Error(f.name + ': максимум 200 МБ');
        await api('/api/import?name=' + encodeURIComponent(f.name), {
          method: 'POST',
          headers: { 'Content-Type': 'application/octet-stream', 'X-YouMP3-Mode': mode },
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
    if (e.dataTransfer.types.includes('Files')) {
      e.preventDefault();
      document.body.classList.add('file-drag');
    }
  });
  document.addEventListener('dragleave', (e) => {
    if (!e.relatedTarget) document.body.classList.remove('file-drag');
  });
  document.addEventListener('drop', (e) => {
    document.body.classList.remove('file-drag');
    if (e.dataTransfer.files.length) {
      e.preventDefault();
      importFiles([...e.dataTransfer.files]);
    }
  });
  function savePreferences() {
    const payload = {
      filters,
      collection: collection.value,
      query: $('#search').value,
      sort: $('#sort').value,
      source: $('#filter').value,
      page: ctx.pageName(),
    };
    const next = JSON.stringify(payload);
    if (next === lastPrefsSig) return;
    lastPrefsSig = next;
    write('workspace-state', payload);
  }
  $('#search').value = prefs.query || '';
  $('#sort').value = prefs.sort || 'new';
  $('#filter').value = prefs.source || '';
  for (const chip of all('[data-filter]'))
    chip.classList.toggle('active', chip.dataset.filter === $('#filter').value);
  function getList() {
    const q = $('#search').value.toLocaleLowerCase(),
      queryKey = artistKey(q),
      source = $('#filter').value;
    const list = live().filter((j) => {
      const m = ctx.music(j),
        key = (m.key || '') + ' ' + (m.scale || '');
      const colItems = Object.hasOwn(collections, collection.value)
        ? collections[collection.value]
        : [];
      return (
        (!source || j.service === source) &&
        (!$('#favorites').checked || j.favorite) &&
        (!collection.value || colItems.includes(j.id)) &&
        ((queryKey && artistKey(j.artist || '').includes(queryKey)) ||
          [j.title, j.artist, j.url, ...(j.tags || [])]
            .filter(Boolean)
            .join(' ')
            .toLocaleLowerCase()
            .includes(q)) &&
        (!filters.bpmMin || m.bpm >= +filters.bpmMin) &&
        (!filters.bpmMax || (m.bpm && m.bpm <= +filters.bpmMax)) &&
        (!filters.key || key.toLowerCase().includes(filters.key.toLowerCase())) &&
        (!filters.durationMin || j.duration >= +filters.durationMin) &&
        (!filters.durationMax || j.duration <= +filters.durationMax)
      );
    });
    return list.sort(
      $('#sort').value === 'title'
        ? (a, b) => a.title.localeCompare(b.title, 'ru')
        : $('#sort').value === 'old'
          ? (a, b) => a.created - b.created
          : (a, b) => b.created - a.created,
    );
  }
  async function trash(ids) {
    const done = [];
    for (const id of ids) {
      try {
        await post('/api/trash/' + id);
      } catch (error) {
        report(error);
        continue;
      }
      done.push(id);
      selected.delete(id);
      if (ctx.playing() === id) {
        ctx.audio.pause();
        ctx.audio.removeAttribute('src');
        ctx.clearPlaying();
      }
    }
    queue = queue.filter((id) => !done.includes(id));
    write('play-queue', queue);
    signature = '';
    inspectorSig = '';
    await ctx.refresh();
    if (!done.length) return;
    for (const old of all('.undo-toast')) old.remove();
    const n = el('div', undefined, 'undo-toast');
    n.append(
      el('span', 'Удалено: ' + done.length),
      button(
        'Отменить',
        guard(async () => {
          for (const id of done) await post('/api/restore/' + id);
          n.remove();
          await ctx.refresh();
        }),
      ),
    );
    document.body.append(n);
    setTimeout(() => n.remove(), 12000);
  }
  function trackMenu(j, anchor) {
    closePopup();
    const menu = el('div', undefined, 'select-popup action-popup');
    for (const [title, fn] of [
      ['Слушать', () => play(j)],
      ['Включить следующим', () => enqueue(j)],
      ['Обрезать трек', () => ctx.trim(j)],
      ['Изменить данные', () => ctx.action(j, 'Теги файла')],
      ['Удалить из библиотеки', () => trash([j.id])],
    ])
      menu.append(
        button(
          title,
          guard(async () => {
            closePopup();
            await fn();
          }),
        ),
      );
    document.body.append(menu);
    positionPopup(menu, anchor);
    popup = { node: menu, owner: anchor };
  }
  function renderInspector() {
    const j = job(ctx.inspected()) || live().find((j) => j.status === 'done'),
      panel = $('#track-inspector'),
      sig = JSON.stringify(j);
    if (inspectorSig === sig) return;
    inspectorSig = sig;
    panel.replaceChildren();
    if (!j) {
      panel.append(
        el('h2', 'Ваши треки'),
        el('p', 'Выберите трек в библиотеке, чтобы посмотреть детали.', 'muted'),
      );
      return;
    }
    const top = el('div', undefined, 'panel-heading');
    top.append(
      el('h2', 'Трек'),
      ctx.favorite(j),
      iconButton('close', 'Закрыть панель', () =>
        document.body.classList.remove('inspector-drawer'),
      ),
    );
    top.lastChild.classList.add('context-close');
    const art = el('div', undefined, 'inspector-art');
    art.append(ctx.cover(j));
    panel.append(
      top,
      art,
      el('h2', j.title, 'inspector-title'),
      el('p', j.artist || 'Неизвестный исполнитель', 'inspector-artist'),
    );
    if (j.status !== 'done') {
      panel.append(el('p', j.error || ctx.statuses[j.status], 'inspector-warning'));
      if ((j.url || j.kind === 'trim') && ['error', 'canceled'].includes(j.status))
        panel.append(
          button(
            'Повторить загрузку',
            guard(async () => {
              await post('/api/retry/' + j.id);
              await ctx.refresh();
            }),
            'primary',
            'refresh',
          ),
        );
      return;
    }
    const m = ctx.music(j),
      metrics = el('div', undefined, 'inspector-metrics');
    metrics.append(
      ctx.metric(m.bpm || '—', 'BPM'),
      ctx.metric(m.key ? m.key + (m.scale ? ' ' + m.scale : '') : '—', 'Тональность'),
    );
    const source = el('div', undefined, 'metric-source'),
      labels = { manual: 'Вручную', description: 'Из описания', algorithm: 'Оценка алгоритма' };
    source.append(
      el(
        'span',
        [...new Set([labels[m.bpmSource], labels[m.keySource]].filter(Boolean))].join(' · ') ||
          'Ещё не определено',
      ),
      iconButton('edit', 'Исправить BPM / ключ', () => ctx.action(j, 'Исправить BPM / ключ')),
    );
    panel.append(metrics, source);
    const primary = el('div', undefined, 'inspector-actions');
    const download = el('a', 'Сохранить', 'download-link');
    download.prepend(icon('download'));
    download.href = '/api/files/' + j.id;
    download.download = '';
    primary.append(
      button('Слушать', () => play(j), 'primary', 'play'),
      download,
    );
    panel.append(primary);
    const actions = el('div', undefined, 'visible-track-actions');
    const analyzeBtn = button(
      j.analysisStatus === 'running' ? 'Анализ…' : 'Определить BPM / тональность',
      guard(async () => {
        analyzeBtn.disabled = true;
        try {
          await post('/api/analyze/' + j.id);
          await ctx.refresh();
        } catch (e) {
          analyzeBtn.disabled = false;
          throw e;
        }
      }),
      '',
      'refresh',
    );
    analyzeBtn.disabled = j.analysisStatus === 'running';
    actions.append(
      button('Обрезать трек', () => ctx.trim(j), '', 'scissors'),
      button('Изменить данные', () => ctx.action(j, 'Теги файла'), '', 'edit'),
      analyzeBtn,
      button('Редактировать теги', () => ctx.action(j, '# Теги'), '', 'library'),
      button('Включить следующим', () => enqueue(j), '', 'queue'),
    );
    if (window.desktop?.showFile)
      actions.append(
        button(
          'Показать в папке',
          guard(() => window.desktop.showFile(j.id)),
          '',
          'folder',
        ),
      );
    if (j.url)
      actions.append(
        button(
          'Открыть оригинал',
          guard(() => ctx.openOriginal(j)),
          '',
          'external',
        ),
      );
    actions.append(
      button(
        'Удалить из библиотеки',
        guard(() => trash([j.id])),
        'danger',
        'trash',
      ),
    );
    panel.append(actions);
    if (j.tags?.length) {
      const tagsBox = el('div', undefined, 'inspector-tags');
      for (const tag of j.tags) {
        tagsBox.append(
          button('#' + tag, () => {
            $('#search').value = tag;
            signature = '';
            render();
          }),
        );
      }
      panel.append(tagsBox);
    }
    for (const message of [
      j.error,
      j.analysisError,
      j.exportError,
      j.coverWarning,
      j.missing ? 'Файл отсутствует на диске. Восстановите резервную копию.' : '',
    ])
      if (message) panel.append(el('p', message, 'inspector-warning'));
  }
  function renderQueue() {
    const pending = live().filter((j) => !['done', 'canceled'].includes(j.status));
    const activeCount = pending.filter((j) => j.status !== 'error').length;
    document.body.classList.toggle('has-downloads', pending.length > 0);
    const nextQueueSig = JSON.stringify([
      activeCount,
      pending.map((j) => [j.id, j.status, Math.round(j.progress || 0), j.title, j.url, j.error]),
    ]);
    if (nextQueueSig === queueSig) return;
    queueSig = nextQueueSig;
    $('#queue-count').textContent = activeCount;
    const fragment = document.createDocumentFragment();
    if (!pending.length)
      fragment.append(
        el('p', 'Загрузок пока нет. Добавьте ссылку в разделе «Скачать».', 'queue-empty'),
      );
    for (const j of pending) {
      const row = el('div', undefined, 'queue-item'),
        art = el('div', undefined, 'queue-art'),
        copy = el('div', undefined, 'queue-copy');
      art.append(ctx.cover(j));
      copy.append(
        el('strong', j.title || j.url),
        el(
          'small',
          ctx.statuses[j.status] + (j.progress ? ' · ' + Math.round(j.progress) + '%' : ''),
        ),
      );
      if (j.status === 'error') {
        copy.append(el('p', j.error, 'queue-error'));
        row.append(
          art,
          copy,
          iconButton(
            'refresh',
            'Повторить',
            guard(async () => {
              await post('/api/retry/' + j.id);
              await ctx.refresh();
            }),
          ),
        );
      } else {
        const progress = el('progress');
        progress.max = 100;
        progress.value = j.progress;
        copy.append(progress);
        row.append(
          art,
          copy,
          iconButton(
            'close',
            'Отменить',
            guard(async () => {
              await post('/api/cancel/' + j.id);
              await ctx.refresh();
            }),
          ),
        );
      }
      fragment.append(row);
    }
    $('#queue').replaceChildren(fragment);
  }
  function syncSelection() {
    const inspected = ctx.inspected();
    for (const tile of document.querySelectorAll('#jobs .track-tile')) {
      const id = tile.dataset.id;
      const isSelected = selected.has(id);
      tile.classList.toggle('selected', id === inspected);
      tile.classList.toggle('bulk-selected', isSelected);
      const box = tile.querySelector('.track-select');
      if (box && box.checked !== isSelected) box.checked = isSelected;
    }
    bulk.hidden = !selected.size;
    count.textContent = 'Выбрано: ' + selected.size;
  }
  function render() {
    const allLive = live();
    const liveById = new Map(allLive.map((j) => [j.id, j]));
    if (!liveById.has(ctx.inspected()))
      ctx.setInspected(allLive.find((j) => j.status === 'done')?.id || allLive[0]?.id);
    currentList = getList();
    for (const id of selected) if (!liveById.has(id)) selected.delete(id);
    const libraryVisible = !$('#library-page').hidden;
    if (libraryVisible) {
      const listSig = JSON.stringify([
        view,
        currentList.map((j) => {
          const base = [
            j.id,
            j.title,
            j.artist,
            j.duration,
            j.format,
            j.status,
            j.cover,
            j.modified,
            j.favorite,
          ];
          if (view === 'table') {
            const m = ctx.music(j);
            base.push(m.bpm, m.key, m.scale);
          }
          return base;
        }),
      ]);
      if (listSig !== signature) {
        signature = listSig;
        $('#jobs').className = 'library-view view-' + view;
        $('#jobs').replaceChildren(
          ...(currentList.length
            ? renderLibrary(currentList, view, {
                ...ctx,
                selected,
                enqueue,
                menu: trackMenu,
                select: (id, checked) => {
                  checked ? selected.add(id) : selected.delete(id);
                  syncSelection();
                },
                open: (j) => {
                  ctx.setInspected(j.id);
                  document.body.classList.add('inspector-drawer');
                  inspectorSig = '';
                  syncSelection();
                  renderInspector();
                },
                play,
                trash: (id) => guard(() => trash([id]))(),
              })
            : [
                el(
                  'div',
                  'Здесь пока нет треков. Измените фильтры, найдите музыку или добавьте файлы.',
                  'empty',
                ),
              ]),
        );
      }
      syncSelection();
      $('#library-total').textContent = pluralTracks(currentList.length);
    }
    $('#count').textContent = allLive.filter((j) => j.status === 'done').length;
    const recent = allLive
      .slice()
      .sort((a, b) => b.created - a.created)
      .slice(0, 4);
    const nextRecentSig = JSON.stringify(
      recent.map((j) => [j.id, j.title, j.artist, j.status, j.duration, j.cover, j.modified]),
    );
    if (nextRecentSig !== recentSig) {
      recentSig = nextRecentSig;
      $('#recent').replaceChildren(
        ...(recent.length
          ? recent.map(ctx.compact)
          : [el('div', 'Добавьте первую ссылку или аудиофайл.', 'empty')]),
      );
    }
    if (libraryVisible) renderInspector();
    renderQueue();
    const playing = liveById.get(ctx.playing());
    if (playing && !isSoundCloud()) {
      const nextPlayingSig = JSON.stringify([
        playing.id,
        playing.title,
        playing.artist,
        playing.cover,
        playing.modified,
        playing.favorite,
      ]);
      if (nextPlayingSig !== playingInfoSig) {
        playingInfoSig = nextPlayingSig;
        ctx.playerInfo(playing);
      }
    } else if (!playing) {
      playingInfoSig = '';
    }
    syncPlayer();
    savePreferences();
    if (!restored) {
      restored = true;
      const id = read('last-track', null),
        j = job(id);
      if (j) ctx.restore(j, positionByTrack[id] || 0);
      if (!document.body.classList.contains('music-platform') && !read('intro-complete', false))
        setTimeout(() => {
          if (!read('intro-complete', false)) showIntro();
        }, 400);
    }
    renderPlaybackQueue();
  }
  function enqueue(j) {
    if (j.status !== 'done') return;
    if (ctx.enqueueTrack?.(j)) return;
    const current = ctx.playing();
    if (j.id === current) {
      toast('Этот трек уже играет');
      return;
    }
    if (!queue.length && current) queue = [current];
    queue = queue.filter((id) => id !== j.id);
    const at = queue.indexOf(current);
    queue.splice(at < 0 ? queue.length : at + 1, 0, j.id);
    manualQueue = true;
    write('play-queue', queue);
    renderPlaybackQueue();
    toast('Следующим: ' + j.title);
  }
  async function play(j, keepQueue = false) {
    clearOnline();
    if (!keepQueue) {
      manualQueue = false;
      queue = currentList.filter((item) => item.status === 'done').map((item) => item.id);
      if (!queue.includes(j.id))
        queue = live()
          .filter((item) => item.status === 'done')
          .map((item) => item.id);
      if (shuffle) queue = [j.id, ...shuffled(queue.filter((id) => id !== j.id))];
      write('play-queue', queue);
    } else if (!queue.includes(j.id)) {
      queue.unshift(j.id);
      write('play-queue', queue);
    }
    ab = { a: null, b: null, on: false };
    write('last-track', j.id);
    const byId = new Map(live().map((item) => [item.id, item]));
    await ctx.play(j, queue.map((id) => byId.get(id)).filter(Boolean));
    syncPlayer();
  }
  function adjacent(direction, ended = false) {
    if (online?.service === 'soundcloud') {
      if (ended && repeat === 'one') {
        widget?.seekTo(0);
        widget?.play();
        return;
      }
      let next = onlineQueue.findIndex((j) => j.url === online.url) + direction;
      if (repeat === 'all' && onlineQueue.length)
        next = (next + onlineQueue.length) % onlineQueue.length;
      if (onlineQueue[next]) ctx.openOnline(onlineQueue[next]);
      return;
    }
    queue = queue.filter((id) => job(id)?.status === 'done');
    if (!queue.length)
      queue = live()
        .filter((j) => j.status === 'done')
        .map((j) => j.id);
    const current = ctx.playing();
    if (ended && repeat === 'one') {
      ctx.audio.currentTime = 0;
      ctx.audio.play().catch(report);
      return;
    }
    let index = queue.indexOf(current),
      next = index + direction;
    if (next < 0 || next >= queue.length) {
      if (repeat === 'all') next = (next + queue.length) % queue.length;
      else return;
    }
    if (job(queue[next])) play(job(queue[next]), true);
  }
  const transport = $('.transport'),
    shuffleButton = iconButton('shuffle', 'Перемешивание', () => {
      shuffle = !shuffle;
      if (shuffle) {
        const id = ctx.playing();
        queue = [...(id ? [id] : []), ...shuffled(queue.filter((v) => v !== id))];
        write('play-queue', queue);
      }
      write('shuffle', shuffle);
      syncPlayer();
      renderPlaybackQueue();
    }),
    repeatButton = iconButton('repeat', 'Повтор', () => {
      repeat = { off: 'all', all: 'one', one: 'off' }[repeat];
      write('repeat', repeat);
      syncPlayer();
    });
  transport.prepend(shuffleButton);
  transport.append(repeatButton);
  const queueButton = iconButton('queue', 'Очередь прослушивания', () => {
    drawer.hidden = !drawer.hidden;
    renderPlaybackQueue();
  });
  $('.player-volume').append(queueButton);
  const drawer = el('aside', undefined, 'playback-drawer');
  drawer.id = 'playback-drawer';
  drawer.hidden = true;
  drawer.setAttribute('aria-label', 'Очередь прослушивания');
  document.body.append(drawer);
  function renderPlaybackQueue() {
    if (drawer.hidden) return;
    drawer.replaceChildren();
    const heading = el('div', undefined, 'panel-heading');
    heading.append(
      el('h2', 'Далее'),
      iconButton('close', 'Закрыть очередь', () => (drawer.hidden = true)),
    );
    drawer.append(heading);
    if (!queue.length) drawer.append(el('p', 'Выберите трек или нажмите «Включить следующим».'));
    let dragged;
    queue.forEach((id, i) => {
      const j = job(id);
      if (!j) return;
      const row = el('div', undefined, 'playback-row');
      row.draggable = true;
      row.ondragstart = () => (dragged = i);
      row.ondragend = () => (dragged = undefined);
      row.ondragover = (e) => {
        if (dragged !== undefined) e.preventDefault();
      };
      row.ondrop = (e) => {
        if (dragged === undefined) return;
        e.preventDefault();
        e.stopPropagation();
        const copy = queue.slice(),
          [movedId] = copy.splice(dragged, 1);
        dragged = undefined;
        copy.splice(i, 0, movedId);
        queue = copy;
        manualQueue = true;
        write('play-queue', queue);
        renderPlaybackQueue();
      };
      row.append(
        button(j.title, () => play(j, true), ctx.playing() === id ? 'active' : ''),
        iconButton('close', 'Убрать из очереди', () => {
          queue.splice(i, 1);
          write('play-queue', queue);
          renderPlaybackQueue();
        }),
      );
      drawer.append(row);
    });
  }
  const position = () =>
    new Promise((resolve) => {
      if (online?.service === 'soundcloud') {
        if (widget) widget.getPosition((ms) => resolve(ms / 1000));
        else resolve(null);
      } else resolve(ctx.audio.currentTime);
    });
  const abControls = el('div', undefined, 'ab-controls'),
    aButton = button('A', async () => {
      const at = await position();
      if (at === null) return;
      ab.a = at;
      ab.b = null;
      ab.on = false;
      syncPlayer();
    }),
    bButton = button('B', async () => {
      const at = await position();
      if (at === null) return;
      if (ab.a === null || at <= ab.a + 0.1)
        return toast('Сначала отметьте A, затем выберите точку B позже по треку.');
      ab.b = at;
      ab.on = true;
      syncPlayer();
    }),
    loopButton = button('A–B', () => {
      if (ab.a === null || ab.b === null) return toast('Отметьте начало A и конец B.');
      ab.on = !ab.on;
      syncPlayer();
    });
  aButton.title = 'Начало повторяемого участка';
  bButton.title = 'Конец повторяемого участка';
  abControls.append(aButton, bButton, loopButton);
  const loopPanel = el('div', undefined, 'player-loop-panel');
  loopPanel.hidden = true;
  loopPanel.id = 'player-loop-panel';
  loopPanel.append(
    el('strong', 'Повтор фрагмента'),
    el('p', 'Отметьте начало A и конец B во время прослушивания.'),
    abControls,
  );
  const loopToggle = button(
    'A–B',
    () => {
      loopPanel.hidden = !loopPanel.hidden;
      loopToggle.setAttribute('aria-expanded', String(!loopPanel.hidden));
    },
    'loop-toggle',
  );
  loopToggle.title = 'Повторить фрагмент';
  loopToggle.setAttribute('aria-label', 'Повторить фрагмент');
  loopToggle.setAttribute('aria-expanded', 'false');
  loopToggle.setAttribute('aria-controls', loopPanel.id);
  $('.player-volume').insertBefore(loopToggle, queueButton);
  $('.player-volume').append(loopPanel);
  document.addEventListener('pointerdown', (e) => {
    if (!loopPanel.contains(e.target) && !loopToggle.contains(e.target)) {
      loopPanel.hidden = true;
      loopToggle.setAttribute('aria-expanded', 'false');
    }
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!loopPanel.hidden) {
        loopPanel.hidden = true;
        loopToggle.setAttribute('aria-expanded', 'false');
        loopToggle.focus();
      }
      if (!drawer.hidden) drawer.hidden = true;
    }
  });
  const seekTip = el('span', undefined, 'seek-tooltip');
  $('.timeline').append(seekTip);
  $('#seek').addEventListener('pointermove', (e) => {
    const r = $('#seek').getBoundingClientRect(),
      duration = isSoundCloud() ? onlineDuration : ctx.audio.duration;
    seekTip.textContent = ctx.time(
      Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)) * (duration || 0),
    );
    seekTip.style.left = e.clientX - $('.timeline').getBoundingClientRect().left + 'px';
  });
  $('#seek').addEventListener('pointerleave', () => (seekTip.textContent = ''));
  function syncPlayer() {
    $('#player-favorite').disabled = isSoundCloud() || !ctx.playing();
    $('#player-trim').disabled = isSoundCloud() || !ctx.playing();
    shuffleButton.classList.toggle('active', shuffle);
    shuffleButton.setAttribute('aria-pressed', shuffle);
    repeatButton.classList.toggle('active', repeat !== 'off');
    repeatButton.title =
      'Повтор: ' + { off: 'выключен', all: 'вся очередь', one: 'один трек' }[repeat];
    repeatButton.dataset.mode = repeat;
    loopButton.classList.toggle('active', ab.on);
    loopToggle.classList.toggle('active', ab.on);
    aButton.classList.toggle('active', ab.a !== null);
    bButton.classList.toggle('active', ab.b !== null);
    aButton.title = ab.a === null ? 'Начало участка' : 'A: ' + ctx.time(ab.a);
    bButton.title = ab.b === null ? 'Конец участка' : 'B: ' + ctx.time(ab.b);
    if (isSoundCloud()) {
      $('#player-title').textContent = online.title;
      $('#player-artist').textContent = (online.artist || '') + ' · SoundCloud';
      const playBtn = $('#play-pause'),
        playIcon = onlinePaused ? 'play' : 'pause';
      if (playBtn.dataset.iconState !== playIcon) {
        playBtn.dataset.iconState = playIcon;
        playBtn.replaceChildren(icon(playIcon));
        playBtn.setAttribute('aria-label', onlinePaused ? 'Воспроизвести' : 'Пауза');
      }
      playBtn.disabled = !widget;
      $('#player').classList.remove('is-empty');
      $('#seek').disabled = !widget;
      $('#seek').max = onlineDuration || 100;
      $('#seek').value = onlinePosition;
      $('#elapsed').textContent = ctx.time(onlinePosition);
      $('#duration').textContent = ctx.time(onlineDuration);
      const scVol = read('online-volume', 0.65);
      $('#volume').value = scVol;
      $('#volume').style.setProperty('--range-fill', scVol * 100 + '%');
      const muteBtn = $('#mute'),
        muted = +$('#volume').value === 0,
        muteIcon = muted ? 'muted' : 'volume';
      if (muteBtn.dataset.iconState !== muteIcon) {
        muteBtn.dataset.iconState = muteIcon;
        muteBtn.replaceChildren(icon(muteIcon));
        muteBtn.setAttribute('aria-label', muted ? 'Включить звук' : 'Выключить звук');
      }
      $('#seek').style.setProperty(
        '--range-fill',
        (onlineDuration ? (onlinePosition / onlineDuration) * 100 : 0) + '%',
      );
      for (const b of all('#previous,#next,#back10,#forward10')) b.disabled = !widget;
    }
  }
  function announce(source) {
    window.dispatchEvent(new CustomEvent('yoump3-audio-start', { detail: source }));
  }
  ctx.audio.addEventListener('play', () => announce('library'));
  function saveTrackPosition() {
    if (!ctx.playing()) return;
    markSaved = Date.now();
    positionByTrack[ctx.playing()] = ctx.audio.currentTime;
    write('track-positions', positionByTrack);
  }
  ctx.audio.addEventListener('pause', saveTrackPosition);
  ctx.audio.addEventListener('timeupdate', () => {
    if (isSoundCloud()) {
      syncPlayer();
      return;
    }
    if (ab.on && ab.b !== null && ctx.audio.currentTime >= ab.b) ctx.audio.currentTime = ab.a;
    if (Date.now() - markSaved > 10000 && ctx.playing()) saveTrackPosition();
  });
  ctx.audio.onended = () => {
    if (ab.on && ab.a !== null) {
      ctx.audio.currentTime = ab.a;
      ctx.audio.play().catch(report);
      return;
    }
    adjacent(1, true);
  };
  const toggle = () => {
    if (isSoundCloud()) {
      widget?.toggle();
      return;
    }
    if (!ctx.playing()) return;
    ctx.audio.paused ? ctx.audio.play().catch(report) : ctx.audio.pause();
  };
  $('#play-pause').onclick = toggle;
  let volumeBeforeMute = ctx.audio.volume || 0.65;
  const setVolume = (value) => {
    value = Math.max(0, Math.min(1, value));
    if (isSoundCloud()) {
      widget?.setVolume(value * 100);
      write('online-volume', value);
      if (onlineVolume) {
        onlineVolume.value = value;
        onlineVolume.style.setProperty('--range-fill', value * 100 + '%');
        $('.online-volume output').textContent = Math.round(value * 100) + '%';
      }
    } else {
      if (ctx.audio.volume > 0) volumeBeforeMute = ctx.audio.volume;
      ctx.audio.volume = value;
      ctx.audio.muted = false;
      write('volume', value);
    }
    $('#volume').value = value;
    $('#volume').style.setProperty('--range-fill', value * 100 + '%');
    ctx.sync();
  };
  $('#volume').oninput = () => setVolume(+$('#volume').value);
  const wheelVolume = (e) => {
    if (!e.deltaY || (isSoundCloud() && !widget)) return;
    e.preventDefault();
    setVolume(
      (isSoundCloud() ? read('online-volume', 0.65) : ctx.audio.muted ? 0 : ctx.audio.volume) -
        Math.sign(e.deltaY) * 0.05,
    );
  };
  // Capture only the volume control, so scrolling over the player still scrolls normally.
  const volumeControl = el('div', undefined, 'volume-control');
  $('#mute').before(volumeControl);
  volumeControl.append($('#mute'), $('#volume'));
  volumeControl.title = 'Громкость · колесо мыши';
  volumeControl.addEventListener('wheel', wheelVolume, { passive: false });
  $('#mute').onclick = () => {
    if (isSoundCloud()) {
      if (!widget) return;
      widget.getVolume((v) => {
        if (v > 0) {
          write('online-before-mute', v / 100);
          setVolume(0);
        } else setVolume(read('online-before-mute', 0.65));
      });
    } else {
      if (ctx.audio.muted || ctx.audio.volume === 0)
        setVolume(ctx.audio.volume || volumeBeforeMute);
      else {
        volumeBeforeMute = ctx.audio.volume;
        ctx.audio.muted = true;
        ctx.sync();
      }
    }
  };
  const seek = (delta) => {
    ab.on = false;
    syncPlayer();
    if (isSoundCloud()) {
      if (!widget) return;
      widget.getPosition((ms) =>
        widget.seekTo(Math.max(0, Math.min(onlineDuration * 1000, ms + delta * 1000))),
      );
    } else if (Number.isFinite(ctx.audio.duration))
      ctx.audio.currentTime = Math.max(
        0,
        Math.min(ctx.audio.duration, ctx.audio.currentTime + delta),
      );
  };
  const syncSeekStepLabels = () => {
    const step = read('seek-step', 5);
    $('#back10').textContent = '−' + step;
    $('#back10').setAttribute('aria-label', 'Назад на ' + step + ' секунд');
    $('#forward10').textContent = '+' + step;
    $('#forward10').setAttribute('aria-label', 'Вперёд на ' + step + ' секунд');
  };
  syncSeekStepLabels();
  $('#back10').onclick = () => seek(-read('seek-step', 5));
  $('#forward10').onclick = () => seek(read('seek-step', 5));
  $('#seek').oninput = () => {
    ab.on = false;
    const target = +$('#seek').value;
    if (isSoundCloud()) {
      if (!widget) return;
      onlinePosition = target;
      widget.seekTo(target * 1000);
    } else {
      ctx.audio.currentTime = target;
    }
    syncPlayer();
  };
  let onlineVolume, apiPromise;
  function widgetAPI() {
    if (window.SC?.Widget) return Promise.resolve();
    if (!apiPromise)
      apiPromise = new Promise((resolve, reject) => {
        const script = el('script');
        script.src = 'https://w.soundcloud.com/player/api.js';
        script.onload = resolve;
        script.onerror = () => {
          apiPromise = null;
          script.remove();
          reject(Error('Не удалось подключить управление SoundCloud.'));
        };
        document.head.append(script);
      });
    return apiPromise;
  }
  async function attachOnline(item) {
    const token = ++onlineToken;
    online = item;
    onlineQueue = ctx.onlineItems().filter((j) => j.service === item.service);
    ab = { a: null, b: null, on: false };
    if (item.service === 'soundcloud') {
      $('#player-art').replaceChildren(ctx.cover(item));
      syncPlayer();
    }
    if (item.service !== 'soundcloud') return;
    const controls = el('div', undefined, 'online-volume'),
      label = el('label', 'Громкость SoundCloud'),
      value = el('output');
    onlineVolume = el('input');
    onlineVolume.type = 'range';
    onlineVolume.min = 0;
    onlineVolume.max = 1;
    onlineVolume.step = 0.01;
    onlineVolume.value = read('online-volume', 0.65);
    onlineVolume.style.setProperty('--range-fill', +onlineVolume.value * 100 + '%');
    onlineVolume.setAttribute('aria-label', 'Громкость SoundCloud');
    onlineVolume.disabled = true;
    onlineVolume.oninput = () => {
      setVolume(+onlineVolume.value);
      value.textContent = Math.round(+onlineVolume.value * 100) + '%';
    };
    label.append(onlineVolume, value);
    controls.append(label);
    controls.addEventListener('wheel', wheelVolume, { passive: false });
    $('#online-frame').after(controls);
    try {
      await widgetAPI();
      if (token !== onlineToken) return;
      const frame = $('#online-frame iframe');
      if (!frame) return;
      const w = window.SC.Widget(frame);
      w.bind(window.SC.Widget.Events.READY, () => {
        if (token !== onlineToken) return;
        widget = w;
        onlineVolume.disabled = false;
        w.setVolume(+onlineVolume.value * 100);
        value.textContent = Math.round(+onlineVolume.value * 100) + '%';
        w.getDuration((ms) => {
          if (token !== onlineToken) return;
          onlineDuration = ms / 1000;
          syncPlayer();
        });
      });
      w.bind(window.SC.Widget.Events.PLAY, () => {
        if (token !== onlineToken) return;
        onlinePaused = false;
        announce('online');
        syncPlayer();
      });
      w.bind(window.SC.Widget.Events.PAUSE, () => {
        if (token === onlineToken) {
          onlinePaused = true;
          syncPlayer();
        }
      });
      w.bind(window.SC.Widget.Events.PLAY_PROGRESS, (e) => {
        if (token === onlineToken) {
          onlinePosition = e.currentPosition / 1000;
          if (ab.on && ab.b !== null && onlinePosition >= ab.b) {
            w.seekTo(ab.a * 1000);
            onlinePosition = ab.a;
          }
          syncPlayer();
        }
      });
      w.bind(window.SC.Widget.Events.FINISH, () => {
        if (token === onlineToken) adjacent(1, true);
      });
      w.bind(window.SC.Widget.Events.ERROR, () => {
        if (token === onlineToken)
          toast('SoundCloud не смог воспроизвести трек. Откройте оригинал.');
      });
    } catch (e) {
      if (token === onlineToken) report(e);
    }
  }
  function clearOnline() {
    if (!online) return;
    ab = { a: null, b: null, on: false };
    onlineToken++;
    widget?.pause();
    widget = null;
    online = null;
    onlinePaused = true;
    onlineDuration = 0;
    onlinePosition = 0;
    $('.online-volume')?.remove();
    const j = job(ctx.playing());
    if (j) ctx.playerInfo(j);
    else {
      // Reset only the embed labels. A catalog stream may own the audio element.
      $('#player-title').textContent = 'Выберите трек';
      $('#player-artist').textContent = '';
    }
    $('#player-favorite').disabled = !j;
    $('#player-trim').disabled = !j;
    $('#volume').value = ctx.audio.volume;
    $('#seek').max = Number.isFinite(ctx.audio.duration) ? ctx.audio.duration : 100;
    $('#seek').value = ctx.audio.currentTime || 0;
    $('#elapsed').textContent = ctx.time(ctx.audio.currentTime);
    $('#duration').textContent = ctx.time(ctx.audio.duration);
    $('#volume').style.setProperty('--range-fill', ctx.audio.volume * 100 + '%');
    $('#seek').style.setProperty(
      '--range-fill',
      (ctx.audio.duration ? (ctx.audio.currentTime / ctx.audio.duration) * 100 : 0) + '%',
    );
    if (j) ctx.sync();
  }
  // Resize the inspector without changing the application minimum width.
  const panel = $('#context-panel'),
    resize = el('div', undefined, 'panel-resizer');
  resize.tabIndex = 0;
  resize.setAttribute('role', 'separator');
  resize.setAttribute('aria-label', 'Ширина правой панели');
  resize.setAttribute('aria-orientation', 'vertical');
  panel.before(resize);
  let savedPanelWidth = read('panel-width', 310);
  function setWidth(width, persist = true) {
    const sidebarWidth =
      Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--sidebar')) ||
      216;
    const max = Math.min(500, innerWidth - sidebarWidth - 620),
      v = Math.max(240, Math.min(Math.max(240, max), width));
    document.documentElement.style.setProperty('--panel', v + 'px');
    if (persist) {
      savedPanelWidth = v;
      write('panel-width', v);
    }
    resize.setAttribute('aria-valuenow', v);
    resize.setAttribute('aria-valuemin', 240);
    resize.setAttribute('aria-valuemax', Math.max(240, max));
  }
  setWidth(savedPanelWidth, false);
  window.addEventListener('resize', () => setWidth(savedPanelWidth, false));
  let resizing = false;
  resize.onpointerdown = (e) => {
    resizing = true;
    resize.setPointerCapture(e.pointerId);
    document.body.classList.add('panel-resizing');
  };
  resize.onpointermove = (e) => {
    if (resizing) setWidth(innerWidth - e.clientX, false);
  };
  resize.onpointerup = resize.onpointercancel = (e) => {
    if (!resizing) return;
    resizing = false;
    document.body.classList.remove('panel-resizing');
    if (resize.hasPointerCapture(e.pointerId)) resize.releasePointerCapture(e.pointerId);
    setWidth(panel.clientWidth, true);
  };
  resize.ondblclick = () => setWidth(310, true);
  resize.onkeydown = (e) => {
    if (['ArrowLeft', 'ArrowRight'].includes(e.key)) {
      e.preventDefault();
      setWidth(panel.clientWidth + (e.key === 'ArrowLeft' ? 20 : -20), true);
    }
  };
  const collapse = $('#toggle-context-panel');
  const syncPanelInert = () => {
    const narrow = innerWidth <= 1110;
    const { mode, page, studioView } = document.body.dataset;
    const library = page === 'library' || page === 'favorites';
    const wide =
      mode === 'listener' ||
      page === 'settings' ||
      (library && studioView === 'catalog') ||
      (!library && page !== 'download' && !document.body.classList.contains('has-downloads'));
    panel.hidden = wide;
    resize.hidden = wide;
    const visible =
      !wide &&
      (narrow
        ? document.body.classList.contains('inspector-drawer')
        : !document.body.classList.contains('panel-hidden'));
    panel.inert = !visible;
    collapse.hidden = wide;
    collapse.classList.toggle('active', visible);
    collapse.setAttribute('aria-expanded', String(visible));
  };
  document.addEventListener('pointerdown', (e) => {
    if (!e.target.closest('#context-panel,#toggle-context-panel,dialog,[popover],.panel-resizer'))
      document.body.classList.remove('inspector-drawer');
  });
  collapse.onclick = () => {
    document.body.classList.toggle(innerWidth <= 1110 ? 'inspector-drawer' : 'panel-hidden');
    syncPanelInert();
  };
  new MutationObserver(syncPanelInert).observe(document.body, {
    attributes: true,
    attributeFilter: ['class', 'data-mode', 'data-page', 'data-studio-view'],
  });
  window.addEventListener('resize', syncPanelInert);
  syncPanelInert();
  const helpButton = button('Как пользоваться', showIntro, 'text-button', 'help');
  $('.sidebar-bottom').prepend(helpButton);
  function showIntro() {
    if (document.querySelector('dialog[open]')) return;
    const d = el('dialog', undefined, 'intro-dialog'),
      pages = [
        [
          'Музыка остаётся у вас',
          'Найдите трек в поиске или вставьте ссылку. YouMP3 определит сервис; несколько ссылок можно добавить сразу.',
        ],
        [
          'Ваша библиотека',
          'Добавляйте файлы перетаскиванием. Выбирайте вид, фильтруйте по BPM и тональности, собирайте подборки и выделяйте несколько треков.',
        ],
        [
          'Плеер и работа со звуком',
          'Пробел — пауза, стрелки — перемотка и громкость. Кнопка очереди показывает следующие треки. A и B повторяют выбранный участок; обрезка открывается в панели трека.',
        ],
        [
          'Резервные копии и обновления',
          'В настройках можно сделать резервную копию с музыкой и настройками. Обновления скачиваются только по вашей кнопке.',
        ],
      ];
    let index = 0;
    const step = el('small'),
      title = el('h2'),
      text = el('p'),
      nav = el('div', undefined, 'dialog-actions'),
      back = button('Назад', () => {
        index--;
        draw();
      }),
      next = button(
        'Далее',
        () => {
          if (index === pages.length - 1) {
            write('intro-complete', true);
            d.close();
          } else {
            index++;
            draw();
          }
        },
        'primary',
      );
    nav.append(
      button(
        'Пропустить',
        () => {
          write('intro-complete', true);
          d.close();
        },
        'text-button',
      ),
      back,
      next,
    );
    d.append(icon('help'), step, title, text, nav);
    function draw() {
      step.textContent = 'Знакомство · ' + (index + 1) + ' / ' + pages.length;
      title.textContent = pages[index][0];
      text.textContent = pages[index][1];
      back.disabled = index === 0;
      next.querySelector('span').textContent = index === pages.length - 1 ? 'Начать' : 'Далее';
    }
    d.addEventListener('close', () => d.remove(), { once: true });
    document.body.append(d);
    draw();
    d.setAttribute('closedby', 'any');
    d.showModal();
  }
  const settings = $('.settings-card'),
    storage = el('section');
  storage.append(
    el('h2', 'Библиотека и резервная копия'),
    el(
      'p',
      'Копия сохраняет музыку и настройки обоих режимов, плейлисты, избранное, альбомы и подписки. При восстановлении настройки заменяются. Существующие плейлисты сохраняются. История и кеш не копируются.',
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
    if (r.warnings.length) toast(r.warnings.join('. '));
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
        ctx.audio.pause();
        clearOnline();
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
                  { confirm: 'Удалить файлы' },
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
  settings.append(storage);
  const stepSection = el('section');
  stepSection.append(el('h2', 'Управление плеером'));
  const stepLabel = el('label', 'Шаг перемотки'),
    stepSelect = el('select');
  stepSelect.setAttribute('aria-label', 'Шаг перемотки');
  for (const n of [5, 10, 15, 30]) stepSelect.append(new Option(n + ' секунд', n));
  stepSelect.value = read('seek-step', 5);
  stepSelect.onchange = () => {
    write('seek-step', +stepSelect.value);
    syncSeekStepLabels();
  };
  stepLabel.append(stepSelect);
  stepLabel.className = 'setting-field';
  const playerSettingsActions = el('div', undefined, 'settings-actions');
  playerSettingsActions.append(
    button('Горячие клавиши', showShortcuts),
    button('Повторить знакомство', showIntro),
  );
  stepSection.append(stepLabel, playerSettingsActions);
  settings.append(stepSection);
  function showShortcuts() {
    const d = el('dialog', undefined, 'shortcuts-dialog');
    d.append(el('h2', 'Горячие клавиши'));
    for (const [key, label] of [
      ['Пробел или K', 'Воспроизведение / пауза'],
      ['Ctrl + K', 'Перейти к поиску музыки'],
      ['← →', 'Перемотка (шаг задаётся в настройках)'],
      ['Shift + ← →', 'Перемотка на 15 секунд'],
      ['↑ ↓', 'Громкость ±5%'],
      ['M', 'Включить / выключить звук'],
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
        e.target.closest(
          '.custom-select,.select-popup,[role=separator],[role=tablist],[role=slider]',
        ) ||
        document.querySelector('dialog[open]')
      )
        return;
      const editing = e.target.matches('input,textarea,select') || e.target.isContentEditable;
      if ((e.ctrlKey || e.metaKey) && e.code === 'KeyK' && !e.altKey) {
        e.preventDefault();
        ctx.openCatalog();
        if ($('#catalog-mode-box').hidden) $('[data-search-source=catalog]').click();
        const input = $('#catalog-search-input');
        input.focus();
        input.select();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.code === 'KeyF') {
        const currentPage = ctx.pageName();
        if (currentPage === 'home') {
          e.preventDefault();
          ctx.openCatalog();
          $('#catalog-search-input')?.focus();
        } else if (currentPage === 'discover') {
          e.preventDefault();
          $($('#catalog-mode-box').hidden ? '#discover-query' : '#catalog-search-input').focus();
        } else if (currentPage === 'favorites' && document.body.dataset.mode === 'listener') {
          e.preventDefault();
          $('#favorites-search-input')?.focus();
        } else if (currentPage === 'library' || currentPage === 'favorites') {
          e.preventDefault();
          $(
            document.body.dataset.mode === 'listener' ||
              document.body.dataset.studioView === 'catalog'
              ? '#listener-library-search'
              : '#search',
          ).focus();
        }
        return;
      }
      if (editing || e.ctrlKey || e.metaKey || e.altKey) return;
      if (!online && ctx.handlePlayerKey?.(e, read('seek-step', 5))) {
        e.preventDefault();
        e.stopImmediatePropagation();
        return;
      }
      if (!ctx.playing() && !isSoundCloud() && e.key !== '?') return;
      let handled = true;
      switch (e.code) {
        case 'Space':
          if (e.target.closest('button,summary,a,[role=button]')) return;
          if (online && !isSoundCloud()) return;
          toggle();
          break;
        case 'ArrowLeft':
          seek(-(e.shiftKey ? 15 : read('seek-step', 5)));
          break;
        case 'ArrowRight':
          seek(e.shiftKey ? 15 : read('seek-step', 5));
          break;
        case 'ArrowUp':
          setVolume((isSoundCloud() ? read('online-volume', 0.65) : ctx.audio.volume) + 0.05);
          break;
        case 'ArrowDown':
          setVolume((isSoundCloud() ? read('online-volume', 0.65) : ctx.audio.volume) - 0.05);
          break;
        case 'KeyM':
          $('#mute').click();
          break;
        default:
          if (e.key === '?') showShortcuts();
          else handled = false;
      }
      if (handled) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    },
    true,
  );
  const notice = el('aside', undefined, 'update-notice');
  notice.hidden = true;
  notice.setAttribute('aria-live', 'polite');
  document.body.append(notice);
  let dismissedVersion = '',
    lastUpdateSig = '',
    lastRenderedUpdateSig = '';
  async function updateUpdates() {
    if (!window.desktop?.updateState) {
      if (lastRenderedUpdateSig !== 'no-desktop') {
        lastRenderedUpdateSig = 'no-desktop';
        $('#update-status').textContent = 'Обновления доступны в установленном приложении Windows.';
        $('#update-action').disabled = true;
      }
      return;
    }
    try {
      const s = await window.desktop.updateState();
      const sig = JSON.stringify(s);
      if (sig === lastRenderedUpdateSig) return;
      lastRenderedUpdateSig = sig;
      $('#update-dot').hidden = !['available', 'ready'].includes(s.status);
      $('#update-status').textContent =
        'Версия ' +
        s.version +
        ' · ' +
        (s.message || '') +
        (s.status === 'downloading' ? ' ' + (s.percent || 0) + '%' : '');
      const action = $('#update-action');
      action.textContent =
        s.status === 'available'
          ? 'Скачать обновление'
          : s.status === 'ready'
            ? 'Установить и перезапустить'
            : 'Проверить обновления';
      action.disabled = ['development', 'checking', 'downloading'].includes(s.status);
      action.onclick = guard(async () => {
        action.disabled = true;
        const result =
          s.status === 'available'
            ? await window.desktop.downloadUpdate()
            : s.status === 'ready'
              ? await window.desktop.installUpdate()
              : await window.desktop.checkUpdate();
        if (result?.error) toast(result.error);
        lastRenderedUpdateSig = '';
        await updateUpdates();
      });
      if (
        sig !== lastUpdateSig &&
        ['available', 'downloading', 'ready'].includes(s.status) &&
        dismissedVersion !== s.next
      ) {
        lastUpdateSig = sig;
        notice.replaceChildren(
          el('strong', s.status === 'ready' ? 'Обновление готово' : 'Доступна версия ' + s.next),
          el('p', s.message),
          button(
            s.status === 'ready'
              ? 'Установить'
              : s.status === 'downloading'
                ? 'Загрузка ' + (s.percent || 0) + '%'
                : 'Скачать обновление',
            () => action.click(),
            'primary',
          ),
          iconButton('close', 'Позже', () => {
            dismissedVersion = s.next;
            notice.hidden = true;
          }),
        );
        notice.querySelector('.primary').disabled = s.status === 'downloading';
        notice.hidden = false;
      } else if (!['available', 'downloading', 'ready'].includes(s.status)) {
        notice.hidden = true;
      }
    } catch {
      $('#update-status').textContent = 'Не удалось получить состояние обновления.';
    }
  }
  // Compact link entry with bounded automatic growth.
  const input = $('#url');
  input.rows = 1;
  input.style.resize = 'none';
  function fit() {
    input.style.height = 'auto';
    input.style.height = Math.min(150, Math.max(28, input.scrollHeight)) + 'px';
  }
  input.addEventListener('input', fit);
  new MutationObserver(fit).observe(input, { attributes: true, attributeFilter: ['rows'] });
  fit();
  const fade = el('div', undefined, 'trim-fades');
  for (const [id, label] of [
    ['trim-fade-in', 'Плавное начало, сек'],
    ['trim-fade-out', 'Плавный конец, сек'],
  ]) {
    const l = el('label', label),
      n = el('input');
    n.id = id;
    n.type = 'number';
    n.min = 0;
    n.max = 10;
    n.step = 0.05;
    n.value = 0.05;
    l.append(n);
    fade.append(l);
  }
  $('.trim-fields').after(fade);
  $('#trim-audio').addEventListener('play', () => announce('trim'));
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
  window.addEventListener('yoump3-before-pagehide', () => {
    saveTrackPosition();
    savePreferences();
  });
  return {
    render,
    renderInspector,
    renderQueue,
    play,
    adjacent,
    syncPlayer,
    attachOnline,
    clearOnline,
    updateUpdates,
    showIntro,
    importFiles,
    savePreferences,
    saveTrackPosition,
  };
}
