import './preferences.js';
import { mountWindowControls } from './window-controls.js';
import { installWorkspace } from './workspace.js';
import { installLiquidMotion } from './motion.js';
import { createIcon } from './icons.js';
import { resolvedMusic, descriptionMusic } from '/description-music.mjs';
import { MusicPlayer } from './ym-player-engine.js';
import { serializePlayback, parsePlayback } from './playback-session.js';
import { createYaMusicPlayerUI } from './ym-player-ui.js';
import { mountFloatingSidebar } from './ym-sidebar.js';
import { mountJellySlider } from './ym-jelly-slider.js';
import { mountPillGroups, selectPillButton, syncTabPill } from './ym-tab-pill.js';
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
document.body.dataset.mode = localStorage.getItem('app-mode') === 'studio' ? 'studio' : 'listener';
document.querySelectorAll('dialog').forEach((d) => d.setAttribute('closedby', 'any'));
const formats = {
  mp3: ['128', '192', '256', '320'],
  wav: ['16', '24'],
  flac: ['16', '24'],
  m4a: ['128', '192', '256'],
  opus: ['96', '128', '192'],
};
let selected = 'mp3',
  service = 'youtube',
  ready = false,
  jobs = [],
  signature = '';
function page(name) {
  if ($('#home-page')) $('#home-page').hidden = name !== 'home';
  if ($('#favorites-page')) $('#favorites-page').hidden = name !== 'favorites-listener';
  $('#download-page').hidden = name !== 'download';
  $('#library-page').hidden = name !== 'library';
  $('#settings-page').hidden = name !== 'settings';
  $('#discover-page').hidden = name !== 'discover';
  if ($('#detail-page')) $('#detail-page').hidden = name !== 'detail';
  document.body.dataset.service = name === 'discover' ? discoverService : service;
  for (const b of document.querySelectorAll('button[data-page]'))
    b.classList.toggle('active', b.dataset.page === name);
}
for (const b of document.querySelectorAll('button[data-page]'))
  b.onclick = () => page(b.dataset.page);
$('#all').onclick = () => page('library');
function source(value) {
  service = value;
  document.body.dataset.service = value;
  const sc = value === 'soundcloud';
  $('#headline').textContent = sc ? 'Треки из SoundCloud.' : 'Звук из YouTube.';
  $('#tagline').textContent = sc
    ? 'Сохраните любимый трек в нужном формате.'
    : 'Видео, Shorts и записи эфиров — в вашу библиотеку.';
  $('#source-label').textContent = sc ? 'Ссылка на трек' : 'Ссылка на видео';
  $('#url').placeholder = sc
    ? 'https://soundcloud.com/artist/track'
    : 'https://www.youtube.com/watch?v=…';
  $('#url').value = '';
  $('#message').textContent = '';
  for (const b of document.querySelectorAll('button[data-service]')) {
    b.classList.toggle('active', b.dataset.service === value);
    b.setAttribute('aria-selected', String(b.dataset.service === value));
  }
}
for (const b of document.querySelectorAll('button[data-service]')) {
  b.onclick = () => source(b.dataset.service);
  b.onkeydown = (e) => {
    if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
      source(service === 'youtube' ? 'soundcloud' : 'youtube');
      document.querySelector(`button[data-service="${service}"]`).focus();
    }
  };
}
source(service);
function choose(f) {
  selected = f;
  const host = $('#formats');
  if (!host.querySelector('button')) {
    for (const key of Object.keys(formats)) {
      const b = document.createElement('button');
      b.type = 'button';
      b.dataset.format = key;
      b.textContent = key.toUpperCase();
      b.onclick = () => choose(key);
      host.append(b);
    }
  }
  for (const b of host.querySelectorAll('button')) {
    const active = b.dataset.format === f;
    b.classList.toggle('active', active);
    b.setAttribute('aria-pressed', String(active));
  }
  $('#quality').replaceChildren(
    ...formats[f].map((v) => new Option(v + (['wav', 'flac'].includes(f) ? ' бит' : ' кбит/с'), v)),
  );
  $('#quality').value = ['wav', 'flac'].includes(f) ? '16' : formats[f].at(-1);
}
choose(selected);
async function api(url, options) {
  const headers = new Headers(options?.headers);
  if (!headers.has('X-YouMP3-Mode')) headers.set('X-YouMP3-Mode', document.body.dataset.mode);
  const res = await fetch(url, { ...options, headers }),
    data = await res.json();
  if (!res.ok) {
    const e = new Error(data.error || 'Ошибка запроса');
    e.data = data;
    throw e;
  }
  return data;
}
function button() {
  $('#submit').disabled = !ready;
  $('#submit').textContent = 'Добавить в очередь ↓';
}
$('#paste').onclick = async () => {
  try {
    $('#url').value = await (window.desktop
      ? window.desktop.readClipboard()
      : navigator.clipboard.readText());
  } catch {
    $('#message').textContent = 'Вставьте ссылку через Ctrl+V.';
  }
  $('#url').focus();
};
async function enqueue(url, force = false) {
  return api('/api/jobs', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      url,
      service: inferService(url),
      format: selected,
      quality: $('#quality').value,
      force,
    }),
  });
}
$('#convert').onsubmit = async (e) => {
  e.preventDefault();
  $('#submit').disabled = true;
  $('#duplicates').replaceChildren();
  const links = $('#url').value.split(/\s+/).filter(Boolean);
  let count = 0;
  const errors = [];
  for (const url of links) {
    try {
      await enqueue(url);
      count++;
    } catch (error) {
      if (error.data?.duplicateId) {
        const box = el('div', undefined, 'duplicate');
        box.append(el('span', 'Уже в библиотеке: ' + url));
        const b = el('button', 'Скачать ещё раз');
        b.onclick = async () => {
          b.disabled = true;
          try {
            await enqueue(url, true);
            box.remove();
            await refresh();
          } catch (e) {
            $('#message').textContent = e.message;
            b.disabled = false;
          }
        };
        box.append(b);
        $('#duplicates').append(box);
      } else errors.push(error.message);
    }
  }
  if (count && errors.length)
    $('#message').textContent =
      'Добавлено в очередь: ' + count + '. Ошибок: ' + errors.length + ' (' + errors[0] + ')';
  else if (count) $('#message').textContent = 'Добавлено в очередь: ' + count;
  else if (errors.length) $('#message').textContent = errors[0];
  await refresh();
  button();
};
const names = {
    youtube: 'YouTube',
    soundcloud: 'SoundCloud',
    import: 'Мой файл',
    archive: 'Архив',
  },
  statuses = {
    queued: 'Очередь',
    info: 'Информация…',
    downloading: 'Скачивание',
    converting: 'Конвертация…',
    error: 'Ошибка',
    done: 'Готово',
    canceled: 'Отменено',
  };
function el(tag, text, cls) {
  const n = document.createElement(tag);
  if (text !== undefined) n.textContent = text;
  if (cls) n.className = cls;
  if (tag === 'button') n.type = 'button';
  return n;
}
function metric(value, label) {
  const n = el('div', undefined, 'metric');
  n.append(el('b', value), el('span', label));
  return n;
}
function row(j) {
  const node = el('article', undefined, 'job'),
    top = el('div', undefined, 'job-top'),
    body = el('div', undefined, 'job-body');
  const meta = el('p');
  meta.append(
    el('span', names[j.service] || 'Архив', 'badge ' + j.service),
    document.createTextNode(
      `${j.format.toUpperCase()} · ${new Date(j.created).toLocaleDateString('ru-RU')}${j.size ? ' · ' + (j.size / 1048576).toFixed(1) + ' МБ' : ''} · ${statuses[j.status]}`,
    ),
  );
  body.append(el('strong', j.title), meta);
  if (j.status === 'error') body.append(el('p', j.error, 'error'));
  if (!['done', 'error', 'canceled'].includes(j.status)) {
    const p = el('progress');
    p.max = 100;
    p.value = j.progress;
    body.append(p);
  }
  const actions = el('div', undefined, 'job-actions');
  if (j.status === 'done') {
    const a = el('a', 'Сохранить ↓', 'download-link');
    a.href = '/api/files/' + j.id;
    a.download = '';
    actions.append(a);
    const b = el(
      'button',
      j.analysisStatus === 'running'
        ? 'Анализ…'
        : j.analysis
          ? 'Повторить анализ'
          : 'BPM / Тональность',
    );
    b.disabled = j.analysisStatus === 'running';
    b.onclick = async () => {
      b.disabled = true;
      try {
        await api('/api/analyze/' + j.id, { method: 'POST' });
        await refresh();
      } catch (e) {
        $('#library-message').textContent = e.message;
        $('#message').textContent = e.message;
        b.disabled = false;
      }
    };
    actions.append(b);
  }
  if (j.url) {
    const b = el('button', 'Ссылка');
    b.onclick = async () => {
      try {
        await (window.desktop
          ? window.desktop.writeClipboard(j.url)
          : navigator.clipboard.writeText(j.url));
        b.textContent = 'Скопировано';
      } catch {
        page('download');
        source(j.service);
        $('#url').value = j.url;
      }
    };
    const retry = el('button', 'Загрузить ещё');
    retry.onclick = () => {
      page('download');
      source(j.service);
      $('#url').value = j.url;
    };
    actions.append(b, retry);
  }
  top.append(body, actions);
  node.append(top);
  if (j.analysis) {
    const a = j.analysis,
      area = el('div', undefined, 'analysis');
    area.append(
      metric(a.bpm, 'BPM · ' + (a.bpmConfidence >= 1.5 ? 'ритм выражен' : 'ритм неуверенный')),
      metric(
        a.key + ' ' + (a.scale === 'minor' ? 'minor' : 'major'),
        'Тональность · ' + (a.scale === 'minor' ? 'минор' : 'мажор'),
      ),
    );
    const ru = {
      C: 'До',
      'C#': 'До♯',
      Db: 'Ре♭',
      D: 'Ре',
      'D#': 'Ре♯',
      Eb: 'Ми♭',
      E: 'Ми',
      F: 'Фа',
      'F#': 'Фа♯',
      Gb: 'Соль♭',
      G: 'Соль',
      'G#': 'Соль♯',
      Ab: 'Ля♭',
      A: 'Ля',
      'A#': 'Ля♯',
      Bb: 'Си♭',
      B: 'Си',
    };
    area.append(
      el(
        'small',
        `${ru[a.key] || a.key} ${a.scale === 'minor' ? 'минор' : 'мажор'} · Уверенность: ${a.strength > 0.7 ? 'высокая' : a.strength > 0.45 ? 'средняя' : 'низкая'} (оценка алгоритма). Анализ ${a.seconds} с.`,
      ),
    );
    node.append(area);
  }
  if (j.analysisError) node.append(el('p', j.analysisError, 'error'));
  return node;
}
function render() {
  const query = $('#search').value.toLowerCase(),
    filter = $('#filter').value;
  const list = jobs
    .filter(
      (j) =>
        (!filter || j.service === filter) &&
        (!$('#favorites').checked || j.favorite) &&
        `${j.title} ${j.url || ''} ${(j.tags || []).join(' ')}`.toLowerCase().includes(query),
    )
    .sort((a, b) => b.created - a.created);
  $('#jobs').replaceChildren(
    ...(list.length
      ? list.map(row)
      : [el('div', 'Пока ничего нет. Добавьте файл или скачайте аудио.', 'empty')]),
  );
  const recent = [...jobs].sort((a, b) => b.created - a.created).slice(0, 3);
  $('#recent').replaceChildren(
    ...(recent.length ? recent.map(row) : [el('div', 'Здесь появятся ваши загрузки.', 'empty')]),
  );
  $('#count').textContent = jobs.length;
  renderQueue();
}
$('#search').oninput = render;
$('#filter').onchange = render;
$('#import').onchange = async () => {
  const f = $('#import').files[0];
  if (!f) return;
  $('#library-message').textContent = 'Импорт…';
  try {
    if (f.size > 200 * 1048576) throw new Error('Максимум 200 МБ.');
    await api('/api/import?name=' + encodeURIComponent(f.name), {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: f,
    });
    $('#library-message').textContent = '';
    await refresh();
  } catch (e) {
    $('#library-message').textContent = e.message;
  }
  $('#import').value = '';
};
let jobsTag = '',
  refreshSeq = 0,
  refreshTimer,
  scheduleRefresh,
  checkHealth;
async function refresh() {
  const seq = ++refreshSeq;
  let nextJobs;
  try {
    const res = await fetch('/api/jobs?compact=1', {
      headers: {
        'X-YouMP3-Mode': document.body.dataset.mode,
        ...(jobsTag ? { 'If-None-Match': jobsTag } : {}),
      },
    });
    if (seq !== refreshSeq) return;
    if (res.status === 304) {
      if ($('#message').textContent === 'Локальный сервер недоступен.')
        $('#message').textContent = '';
      if (!ready) checkHealth?.();
      return;
    }
    if (!res.ok) throw Error();
    const nextTag = res.headers.get('ETag') || '';
    nextJobs = await res.json();
    if (seq !== refreshSeq) return;
    jobsTag = nextTag;
  } catch {
    if (seq === refreshSeq) $('#message').textContent = 'Локальный сервер недоступен.';
    return;
  }
  if (!ready) checkHealth?.();
  if ($('#message').textContent === 'Локальный сервер недоступен.') $('#message').textContent = '';
  for (const j of nextJobs)
    if (j.status === 'done' && jobs.some((old) => old.id === j.id && old.status !== 'done'))
      window.dispatchEvent(new CustomEvent('yoump3-ready', { detail: j.title }));
  jobs = nextJobs;
  button();
  const next = JSON.stringify(jobs);
  if (next !== signature) {
    signature = next;
    render();
  }
  scheduleRefresh?.();
}

let playingId = null,
  trimId = null,
  editId = null,
  previewEnd = null;
const audio = $('#audio');
const savedVolume = Number(localStorage.getItem('volume') ?? 0.8);
audio.volume = Number.isFinite(savedVolume) ? Math.max(0, Math.min(1, savedVolume)) : 0.8;
$('#volume').value = audio.volume;
const terminal = (j) => ['done', 'error', 'canceled'].includes(j.status);
async function edit(id, data) {
  await api('/api/edit/' + id, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(data),
  });
  await refresh();
}
function playerInfo(j) {
  $('#player-title').textContent = j.title;
  $('#player-artist').textContent = j.artist || names[j.service] || '';
  $('#player-favorite').textContent = j.favorite ? '♥' : '♡';
  $('#player-art').replaceChildren();
  if (j.cover) {
    const image = el('img');
    image.src = '/api/cover/' + j.id;
    image.alt = 'Обложка';
    $('#player-art').append(image);
  } else $('#player-art').textContent = '♫';
}
async function playTrack(j) {
  if (j.status !== 'done') return;
  if (playingId !== j.id) {
    playingId = j.id;
    previewEnd = null;
    audio.src = '/api/stream/' + j.id;
    playerInfo(j);
  }
  $('#player').hidden = false;
  document.body.classList.add('has-player');
  $('#library-message').textContent = '';
  try {
    await audio.play();
  } catch (error) {
    if (error.name === 'AbortError' || playingId !== j.id) return;
    $('#library-message').textContent =
      'Не удалось воспроизвести этот формат. Сохраните файл и откройте во внешнем плеере.';
  }
}
function time(value) {
  value = Number.isFinite(value) ? Math.max(0, value) : 0;
  return Math.floor(value / 60) + ':' + String(Math.floor(value % 60)).padStart(2, '0');
}
audio.onloadedmetadata = () => {
  $('#duration').textContent = time(audio.duration);
  $('#seek').max = Number.isFinite(audio.duration) ? audio.duration : 100;
};
audio.ontimeupdate = () => {
  $('#elapsed').textContent = time(audio.currentTime);
  $('#seek').value = audio.currentTime;
  if (previewEnd !== null && audio.currentTime >= previewEnd) {
    audio.pause();
    previewEnd = null;
  }
};
audio.onplay = () => {
  $('#play-pause').textContent = 'Ⅱ';
  $('#play-pause').setAttribute('aria-label', 'Пауза');
};
audio.onpause = () => {
  $('#play-pause').textContent = '▶';
  $('#play-pause').setAttribute('aria-label', 'Воспроизвести');
};
audio.onerror = () => {
  if (!playingId || !audio.getAttribute('src')) return;
  $('#library-message').textContent = 'Файл не найден или не поддерживается плеером.';
};
$('#seek').oninput = () => {
  previewEnd = null;
  audio.currentTime = Number($('#seek').value);
};
$('#play-pause').onclick = () => (audio.paused ? audio.play().catch(() => {}) : audio.pause());
$('#back10').onclick = () => (audio.currentTime = Math.max(0, audio.currentTime - 10));
$('#forward10').onclick = () =>
  (audio.currentTime = Math.min(audio.duration || 0, audio.currentTime + 10));
$('#volume').oninput = () => {
  audio.volume = Number($('#volume').value);
  audio.muted = false;
  localStorage.setItem('volume', audio.volume);
  $('#mute').textContent = '♪';
};
$('#mute').onclick = () => {
  audio.muted = !audio.muted;
  $('#mute').textContent = audio.muted ? '×' : '♪';
};
function adjacent(direction) {
  const list = jobs.filter((j) => j.status === 'done').sort((a, b) => b.created - a.created),
    i = list.findIndex((j) => j.id === playingId),
    j = list[i + direction];
  if (j) playTrack(j);
}
$('#previous').onclick = () => adjacent(-1);
$('#next').onclick = () => adjacent(1);
audio.onended = () => adjacent(1);
$('#player-favorite').onclick = async () => {
  const j = jobs.find((item) => item.id === playingId);
  if (!j) return;
  try {
    await edit(j.id, { favorite: !j.favorite });
    const updated = jobs.find((item) => item.id === playingId);
    if (updated) playerInfo(updated);
  } catch (e) {
    report(e);
  }
};
$('#player-trim').onclick = () => {
  if ($('#player-trim').disabled) return;
  const j = jobs.find((item) => item.id === playingId);
  if (j) openTrim(j);
};
for (const edge of ['start', 'end'])
  $('#mark-' + edge).onclick = () => {
    if (trimId !== playingId) {
      $('#trim-message').textContent = 'Сначала включите этот трек в плеере.';
      return;
    }
    $('#trim-' + edge).value = audio.currentTime.toFixed(1);
  };
$('#preview-trim').onclick = async () => {
  const j = jobs.find((j) => j.id === trimId);
  if (!j) return;
  const start = Number($('#trim-start').value),
    end = Number($('#trim-end').value);
  if (end <= start) {
    $('#trim-message').textContent = 'Конец должен быть после начала.';
    return;
  }
  await playTrack(j);
  if (audio.readyState < 1)
    await new Promise((resolve) =>
      audio.addEventListener('loadedmetadata', resolve, { once: true }),
    );
  audio.currentTime = start;
  previewEnd = end;
};
$('#trim-form').onsubmit = async (event) => {
  event.preventDefault();
  const submitBtn = $('#trim-form button.primary');
  if (submitBtn) submitBtn.disabled = true;
  $('#trim-message').textContent = '';
  try {
    const start = Number($('#trim-start').value),
      end = Number($('#trim-end').value);
    if (!Number.isFinite(start) || !Number.isFinite(end) || end <= start)
      throw new Error('Укажите корректное начало и конец фрагмента.');
    await api('/api/trim/' + trimId, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        start,
        end,
        fadeIn: Number($('#trim-fade-in')?.value || 0),
        fadeOut: Number($('#trim-fade-out')?.value || 0),
      }),
    });
    $('#trim-dialog').close();
    await refresh();
  } catch (e) {
    $('#trim-message').textContent = e.message;
  } finally {
    if (submitBtn) submitBtn.disabled = false;
  }
};
for (const b of document.querySelectorAll('[data-close]'))
  b.onclick = () => {
    document.getElementById(b.dataset.close).close();
    previewEnd = null;
  };
$('#edit-form').onsubmit = async (event) => {
  event.preventDefault();
  const msg = $('#edit-message');
  if (msg) msg.textContent = '';
  try {
    await edit(editId, { tags: $('#tags-input').value.split(',') });
    $('#edit-dialog').close();
  } catch (e) {
    if (msg) msg.textContent = e.message;
    report(e);
  }
};
const baseRow = row;
row = function (j) {
  const node = baseRow(j),
    actions = node.querySelector('.job-actions');
  const favorite = el('button', j.favorite ? '♥' : '♡', 'favorite');
  favorite.setAttribute('aria-label', j.favorite ? 'Убрать из избранного' : 'В избранное');
  favorite.onclick = () =>
    edit(j.id, { favorite: !j.favorite }).catch(
      (e) => ($('#library-message').textContent = e.message),
    );
  actions.prepend(favorite);
  if (j.status === 'done') {
    const play = el('button', '▶ Слушать', 'listen');
    play.onclick = () => playTrack(j);
    actions.prepend(play);
    const trim = el('button', 'Обрезать');
    trim.onclick = () => openTrim(j);
    const tags = el('button', '# Теги');
    tags.onclick = () => {
      editId = j.id;
      $('#tags-input').value = (j.tags || []).join(', ');
      if ($('#edit-message')) $('#edit-message').textContent = '';
      $('#edit-dialog').showModal();
    };
    actions.append(trim, tags);
    if (j.cover) {
      const image = el('img', undefined, 'track-cover');
      image.src = '/api/cover/' + j.id;
      image.alt = '';
      node.querySelector('.job-top').prepend(image);
    }
  } else if (!terminal(j)) {
    const cancel = el('button', 'Отменить');
    cancel.onclick = async () => {
      await api('/api/cancel/' + j.id, { method: 'POST' });
      await refresh();
    };
    actions.append(cancel);
  }
  if (j.tags?.length) {
    const tags = el('div', undefined, 'tags');
    for (const tag of j.tags) {
      const b = el('button', '#' + tag);
      b.onclick = () => {
        page('library');
        $('#search').value = tag;
        render();
      };
      tags.append(b);
    }
    node.append(tags);
  }
  if (j.exported) node.append(el('p', 'Сохранено: ' + j.exported, 'exported'));
  if (j.exportError) node.append(el('p', j.exportError, 'error'));
  return node;
};
$('#favorites').onchange = render;
function renderQueue() {
  const pending = jobs.filter((j) => !terminal(j));
  $('#queue').replaceChildren();
  if (!pending.length) return;
  $('#queue').append(el('h2', 'В очереди: ' + pending.length));
  for (const j of pending) {
    const line = el('div', undefined, 'queue-item'),
      cancel = el('button', 'Отменить');
    cancel.onclick = async () => {
      await api('/api/cancel/' + j.id, { method: 'POST' });
      await refresh();
    };
    line.append(
      el(
        'span',
        (j.title || j.url) +
          ' · ' +
          statuses[j.status] +
          (j.progress ? ' ' + Math.round(j.progress) + '%' : ''),
      ),
      cancel,
    );
    $('#queue').append(line);
  }
}
async function loadSettings() {
  const s = await api('/api/settings');
  $('#metadata-setting').checked = s.metadata;
  $('#cover-setting').checked = s.cover;
  $('#folder-path').textContent = s.folder || 'Папка не выбрана — используйте «Сохранить» у трека.';
  $('#choose-folder').disabled = !window.desktop;
  if (!window.desktop) $('#choose-folder').textContent = 'Выбор папки доступен в EXE';
}
let saveFeedback;
let savesPending = 0;
for (const name of ['metadata', 'cover'])
  $('#' + name + '-setting').onchange = async () => {
    const status = $('#settings-message');
    clearTimeout(saveFeedback);
    savesPending++;
    status.textContent = 'Сохранение…';
    try {
      await api('/api/settings', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ [name]: $('#' + name + '-setting').checked }),
      });
      if (savesPending === 1 && status.textContent === 'Сохранение…') {
        status.textContent = '✓ Сохранено';
        saveFeedback = setTimeout(() => (status.textContent = ''), 1800);
      }
    } catch (e) {
      status.textContent = e.message;
      await loadSettings().catch(() => {});
    } finally {
      savesPending--;
    }
  };
$('#choose-folder').onclick = async () => {
  try {
    await window.desktop.chooseFolder();
    await loadSettings();
  } catch (e) {
    $('#settings-message').textContent = e.message;
  }
};
loadSettings().catch(() => {});

let discoverService =
    localStorage.getItem('discover-service') === '"soundcloud"' ? 'soundcloud' : 'youtube',
  searchId = null,
  searchGeneration = 0,
  searchPage = 1,
  searchQuery = '',
  searchItems = [],
  onlineItem = null,
  searchBusy = false;
for (const key of Object.keys(formats))
  $('#discover-format').append(new Option(key.toUpperCase(), key));
function discoverQuality() {
  const f = $('#discover-format').value;
  $('#discover-quality').replaceChildren(
    ...formats[f].map((q) => new Option(q + (['wav', 'flac'].includes(f) ? ' бит' : ' кбит/с'), q)),
  );
  $('#discover-quality').value = ['wav', 'flac'].includes(f) ? '16' : formats[f].at(-1);
}
$('#discover-format').onchange = discoverQuality;
discoverQuality();
async function cancelSearch() {
  searchGeneration++;
  if (searchId) {
    const id = searchId;
    searchId = null;
    await api('/api/search/' + id, { method: 'DELETE' }).catch(() => {});
  }
  searchBusy = false;
  searchControls();
}
function searchControls() {
  $('#discover-cancel').hidden = !searchBusy;
  $('#discover-submit').textContent = searchBusy ? 'Новый поиск →' : 'Найти →';
  $('#discover-more').hidden =
    searchBusy ||
    searchPage >= 3 ||
    searchItems.length < searchPage * (discoverService === 'soundcloud' ? 6 : 10);
}
function closeOnline() {
  const hadItem = !!onlineItem;
  $('#online-frame').replaceChildren();
  $('#online-player').hidden = true;
  onlineItem = null;
  if (hadItem) renderDiscover();
}
audio.addEventListener('play', () => {
  if (onlineItem) closeOnline();
});
function discoverSource(value) {
  cancelSearch();
  discoverService = value;
  localStorage.setItem('discover-service', JSON.stringify(value));
  document.body.dataset.service = value;
  for (const b of document.querySelectorAll('[data-discover]')) {
    b.classList.toggle('active', b.dataset.discover === value);
    b.setAttribute('aria-selected', String(b.dataset.discover === value));
  }
  searchPage = 1;
  searchItems = [];
  $('#discover-results').replaceChildren();
  $('#discover-message').textContent = '';
  $('#discover-more').hidden = true;
  closeOnline();
}
for (const b of document.querySelectorAll('[data-discover]')) {
  b.onclick = () => discoverSource(b.dataset.discover);
  b.onkeydown = (e) => {
    if (['ArrowLeft', 'ArrowRight'].includes(e.key)) {
      e.preventDefault();
      discoverSource(discoverService === 'youtube' ? 'soundcloud' : 'youtube');
      document.querySelector(`[data-discover="${discoverService}"]`).focus();
    }
  };
}
async function openOriginal(item) {
  if (window.desktop) await window.desktop.openSource(item.url);
  else window.open(item.url, '_blank', 'noopener');
}
function openOnline(item) {
  audio.pause();
  closeOnline();
  onlineItem = item;
  $('#online-title').textContent = item.title;
  const frame = el('iframe');
  frame.title = (item.service === 'youtube' ? 'YouTube' : 'SoundCloud') + ' — ' + item.title;
  frame.allow = 'autoplay; encrypted-media; fullscreen; picture-in-picture';
  frame.allowFullscreen = true;
  frame.referrerPolicy = 'strict-origin-when-cross-origin';
  frame.src =
    item.service === 'youtube'
      ? `https://www.youtube-nocookie.com/embed/${encodeURIComponent(item.id)}?autoplay=1&rel=0`
      : 'https://w.soundcloud.com/player/?url=' +
        encodeURIComponent(item.url) +
        '&auto_play=true&hide_related=true&show_comments=false&visual=true';
  $('#online-frame').append(frame);
  $('#online-player').hidden = false;
  renderDiscover();
  $('#workspace').scrollTo({ top: 0, behavior: 'smooth' });
}
$('#online-close').onclick = () => closeOnline();
$('#online-original').onclick = () => onlineItem && openOriginal(onlineItem);
$('#online-download').onclick = () => onlineItem && queueResult(onlineItem, $('#online-download'));
async function queueResult(item, button, force = false) {
  button.disabled = true;
  try {
    await api('/api/jobs', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        url: item.url,
        service: item.service,
        format: $('#discover-format').value,
        quality: $('#discover-quality').value,
        force,
      }),
    });
    button.textContent = 'В очереди ✓';
    $('#discover-message').textContent = 'Добавлено: ' + item.title;
    await refresh();
  } catch (e) {
    button.disabled = false;
    if (e.data?.duplicateId) {
      button.textContent = 'Уже есть · скачать ещё?';
      button.onclick = () => queueResult(item, button, true);
      $('#discover-message').textContent = 'Эта запись уже в библиотеке или очереди.';
    } else $('#discover-message').textContent = e.message;
  }
}
function renderDiscover() {
  const list = $('#discover-results');
  list.replaceChildren();
  for (const item of searchItems) {
    if (onlineItem?.url === item.url) continue;
    const card = el('article', undefined, 'search-card'),
      visual = el('button', undefined, 'result-visual');
    visual.type = 'button';
    visual.setAttribute('aria-label', 'Слушать: ' + item.title);
    if (item.thumbnail) {
      const img = el('img');
      img.src = item.thumbnail;
      img.alt = '';
      img.loading = 'lazy';
      img.referrerPolicy = 'no-referrer';
      img.onerror = () => img.remove();
      visual.append(img);
    }
    visual.append(el('span', '▶', 'result-play'));
    visual.onclick = () => openOnline(item);
    const body = el('div', undefined, 'result-body');
    body.append(
      el('h2', item.title),
      el('p', item.artist),
      el(
        'small',
        `${item.duration ? time(item.duration) : 'Длительность неизвестна'}${item.views !== null ? ' · ' + new Intl.NumberFormat('ru-RU', { notation: 'compact' }).format(item.views) + ' просм.' : ''}`,
      ),
    );
    const actions = el('div', undefined, 'result-actions'),
      play = el('button', item.service === 'youtube' ? 'Смотреть / слушать' : 'Слушать'),
      download = el('button', 'В очередь ↓', 'result-download'),
      external = el('button', 'Оригинал ↗');
    play.onclick = () => openOnline(item);
    download.onclick = () => queueResult(item, download);
    external.onclick = () => openOriginal(item);
    actions.append(play, download, external);
    card.append(visual, body, actions);
    list.append(card);
  }
  if (!searchItems.length)
    list.append(el('div', 'Ничего не найдено. Попробуйте другой запрос.', 'empty'));
}
async function searchOnline(more = false) {
  const query = $('#discover-query').value.trim();
  if (query.length < 2) return;
  await cancelSearch();
  const generation = ++searchGeneration;
  if (!more) {
    searchItems = [];
    searchPage = 1;
    searchQuery = query;
    $('#discover-results').replaceChildren();
    for (let n = 0; n < 4; n++)
      $('#discover-results').append(el('div', undefined, 'search-skeleton'));
  } else searchPage++;
  const currentService = discoverService,
    currentPage = searchPage;
  searchBusy = true;
  searchControls();
  $('#discover-message').textContent = 'Ищем в ' + names[currentService] + '…';
  try {
    const task = await api('/api/search', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ service: currentService, query: searchQuery, page: currentPage }),
    });
    if (generation !== searchGeneration) {
      await api('/api/search/' + task.id, { method: 'DELETE' }).catch(() => {});
      return;
    }
    searchId = task.id;
    for (let i = 0; i < 130; i++) {
      const result = await api('/api/search/' + task.id);
      if (generation !== searchGeneration) return;
      if (result.status === 'error') throw new Error(result.error);
      if (result.status === 'done') {
        searchItems = [
          ...new Map([...searchItems, ...result.items].map((x) => [x.url, x])).values(),
        ];
        renderDiscover();
        $('#discover-message').textContent = 'Найдено: ' + searchItems.length;
        return;
      }
      if (result.status === 'canceled') return;
      await new Promise((resolve) => setTimeout(resolve, 600));
    }
    throw new Error('Поиск не ответил. Попробуйте ещё раз.');
  } catch (e) {
    if (generation === searchGeneration) {
      $('#discover-message').textContent = e.message;
      if (more) searchPage--;
    }
  } finally {
    if (generation === searchGeneration) {
      searchBusy = false;
      searchId = null;
      searchControls();
    }
  }
}
$('#discover-form').onsubmit = (e) => {
  e.preventDefault();
  closeOnline();
  searchOnline();
};
$('#discover-more').onclick = () => searchOnline(true);
$('#discover-cancel').onclick = async () => {
  await cancelSearch();
  $('#discover-message').textContent = 'Поиск отменён.';
};

const trimAudio = $('#trim-audio');
let trimDuration = 0,
  trimPeaks = null,
  trimVersion = 0,
  rangePlayback = false;
const trimStart = () => Number($('#trim-start').value),
  trimEnd = () => Number($('#trim-end').value);
function preciseTime(n) {
  return time(n) + '.' + Math.floor((n % 1) * 10);
}
function drawTrim() {
  const track = $('#trim-track');
  if (!trimDuration) return;
  const start = (trimStart() / trimDuration) * 100,
    end = (trimEnd() / trimDuration) * 100;
  $('#trim-selection').style.left = start + '%';
  $('#trim-selection').style.width = end - start + '%';
  $('#trim-left').style.left = start + '%';
  $('#trim-right').style.left = end + '%';
  $('#trim-shade-left').style.width = start + '%';
  $('#trim-shade-right').style.left = end + '%';
  $('#trim-shade-right').style.width = 100 - end + '%';
  $('#trim-position').style.left = (trimAudio.currentTime / trimDuration) * 100 + '%';
  $('#trim-selection-length').textContent =
    'Выделено ' + (trimEnd() - trimStart()).toFixed(2) + ' с';
  $('#trim-time').textContent =
    preciseTime(trimAudio.currentTime) + ' / ' + preciseTime(trimDuration);
  for (const [id, val] of [
    ['trim-left', trimStart()],
    ['trim-right', trimEnd()],
  ]) {
    const h = $('#' + id);
    h.setAttribute('aria-valuenow', val.toFixed(2));
    h.setAttribute('aria-valuemin', '0');
    h.setAttribute('aria-valuemax', String(trimDuration));
    h.setAttribute('aria-valuetext', preciseTime(val));
  }
  const canvas = $('#trim-canvas'),
    rect = track.getBoundingClientRect(),
    dpr = devicePixelRatio || 1;
  canvas.width = Math.round(rect.width * dpr);
  canvas.height = 150 * dpr;
  const ctx = canvas.getContext('2d');
  ctx.scale(dpr, dpr);
  const w = rect.width;
  ctx.strokeStyle = '#2d2d2d';
  ctx.lineWidth = 1;
  for (let i = 0; i <= 10; i++) {
    const x = (w * i) / 10;
    ctx.beginPath();
    ctx.moveTo(x, 20);
    ctx.lineTo(x, 150);
    ctx.stroke();
    ctx.fillStyle = '#777777';
    ctx.font = '10px Arial';
    ctx.fillText(time((trimDuration * i) / 10), Math.max(2, Math.min(w - 35, x + 4)), 13);
  }
  if (trimPeaks) {
    const count = Math.min(trimPeaks.length, Math.floor(w / 3));
    for (let i = 0; i < count; i++) {
      const index = Math.floor((i / count) * trimPeaks.length),
        p = trimPeaks[index],
        t = (i / count) * trimDuration;
      ctx.fillStyle = t >= trimStart() && t <= trimEnd() ? '#dedede' : '#555555';
      const h = Math.max(2, p * 100);
      ctx.fillRect((i / count) * w, 85 - h / 2, Math.max(1, w / count - 1), h);
    }
  }
}
const roundTrim = (v) => Math.floor(Math.max(0, v) * 100) / 100;
function syncTrimBounds(duration) {
  if (Number.isFinite(duration) && duration > 0) {
    const maxAttr = String(Math.ceil(duration * 100) / 100);
    $('#trim-start').max = maxAttr;
    $('#trim-end').max = maxAttr;
  } else {
    $('#trim-start').removeAttribute('max');
    $('#trim-end').removeAttribute('max');
  }
}
async function openTrim(j) {
  trimVersion++;
  const version = trimVersion;
  trimAudio.pause();
  audio.pause();
  closeOnline();
  trimId = j.id;
  trimPeaks = null;
  trimDuration = j.duration || 0;
  trimAudio.volume = audio.volume;
  trimAudio.muted = audio.muted;
  $('#trim-title').textContent = j.title;
  $('#trim-message').textContent = '';
  $('#trim-wave-status').textContent = 'Подготавливаем звуковую волну…';
  $('#trim-zoom').value = '1';
  $('#trim-zoom').dispatchEvent(new Event('sync-select'));
  $('#trim-track').style.width = '100%';
  syncTrimBounds(trimDuration);
  $('#trim-start').value = '0';
  $('#trim-end').value = trimDuration ? roundTrim(trimDuration).toFixed(2) : '0';
  $('#trim-dialog').showModal();
  trimAudio.src = '/api/stream/' + j.id;
  trimAudio.load();
  try {
    for (let i = 0; i < 125; i++) {
      const w = await api('/api/wave/' + j.id);
      if (version !== trimVersion) return;
      if (w.status === 'error') throw new Error(w.error);
      if (w.status === 'done') {
        trimDuration = w.duration;
        trimPeaks = w.peaks;
        syncTrimBounds(w.duration);
        $('#trim-end').value = roundTrim(Math.min(trimEnd() || w.duration, w.duration)).toFixed(2);
        $('#trim-wave-status').textContent =
          'Тяните края выделения. Нажмите на волну, чтобы слушать с этой точки.';
        drawTrim();
        return;
      }
      await new Promise((r) => setTimeout(r, 500));
    }
    throw new Error(
      'Волна строится дольше обычного. Можно слушать трек и задавать границы на шкале.',
    );
  } catch (e) {
    if (version === trimVersion) $('#trim-wave-status').textContent = e.message;
  }
}
trimAudio.onloadedmetadata = () => {
  if (Number.isFinite(trimAudio.duration) && trimAudio.duration > 0) {
    trimDuration = trimAudio.duration;
    syncTrimBounds(trimDuration);
    if (!trimEnd() || trimEnd() > trimDuration)
      $('#trim-end').value = roundTrim(trimDuration).toFixed(2);
    drawTrim();
  }
};
trimAudio.ontimeupdate = () => {
  if (rangePlayback && trimAudio.currentTime >= trimEnd()) {
    if ($('#trim-loop').checked) trimAudio.currentTime = trimStart();
    else trimAudio.pause();
  }
  drawTrim();
};
trimAudio.onended = () => {
  if (rangePlayback && $('#trim-loop').checked) {
    trimAudio.currentTime = trimStart();
    trimAudio.play().catch(() => {});
  }
};
trimAudio.onplay = () => ($('#trim-play').textContent = 'Ⅱ Пауза');
trimAudio.onpause = () => ($('#trim-play').textContent = '▶ Слушать');
trimAudio.onerror = () =>
  ($('#trim-message').textContent = 'Не удалось открыть аудио для прослушивания.');
$('#trim-play').onclick = () => {
  if (trimAudio.paused) {
    rangePlayback = false;
    trimAudio.play().catch(() => {});
  } else trimAudio.pause();
};
$('#preview-trim').onclick = () => {
  rangePlayback = true;
  trimAudio.currentTime = trimStart();
  trimAudio
    .play()
    .catch(() => ($('#trim-message').textContent = 'Не удалось начать прослушивание.'));
};
for (const edge of ['start', 'end'])
  $('#mark-' + edge).onclick = () => {
    if (!trimDuration) return;
    const pos = trimAudio.currentTime;
    if (edge === 'start')
      $('#trim-start').value = roundTrim(Math.max(0, Math.min(pos, trimEnd() - 0.05))).toFixed(2);
    else
      $('#trim-end').value = roundTrim(
        Math.min(trimDuration, Math.max(pos, trimStart() + 0.05)),
      ).toFixed(2);
    drawTrim();
  };
function clampTrimInput(edge) {
  if (!trimDuration) return;
  const input = $('#trim-' + edge);
  let v = Number(input.value);
  if (!Number.isFinite(v)) v = edge === 'start' ? 0 : trimDuration;
  v = Math.max(0, Math.min(trimDuration, v));
  if (edge === 'start') v = Math.max(0, Math.min(v, Math.max(0, trimEnd() - 0.05)));
  else v = Math.min(trimDuration, Math.max(v, Math.min(trimDuration, trimStart() + 0.05)));
  input.value = roundTrim(v).toFixed(2);
  drawTrim();
}
for (const edge of ['start', 'end']) {
  const input = $('#trim-' + edge);
  input.oninput = () => {
    if (!trimDuration || input.value === '') return;
    const start = trimStart(),
      end = trimEnd();
    if (
      Number.isFinite(start) &&
      Number.isFinite(end) &&
      start >= 0 &&
      end <= trimDuration + 0.01 &&
      end - start >= 0.05
    )
      drawTrim();
  };
  input.onchange = () => clampTrimInput(edge);
  input.onblur = () => clampTrimInput(edge);
}
function pointerTime(event) {
  const r = $('#trim-track').getBoundingClientRect();
  return Math.max(0, Math.min(trimDuration, ((event.clientX - r.left) / r.width) * trimDuration));
}
for (const [id, edge] of [
  ['trim-left', 'start'],
  ['trim-right', 'end'],
]) {
  const h = $('#' + id);
  let dragging = false;
  function change(v) {
    if (!trimDuration) return;
    if (edge === 'start') v = Math.max(0, Math.min(v, Math.max(0, trimEnd() - 0.05)));
    else v = Math.min(trimDuration, Math.max(v, Math.min(trimDuration, trimStart() + 0.05)));
    $('#trim-' + edge).value = roundTrim(Math.max(0, Math.min(trimDuration, v))).toFixed(2);
    drawTrim();
  }
  h.onpointerdown = (e) => {
    e.preventDefault();
    e.stopPropagation();
    dragging = true;
    h.setPointerCapture(e.pointerId);
  };
  h.onpointermove = (e) => {
    if (dragging) change(pointerTime(e));
  };
  h.onpointerup = (e) => {
    e.stopPropagation();
    dragging = false;
    if (h.hasPointerCapture(e.pointerId)) h.releasePointerCapture(e.pointerId);
  };
  h.onpointercancel = (e) => {
    dragging = false;
    if (h.hasPointerCapture(e.pointerId)) h.releasePointerCapture(e.pointerId);
  };
  h.onkeydown = (e) => {
    if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
      e.preventDefault();
      change(
        e.key === 'Home'
          ? 0
          : e.key === 'End'
            ? trimDuration
            : (edge === 'start' ? trimStart() : trimEnd()) +
              (e.key === 'ArrowRight' ? 1 : -1) * (e.shiftKey ? 1 : 0.1),
      );
    }
  };
}
let trimScrubbing = false;
const track = $('#trim-track');
track.onpointerdown = (e) => {
  if (e.target.closest('.trim-handle') || !trimDuration) return;
  trimScrubbing = true;
  track.setPointerCapture(e.pointerId);
  rangePlayback = false;
  trimAudio.currentTime = pointerTime(e);
  trimAudio.play().catch(() => {});
  drawTrim();
};
track.onpointermove = (e) => {
  if (trimScrubbing) {
    trimAudio.currentTime = pointerTime(e);
    drawTrim();
  }
};
track.onpointerup = (e) => {
  if (!trimScrubbing) return;
  trimScrubbing = false;
  if (track.hasPointerCapture(e.pointerId)) track.releasePointerCapture(e.pointerId);
};
track.onpointercancel = (e) => {
  trimScrubbing = false;
  if (track.hasPointerCapture(e.pointerId)) track.releasePointerCapture(e.pointerId);
};
$('#trim-zoom').onchange = () => {
  $('#trim-track').style.width = Number($('#trim-zoom').value) * 100 + '%';
  drawTrim();
};
$('#trim-dialog').addEventListener('close', () => {
  trimVersion++;
  trimAudio.pause();
});
new ResizeObserver(() => {
  if ($('#trim-dialog').open) drawTrim();
}).observe($('#trim-viewport'));
function descriptionBlock(item) {
  const details = el('details', undefined, 'video-description'),
    summary = el('summary', 'Описание видео'),
    body = el('div', undefined, 'description-body');
  details.append(summary, body);
  let loaded = false;
  details.ontoggle = async () => {
    if (!details.open || loaded) return;
    loaded = true;
    body.textContent = item.description || 'Загружаем полное описание…';
    try {
      for (let i = 0; i < 125; i++) {
        if (!details.isConnected) return;
        const r = await api('/api/description/' + item.id);
        if (!details.isConnected) return;
        if (r.status === 'error') throw new Error(r.error);
        if (r.status === 'done') {
          body.textContent = r.description;
          return;
        }
        await new Promise((resolve) => setTimeout(resolve, 500));
      }
      throw new Error('Описание загружается дольше обычного.');
    } catch (e) {
      body.textContent = e.message;
      const retry = el('button', 'Повторить');
      retry.onclick = () => {
        loaded = false;
        details.open = false;
        details.open = true;
      };
      body.append(retry);
    }
  };
  return details;
}
const baseDiscover = renderDiscover;
renderDiscover = function () {
  baseDiscover();
  const cards = $('#discover-results').children;
  searchItems
    .filter((item) => item.url !== onlineItem?.url)
    .forEach((item, index) => {
      if (item.service === 'youtube') cards[index]?.append(descriptionBlock(item));
    });
};
const priorOnline = openOnline;
openOnline = function (item) {
  priorOnline(item);
  $('#online-description').replaceChildren();
  if (item.service === 'youtube') $('#online-description').append(descriptionBlock(item));
};

let metadataId, correctionId;
const priorEditRow = row;
row = (j) => {
  const n = priorEditRow(j);
  if (j.status !== 'done') return n;
  const actions = n.querySelector('.job-actions'),
    meta = el('button', 'Теги файла'),
    correct = el('button', 'Исправить BPM / ключ');
  meta.onclick = () => {
    metadataId = j.id;
    $('#meta-title').value = j.track || j.title;
    $('#meta-artist').value = j.artist || '';
    $('#meta-album').value = j.album || '';
    $('#meta-art').value = '';
    $('#meta-remove').checked = false;
    $('#meta-message').textContent = '';
    $('#metadata-dialog').showModal();
  };
  correct.onclick = () => {
    correctionId = j.id;
    const a = resolvedMusic(j);
    $('#correct-bpm').value = a.bpm || 120;
    $('#correct-key').value = a.key || 'C';
    $('#correct-scale').value = a.scale || 'minor';
    $('#correct-key').dispatchEvent(new Event('sync-select'));
    $('#correct-scale').dispatchEvent(new Event('sync-select'));
    $('#correct-message').textContent = '';
    $('#correction-dialog').showModal();
  };
  actions.append(meta, correct);
  const old = n.querySelector('.analysis');
  if (old) old.remove();
  const a = resolvedMusic(j),
    area = el('div', undefined, 'analysis');
  const labels = { manual: 'Вручную', description: 'Из описания', algorithm: 'Оценка алгоритма' };
  if (a.bpm) area.append(metric(a.bpm, 'BPM · ' + labels[a.bpmSource]));
  if (a.key)
    area.append(
      metric(
        a.key + (a.scale ? ' ' + a.scale : ''),
        'Тональность · ' + labels[a.keySource] + (!a.scale ? ' · лад не указан' : ''),
      ),
    );
  const d = j.descriptionAnalysis || {};
  if (d.bpm || d.key) {
    const evidence = el('small', [d.bpmEvidence, d.keyEvidence].filter(Boolean).join(' · '));
    evidence.title =
      'Явно указано в описании автором записи. Данные автора могут содержать ошибку.';
    area.append(evidence);
  }
  if (d.conflicts?.length)
    area.append(
      el(
        'small',
        'В описании несколько значений: ' +
          d.conflicts.map((x) => (x === 'bpm' ? 'BPM' : 'тональность')).join(', ') +
          '. Автоподстановка для них отключена.',
      ),
    );
  if (a.bpm || a.key || d.conflicts?.length) n.append(area);
  return n;
};
for (const key of ['C', 'C#', 'D', 'Eb', 'E', 'F', 'F#', 'G', 'Ab', 'A', 'Bb', 'B'])
  $('#correct-key').append(new Option(key, key));
$('#meta-close').onclick = () => $('#metadata-dialog').close();
$('#correct-close').onclick = () => $('#correction-dialog').close();
const scaleBpm = (factor) => {
  const v = Number($('#correct-bpm').value);
  if (!Number.isFinite(v) || v <= 0) return;
  const next = Math.max(20, Math.min(400, Math.round(v * factor * 100) / 100));
  $('#correct-bpm').value = String(next);
};
$('#bpm-half').onclick = () => scaleBpm(0.5);
$('#bpm-double').onclick = () => scaleBpm(2);
async function saveCorrection(data) {
  await api('/api/correct/' + correctionId, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(data),
  });
  $('#correction-dialog').close();
  await refresh();
}
$('#correction-form').onsubmit = async (e) => {
  e.preventDefault();
  try {
    await saveCorrection({
      bpm: $('#correct-bpm').value,
      key: $('#correct-key').value,
      scale: $('#correct-scale').value,
    });
  } catch (e) {
    $('#correct-message').textContent = e.message;
  }
};
$('#correct-reset').onclick = () =>
  saveCorrection({ reset: true }).catch((e) => ($('#correct-message').textContent = e.message));
$('#metadata-form').onsubmit = async (e) => {
  e.preventDefault();
  $('#meta-save').disabled = true;
  $('#meta-message').textContent = 'Записываем файл…';
  try {
    const image = $('#meta-art').files[0];
    const uploadedArt = Boolean(image && !$('#meta-remove').checked);
    if (uploadedArt) await api('/api/art/' + metadataId, { method: 'POST', body: image });
    await api('/api/metadata/' + metadataId, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        title: $('#meta-title').value,
        artist: $('#meta-artist').value,
        album: $('#meta-album').value,
        removeCover: $('#meta-remove').checked,
        usePendingCover: uploadedArt,
      }),
    });
    $('#metadata-dialog').close();
    await refresh();
  } catch (e) {
    $('#meta-message').textContent = e.message;
  } finally {
    $('#meta-save').disabled = false;
  }
};
let updateState = {};
async function showUpdates() {
  if (!window.desktop?.updateState) {
    $('#update-status').textContent = 'Обновления одной кнопкой доступны в EXE-версии.';
    $('#update-action').disabled = true;
    return;
  }
  updateState = await window.desktop.updateState();
  $('#update-status').textContent =
    'Версия ' +
    updateState.version +
    ' · ' +
    (updateState.message || updateState.status) +
    (updateState.percent ? ' ' + updateState.percent + '%' : '');
  $('#update-action').textContent =
    updateState.status === 'ready' ? 'Установить и перезапустить' : 'Проверить обновления';
  $('#update-action').disabled = ['development', 'checking', 'downloading'].includes(
    updateState.status,
  );
}
$('#update-action').onclick = async () => {
  const r =
    updateState.status === 'ready'
      ? await window.desktop.installUpdate()
      : await window.desktop.checkUpdate();
  if (r?.error) $('#update-status').textContent = r.error;
  else await showUpdates();
};
let updatesTimer;
function scheduleUpdatePoll() {
  clearTimeout(updatesTimer);
  const idle = ['development', 'up-to-date'].includes(updateState?.status);
  updatesTimer = setTimeout(
    async () => {
      if (!document.hidden) await showUpdates();
      scheduleUpdatePoll();
    },
    idle ? 60000 : 3000,
  );
}
scheduleUpdatePoll();

// Studio design: presentation remains separate from download/audio operations.
function studioIcon(name) {
  return createIcon(name);
}
function paintIcons(root = document) {
  for (const n of root.querySelectorAll('[data-icon]'))
    n.replaceChildren(studioIcon(n.dataset.icon));
}
function iconButton(name, label, fn) {
  const b = el('button', undefined, 'icon-button');
  b.type = 'button';
  b.setAttribute('aria-label', label);
  b.title = label;
  b.append(studioIcon(name));
  if (fn) b.onclick = fn;
  return b;
}
paintIcons();
let studioCardSignature = '';
let activePage = 'discover',
  inspectedId = null,
  inspectorSignature = '',
  miniGeneration = 0;
const miniRanges = new Map(),
  studioWaves = new Map();
function report(error) {
  toast(error.message || String(error));
}
const previousPage = page;
page = function (name) {
  activePage = name;
  const isListenerFav = name === 'favorites' && document.body.dataset.mode === 'listener';
  const target = isListenerFav ? 'favorites-listener' : name === 'favorites' ? 'library' : name;
  previousPage(target);
  document.body.dataset.page = name;
  document.body.classList.toggle('wide-workspace', name === 'settings');
  document.body.classList.remove('inspector-drawer');
  $('#favorites').checked = name === 'favorites';
  $('#library-title').textContent = name === 'favorites' ? 'Избранное' : 'Библиотека';
  for (const b of document.querySelectorAll('button[data-page]')) {
    const selected = b.dataset.page === name;
    b.classList.toggle('active', selected);
    if (selected) b.setAttribute('aria-current', 'page');
    else b.removeAttribute('aria-current');
  }
  $('#track-inspector').hidden = !['library', 'favorites'].includes(name);
  $('#queue-panel').hidden = ['library', 'favorites'].includes(name);
  if (['library', 'favorites'].includes(name) && !isListenerFav) render();
};
const fallbackCoverSvg = (() => {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 64 48');
  svg.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  p.setAttribute('d', 'M6 9C13 9 15 35 23 35S32 9 39 9s9 20 18 13M23 35l-5 10');
  p.setAttribute('fill', 'none');
  p.setAttribute('stroke', 'currentColor');
  p.setAttribute('stroke-width', '4');
  p.setAttribute('stroke-linecap', 'round');
  p.setAttribute('stroke-linejoin', 'round');
  svg.append(p);
  return svg;
})();
function coverArt(j) {
  const holder = el('div', undefined, 'cover-art');
  let hash = 0;
  for (const ch of String(j.sourceId || j.id || j.title)) hash = (hash + ch.charCodeAt(0)) % 6;
  holder.classList.add('fallback-' + hash);
  if (j.cover || j.thumbnail) {
    const image = el('img');
    image.src = j.thumbnail || '/api/cover/' + j.id + (j.modified ? '?v=' + j.modified : '');
    image.alt = '';
    image.loading = 'lazy';
    image.decoding = 'async';
    image.referrerPolicy = 'no-referrer';
    image.onerror = () => {
      image.remove();
      holder.append(fallbackCoverSvg.cloneNode(true));
    };
    holder.append(image);
  } else {
    holder.append(fallbackCoverSvg.cloneNode(true));
  }
  return holder;
}
function selectTrack(j, drawer = true) {
  inspectedId = j.id;
  inspectorSignature = '';
  if (drawer) document.body.classList.add('inspector-drawer');
  render();
}
function favoriteButton(j) {
  const b = iconButton('heart', j.favorite ? 'Убрать из избранного' : 'В избранное', () =>
    edit(j.id, { favorite: !j.favorite }).catch(report),
  );
  b.classList.toggle('is-favorite', !!j.favorite);
  b.setAttribute('aria-pressed', String(!!j.favorite));
  return b;
}
function tile(j, index) {
  const card = el('article', undefined, 'track-tile');
  card.dataset.id = j.id;
  card.classList.toggle('selected', j.id === inspectedId);
  card.classList.toggle('is-playing', j.id === playingId && !audio.paused);
  card.style.animationDelay = Math.min(index * 16, 120) + 'ms';
  const art = el('button', undefined, 'tile-cover');
  art.type = 'button';
  art.setAttribute('aria-label', (j.status === 'done' ? 'Слушать: ' : 'Открыть: ') + j.title);
  art.append(coverArt(j));
  const overlay = el('span', undefined, 'tile-play-overlay');
  overlay.append(studioIcon(j.id === playingId && !audio.paused ? 'pause' : 'play'));
  art.append(overlay);
  art.onclick = () => {
    selectTrack(j);
    if (j.status === 'done') {
      if (playingId === j.id && !audio.paused) audio.pause();
      else playTrack(j);
    }
  };
  const info = el('div', undefined, 'tile-info'),
    title = el('button', j.title, 'tile-title');
  title.type = 'button';
  title.title = j.title;
  title.onclick = () => selectTrack(j);
  info.append(title, el('small', j.duration ? time(j.duration) : j.format.toUpperCase()));
  card.append(art, info, el('span', j.artist || names[j.service] || 'Аудиофайл', 'tile-artist'));
  const fav = favoriteButton(j);
  fav.classList.add('tile-favorite');
  card.append(fav);
  if (j.status !== 'done') card.append(el('span', statuses[j.status], 'tile-status'));
  return card;
}
function compactJob(j) {
  const line = el('article', undefined, 'compact-job'),
    art = el('div', undefined, 'compact-art'),
    copy = el('div', undefined, 'compact-copy');
  art.append(coverArt(j));
  copy.append(el('strong', j.title), el('small', j.artist || statuses[j.status]));
  const open = iconButton(
    j.status === 'done' ? 'play' : 'more',
    j.status === 'done' ? 'Слушать' : 'Подробнее',
    () => {
      if (j.status === 'done') {
        selectTrack(j, false);
        playTrack(j);
      } else {
        page('library');
        selectTrack(j);
      }
    },
  );
  line.append(art, copy, el('small', j.duration ? time(j.duration) : statuses[j.status]), open);
  return line;
}
function emptyLibrary(favorites = false) {
  const box = el('div', undefined, 'empty');
  box.append(
    studioIcon(favorites ? 'heart' : 'library'),
    el('h2', favorites ? 'Любимые треки будут здесь' : 'Ваша коллекция начинается здесь'),
    el(
      'p',
      favorites
        ? 'Нажмите на сердечко у трека, чтобы сохранить его в избранное.'
        : 'Найдите музыку или добавьте аудиофайл с компьютера.',
    ),
  );
  if (!favorites) {
    const b = el('button', 'Найти музыку', 'primary');
    b.onclick = () => page('discover');
    box.append(b);
  }
  return box;
}
render = function () {
  const q = $('#search').value.toLocaleLowerCase(),
    filter = $('#filter').value;
  let list = jobs.filter(
    (j) =>
      (!filter || j.service === filter) &&
      (!$('#favorites').checked || j.favorite) &&
      [j.title, j.artist, j.url, ...(j.tags || [])]
        .filter(Boolean)
        .join(' ')
        .toLocaleLowerCase()
        .includes(q),
  );
  list.sort(
    $('#sort').value === 'title'
      ? (a, b) => a.title.localeCompare(b.title, 'ru')
      : $('#sort').value === 'old'
        ? (a, b) => a.created - b.created
        : (a, b) => b.created - a.created,
  );
  const cardSignature = JSON.stringify([
    q,
    filter,
    $('#favorites').checked,
    list.map((j) => [
      j.id,
      j.title,
      j.artist,
      j.format,
      j.duration,
      j.cover,
      j.modified,
      j.favorite,
      j.status,
    ]),
  ]);
  if (cardSignature !== studioCardSignature) {
    $('#jobs').replaceChildren(
      ...(list.length
        ? list.map(tile)
        : [
            q || filter
              ? el('div', 'Ничего не найдено. Попробуйте другой запрос или источник.', 'empty')
              : emptyLibrary($('#favorites').checked),
          ]),
    );
    studioCardSignature = cardSignature;
  }
  for (const card of document.querySelectorAll('.track-tile'))
    card.classList.toggle('selected', card.dataset.id === inspectedId);
  $('#library-total').textContent =
    String(list.length) +
    ' ' +
    (list.length % 10 === 1 && list.length % 100 !== 11
      ? 'трек'
      : list.length % 10 >= 2 &&
          list.length % 10 <= 4 &&
          (list.length % 100 < 12 || list.length % 100 > 14)
        ? 'трека'
        : 'треков');
  $('#count').textContent = jobs.filter((j) => j.status === 'done').length;
  const recent = [...jobs].sort((a, b) => b.created - a.created).slice(0, 4);
  $('#recent').replaceChildren(
    ...(recent.length
      ? recent.map(compactJob)
      : [el('div', 'Скачанные треки появятся здесь.', 'empty')]),
  );
  renderQueue();
  if (!inspectedId || !jobs.some((j) => j.id === inspectedId))
    inspectedId = jobs.find((j) => j.status === 'done')?.id;
  renderInspector();
  const playing = jobs.find((j) => j.id === playingId);
  if (playing) playerInfo(playing);
  syncPlayback();
};
$('#search').oninput = () => render();
$('#filter').onchange = () => render();
$('#favorites').onchange = () => render();
$('#sort').onchange = () => render();
for (const b of document.querySelectorAll('[data-filter]'))
  b.onclick = () => {
    $('#filter').value = b.dataset.filter;
    for (const chip of document.querySelectorAll('[data-filter]'))
      chip.classList.toggle('active', chip === b);
    const menu = b.closest('details.track-menu');
    if (menu) menu.open = false;
    render();
  };
renderQueue = function () {
  const pending = jobs.filter((j) => !terminal(j));
  $('#queue-count').textContent = pending.length;
  $('#queue').replaceChildren();
  if (!pending.length) {
    const empty = el('div', undefined, 'queue-empty');
    empty.append(
      studioIcon('download'),
      el('p', 'Очередь свободна. Найдите трек или добавьте ссылку.'),
    );
    $('#queue').append(empty);
    const done = jobs.filter((j) => j.status === 'done');
    if (done.length) $('#queue').append(el('p', 'В библиотеке: ' + done.length, 'queue-finished'));
    return;
  }
  for (const j of pending) {
    const line = el('div', undefined, 'queue-item'),
      art = el('div', undefined, 'queue-art'),
      copy = el('div', undefined, 'queue-copy');
    art.append(coverArt(j));
    copy.append(
      el('strong', j.title || j.url),
      el('small', statuses[j.status] + (j.progress ? ' · ' + Math.round(j.progress) + '%' : '')),
    );
    if (j.progress) {
      const p = el('progress');
      p.value = j.progress;
      p.max = 100;
      copy.append(p);
    }
    const cancel = iconButton('close', 'Отменить загрузку', async () => {
      try {
        await api('/api/cancel/' + j.id, { method: 'POST' });
        await refresh();
      } catch (e) {
        report(e);
      }
    });
    line.append(art, copy, cancel);
    $('#queue').append(line);
  }
};
function rowAction(j, label) {
  const old = row(j);
  return [...old.querySelectorAll('.job-actions button')].find((b) => b.textContent === label);
}
function inspectorAction(j, label) {
  return () => rowAction(j, label)?.click();
}
function renderInspector() {
  const j = jobs.find((j) => j.id === inspectedId),
    panel = $('#track-inspector');
  const sig = JSON.stringify(j);
  if (sig === inspectorSignature) return;
  inspectorSignature = sig;
  miniGeneration++;
  const generation = miniGeneration;
  panel.replaceChildren();
  if (!j) {
    const empty = el('div', undefined, 'queue-empty');
    empty.append(
      studioIcon('library'),
      el('p', 'Выберите трек, чтобы посмотреть детали и обрезать фрагмент.'),
    );
    panel.append(empty);
    return;
  }
  const heading = el('div', undefined, 'panel-heading');
  heading.append(el('h2', 'Трек'), el('span', undefined, 'panel-spacer'), favoriteButton(j));
  const menu = el('details', undefined, 'track-menu'),
    summary = el('summary', undefined, 'icon-button');
  summary.setAttribute('aria-label', 'Действия с треком');
  summary.title = 'Действия с треком';
  summary.append(studioIcon('more'));
  const content = el('div', undefined, 'track-menu-content');
  const old = row(j);
  for (const action of [...old.querySelector('.job-actions').children]) {
    if (
      action.classList.contains('favorite') ||
      action.classList.contains('listen') ||
      action.textContent === 'Обрезать' ||
      action.textContent === 'Исправить BPM / ключ'
    )
      continue;
    action.addEventListener('click', () => (menu.open = false));
    content.append(action);
  }
  menu.append(summary, content);
  heading.append(
    menu,
    iconButton('close', 'Закрыть панель', () => document.body.classList.remove('inspector-drawer')),
  );
  heading.lastChild.classList.add('context-close');
  const art = el('div', undefined, 'inspector-art');
  art.append(coverArt(j));
  panel.append(
    heading,
    art,
    el('h2', j.title, 'inspector-title'),
    el('p', j.artist || names[j.service] || '', 'inspector-artist'),
  );
  const meta = el('div', undefined, 'inspector-meta');
  const badge = el('span', names[j.service] || 'Мой файл', 'source-badge');
  meta.append(
    badge,
    el(
      'span',
      j.format.toUpperCase() +
        (j.quality
          ? ' · ' + j.quality + (['wav', 'flac'].includes(j.format) ? ' бит' : ' кбит/с')
          : ''),
    ),
  );
  panel.append(meta);
  if (j.status !== 'done') {
    panel.append(el('p', j.error || statuses[j.status], 'inspector-warning'));
    return;
  }
  const a = resolvedMusic(j),
    metrics = el('div', undefined, 'inspector-metrics');
  metrics.append(
    metric(a.bpm || '—', 'BPM'),
    metric(a.key ? a.key + (a.scale ? ' ' + a.scale : '') : '—', 'Тональность'),
  );
  panel.append(metrics);
  const source = el('div', undefined, 'metric-source'),
    labels = { manual: 'Вручную', description: 'Из описания', algorithm: 'Оценка алгоритма' };
  const descriptions = [
    a.bpm ? labels[a.bpmSource] : null,
    a.key ? labels[a.keySource] : null,
  ].filter(Boolean);
  source.append(
    el(
      'span',
      (a.bpmSource && a.keySource && a.bpmSource !== a.keySource
        ? 'BPM — ' + labels[a.bpmSource] + '; ключ — ' + labels[a.keySource]
        : [...new Set(descriptions)].join(' · ')) || 'Ещё не определено',
    ),
    iconButton('edit', 'Исправить BPM / ключ', inspectorAction(j, 'Исправить BPM / ключ')),
  );
  source.title = 'Данные автора и оценка алгоритма могут содержать ошибки.';
  panel.append(source);
  if (j.descriptionAnalysis?.conflicts?.length)
    panel.append(
      el(
        'p',
        'В описании несколько значений. Проверьте BPM и тональность вручную.',
        'inspector-warning',
      ),
    );
  const actions = el('div', undefined, 'inspector-actions'),
    listen = el('button', 'Слушать', 'primary');
  listen.prepend(studioIcon('play'));
  listen.onclick = () => playTrack(j);
  const download = el('a', 'Сохранить', 'download-link');
  download.prepend(studioIcon('download'));
  download.href = '/api/files/' + j.id;
  download.download = '';
  actions.append(listen, download);
  panel.append(actions);
  const section = el('section', undefined, 'inspector-section');
  section.append(el('h3', 'Фрагмент'));
  const wave = el('div', 'Подготавливаем волну…', 'wave-pending');
  section.append(wave);
  panel.append(section);
  loadMiniWave(j, wave, generation).catch((e) => {
    if (generation === miniGeneration) wave.textContent = e.message;
  });
  if (j.tags?.length) {
    const tags = el('div', undefined, 'inspector-tags');
    for (const t of j.tags) {
      const b = el('button', '#' + t);
      b.onclick = () => {
        $('#search').value = t;
        render();
      };
      tags.append(b);
    }
    panel.append(tags);
  }
  if (j.analysisError) panel.append(el('p', j.analysisError, 'inspector-warning'));
  if (j.exportError) panel.append(el('p', j.exportError, 'inspector-warning'));
  if (j.coverWarning) panel.append(el('p', j.coverWarning, 'inspector-warning'));
}

async function loadMiniWave(j, target, generation) {
  let data = studioWaves.get(j.id);
  if (!data) {
    for (let n = 0; n < 125; n++) {
      data = await api('/api/wave/' + j.id);
      if (generation !== miniGeneration) return;
      if (data.status === 'done') {
        studioWaves.set(j.id, data);
        break;
      }
      if (data.status === 'error') throw Error(data.error);
      await new Promise((r) => setTimeout(r, 500));
    }
  }
  if (generation !== miniGeneration) return;
  if (data.status !== 'done') throw Error('Волна ещё строится. Откройте редактор фрагмента.');
  const length = data.duration;
  let range = miniRanges.get(j.id) || { start: 0, end: length };
  miniRanges.set(j.id, range);
  target.textContent = '';
  target.className = '';
  const wave = el('div', undefined, 'mini-wave'),
    svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 240 65');
  svg.setAttribute('preserveAspectRatio', 'none');
  svg.setAttribute('aria-hidden', 'true');
  for (let i = 0; i < 100; i++) {
    const p = data.peaks[Math.floor((i / 100) * data.peaks.length)] || 0,
      h = Math.max(2, p * 54),
      line = document.createElementNS('http://www.w3.org/2000/svg', 'line');
    line.setAttribute('x1', String(i * 2.4));
    line.setAttribute('x2', String(i * 2.4));
    line.setAttribute('y1', String(32.5 - h / 2));
    line.setAttribute('y2', String(32.5 + h / 2));
    svg.append(line);
  }
  wave.append(svg);
  const selection = el('div', undefined, 'mini-selection'),
    left = el('button', undefined, 'mini-handle'),
    right = el('button', undefined, 'mini-handle');
  for (const [h, label] of [
    [left, 'Начало фрагмента'],
    [right, 'Конец фрагмента'],
  ]) {
    h.type = 'button';
    h.setAttribute('role', 'slider');
    h.setAttribute('aria-label', label);
    h.setAttribute('aria-valuemin', '0');
    h.setAttribute('aria-valuemax', String(length));
  }
  wave.append(selection, left, right);
  const times = el('div', undefined, 'mini-times'),
    start = el('span'),
    end = el('span');
  times.append(start, end);
  function update() {
    selection.style.left = (range.start / length) * 100 + '%';
    selection.style.width = ((range.end - range.start) / length) * 100 + '%';
    left.style.left = (range.start / length) * 100 + '%';
    right.style.left = (range.end / length) * 100 + '%';
    start.textContent = time(range.start);
    end.textContent = time(range.end);
    left.setAttribute('aria-valuenow', range.start.toFixed(2));
    right.setAttribute('aria-valuenow', range.end.toFixed(2));
    left.setAttribute('aria-valuetext', time(range.start));
    right.setAttribute('aria-valuetext', time(range.end));
  }
  for (const [handle, edge] of [
    [left, 'start'],
    [right, 'end'],
  ]) {
    let drag = false;
    function set(v) {
      range[edge] = Math.max(
        edge === 'end' ? range.start + 0.05 : 0,
        Math.min(edge === 'start' ? range.end - 0.05 : length, v),
      );
      update();
    }
    handle.onpointerdown = (e) => {
      e.stopPropagation();
      e.preventDefault();
      drag = true;
      handle.setPointerCapture(e.pointerId);
    };
    handle.onpointermove = (e) => {
      if (drag) {
        const r = wave.getBoundingClientRect();
        set(((e.clientX - r.left) / r.width) * length);
      }
    };
    handle.onpointerup = (e) => {
      drag = false;
      handle.releasePointerCapture(e.pointerId);
    };
    handle.onpointercancel = () => (drag = false);
    handle.onkeydown = (e) => {
      if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
        e.preventDefault();
        set(
          e.key === 'Home'
            ? 0
            : e.key === 'End'
              ? length
              : range[edge] + (e.key === 'ArrowRight' ? 1 : -1) * (e.shiftKey ? 5 : 0.1),
        );
      }
    };
  }
  wave.onpointerdown = async (e) => {
    if (e.target.closest('.mini-handle')) return;
    const r = wave.getBoundingClientRect(),
      position = Math.max(0, Math.min(length, ((e.clientX - r.left) / r.width) * length));
    await playTrack(j);
    if (audio.readyState < 1)
      await new Promise((resolve) =>
        audio.addEventListener('loadedmetadata', resolve, { once: true }),
      );
    audio.currentTime = position;
  };
  const trim = el('button', 'Обрезать', 'primary mini-trim');
  trim.prepend(studioIcon('scissors'));
  trim.onclick = async () => {
    await openTrim(j);
    $('#trim-start').value = range.start.toFixed(2);
    $('#trim-end').value = range.end.toFixed(2);
    drawTrim();
  };
  target.append(wave, times, trim);
  update();
}
playerInfo = function (j) {
  if (!j) return;
  $('#player-title').textContent = j.title;
  $('#player-artist').textContent = j.artist || names[j.service] || '';
  $('#player-art').replaceChildren(coverArt(j));
  const favBtn = $('#player-favorite');
  favBtn.replaceChildren(studioIcon('heart'));
  favBtn.classList.toggle('is-favorite', !!j.favorite);
  favBtn.setAttribute('aria-pressed', String(!!j.favorite));
  favBtn.setAttribute('aria-label', j.favorite ? 'Убрать из избранного' : 'В избранное');
  favBtn.disabled = false;
  $('#player-trim').disabled = false;
  $('#player').classList.remove('is-empty');
  for (const c of document.querySelectorAll('#player .player-center button,#player #seek'))
    c.disabled = false;
};
function syncPlayback() {
  const empty = !playingId;
  $('#player').classList.toggle('is-empty', empty);
  const playBtn = $('#play-pause'),
    playIcon = audio.paused ? 'play' : 'pause';
  if (playBtn.dataset.iconState !== playIcon) {
    playBtn.dataset.iconState = playIcon;
    playBtn.replaceChildren(studioIcon(playIcon));
    playBtn.setAttribute('aria-label', audio.paused ? 'Воспроизвести' : 'Пауза');
  }
  for (const tile of document.querySelectorAll('.track-tile')) {
    const playing = tile.dataset.id === playingId && !audio.paused;
    if (tile.classList.contains('is-playing') !== playing) {
      tile.classList.toggle('is-playing', playing);
      const overlay = tile.querySelector('.tile-play-overlay');
      if (overlay) overlay.replaceChildren(studioIcon(playing ? 'pause' : 'play'));
    }
  }
  const muteBtn = $('#mute'),
    muted = audio.muted || audio.volume === 0,
    muteIcon = muted ? 'muted' : 'volume';
  if (muteBtn.dataset.iconState !== muteIcon) {
    muteBtn.dataset.iconState = muteIcon;
    muteBtn.replaceChildren(studioIcon(muteIcon));
    muteBtn.setAttribute('aria-label', muted ? 'Включить звук' : 'Выключить звук');
  }
}
audio.onplay = syncPlayback;
audio.onpause = syncPlayback;
audio.addEventListener('timeupdate', () => {
  $('#seek').style.setProperty(
    '--range-fill',
    (audio.duration ? (audio.currentTime / audio.duration) * 100 : 0) + '%',
  );
});
audio.addEventListener('loadedmetadata', () => syncPlayback());
$('#previous').replaceChildren(studioIcon('previous'));
$('#next').replaceChildren(studioIcon('next'));
$('#player-trim').replaceChildren(studioIcon('scissors'));
$('#player-trim').title = 'Обрезать трек';
$('#player-trim').setAttribute('aria-label', 'Обрезать трек');
$('#player-art').replaceChildren(coverArt({ id: 'idle' }));
$('#player-favorite').replaceChildren(studioIcon('heart'));
for (const c of document.querySelectorAll(
  '#player .player-center button,#player #seek,#player-favorite,#player-trim',
))
  c.disabled = true;
const studioMute = $('#mute').onclick;
$('#mute').onclick = () => {
  studioMute();
  syncPlayback();
};
$('#volume').oninput = () => {
  audio.volume = Number($('#volume').value);
  audio.muted = false;
  localStorage.setItem('volume', audio.volume);
  $('#volume').style.setProperty('--range-fill', audio.volume * 100 + '%');
  syncPlayback();
};
$('#volume').style.setProperty('--range-fill', audio.volume * 100 + '%');
syncPlayback();
const compactNumber = new Intl.NumberFormat('ru-RU', { notation: 'compact' });
renderDiscover = function () {
  const list = $('#discover-results');
  const fragment = document.createDocumentFragment();
  const visible = searchItems.filter((item) => item.url !== onlineItem?.url);
  for (const item of visible) {
    const card = el('article', undefined, 'search-card'),
      visual = el('button', undefined, 'result-visual');
    visual.type = 'button';
    visual.setAttribute('aria-label', 'Слушать: ' + item.title);
    visual.append(coverArt(item));
    const overlay = el('span', undefined, 'result-play');
    overlay.append(studioIcon('play'));
    visual.append(overlay);
    visual.onclick = () => openOnline(item);
    const body = el('div', undefined, 'result-body');
    body.append(
      el('h2', item.title),
      el('p', item.artist),
      el(
        'small',
        (item.duration ? time(item.duration) : '') +
          (item.views !== null ? ' · ' + compactNumber.format(item.views) + ' просм.' : ''),
      ),
    );
    const actions = el('div', undefined, 'result-actions'),
      download = iconButton('plus', 'Добавить в очередь', null),
      external = iconButton('external', 'Открыть оригинал', () => openOriginal(item));
    download.classList.add('result-download');
    external.classList.add('external-result');
    download.onclick = () => queueResult(item, download);
    actions.append(download, external);
    card.append(visual, body, actions);
    body.ondblclick = () => openOnline(item);
    fragment.append(card);
  }
  if (!visible.length && !onlineItem)
    fragment.append(el('div', 'Ничего не найдено. Попробуйте другой запрос.', 'empty'));
  list.replaceChildren(fragment);
};
queueResult = async function (item, button, force = false) {
  button.disabled = true;
  try {
    await api('/api/jobs', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        url: item.url,
        service: item.service,
        format: $('#discover-format').value,
        quality: $('#discover-quality').value,
        force,
      }),
    });
    if (button.id === 'online-download') button.textContent = 'В очереди';
    else {
      button.replaceChildren(studioIcon('check'));
      button.classList.add('queued');
      button.title = 'Добавлено в очередь';
      button.setAttribute('aria-label', 'Добавлено в очередь');
    }
    $('#discover-message').textContent = 'Добавлено: ' + item.title;
    toast('Трек добавлен в очередь');
    await refresh();
  } catch (e) {
    button.disabled = false;
    if (e.data?.duplicateId) {
      button.replaceChildren(studioIcon('refresh'));
      button.title = 'Уже есть · скачать ещё раз';
      button.setAttribute('aria-label', 'Уже есть · скачать ещё раз');
      button.onclick = () => queueResult(item, button, true);
      toast('Этот трек уже есть. Нажмите ещё раз, чтобы скачать повторно.');
    } else report(e);
  }
};
function welcomeSearchBlock() {
  const box = el('div', undefined, 'search-welcome'),
    mark = el('span', undefined, 'welcome-mark'),
    img = el('img');
  img.src = '/logo.svg';
  img.alt = '';
  mark.append(img);
  box.append(
    mark,
    el('h2', 'С чего начнём?'),
    el('p', 'Название трека, любимый артист или просто «type beat».'),
  );
  return box;
}
const studioOpenOnline = openOnline;
openOnline = function (item) {
  studioOpenOnline(item);
  const dlBtn = $('#online-download');
  dlBtn.disabled = false;
  dlBtn.classList.remove('queued');
  dlBtn.textContent = 'В очередь';
  dlBtn.title = '';
  dlBtn.removeAttribute('aria-label');
  dlBtn.onclick = () => onlineItem && queueResult(onlineItem, dlBtn);
  $('#online-original').replaceChildren(studioIcon('external'));
  if (item.service === 'soundcloud' && item.description) {
    const details = el('details', undefined, 'video-description');
    details.append(
      el('summary', 'Описание трека'),
      el('div', item.description, 'description-body'),
    );
    $('#online-description').replaceChildren(details);
  }
  $('#workspace').scrollTo({ top: 0, behavior: 'smooth' });
};
const studioSearch = searchOnline;
searchOnline = async function (more = false) {
  if ($('#discover-query').value.trim().length < 2) return;
  if (!more) {
    const list = $('#discover-results');
    list.replaceChildren();
    for (let n = 0; n < 4; n++) list.append(el('div', undefined, 'search-skeleton'));
  }
  const result = await studioSearch(more);
  if (
    !searchBusy &&
    searchItems.length === 0 &&
    $('#discover-results').querySelector('.search-skeleton')
  )
    $('#discover-results').replaceChildren();
  return result;
};
const studioButton = button;
button = function () {
  studioButton();
  $('#submit').textContent = 'В очередь';
};
const sourceDrafts = { youtube: '', soundcloud: '' };
const studioSource = source;
let syncingUrlDraft = false;
source = function (value, { auto = false } = {}) {
  if (!auto) sourceDrafts[service] = $('#url').value;
  studioSource(value);
  syncingUrlDraft = true;
  $('#url').value = sourceDrafts[value] || '';
  $('#url').dispatchEvent(new Event('input'));
  syncingUrlDraft = false;
  $('#tagline').textContent = 'YouTube и SoundCloud — ссылки определяются автоматически.';
};
function inferService(url) {
  try {
    return new URL(url).hostname.endsWith('soundcloud.com') ? 'soundcloud' : 'youtube';
  } catch {
    return service;
  }
}

const studioUpdates = showUpdates;
showUpdates = async function () {
  await studioUpdates();
  $('#update-dot').hidden = updateState.status !== 'ready';
};

document.addEventListener('click', (e) => {
  for (const menu of document.querySelectorAll('.track-menu[open]'))
    if (!menu.contains(e.target)) menu.open = false;
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') document.body.classList.remove('inspector-drawer');
});
window.addEventListener('yoump3-ready', (e) => toast('Готово: ' + e.detail));

for (const b of document.querySelectorAll('button[data-page]')) {
  const label = b.querySelector('span:not([data-icon])')?.textContent;
  if (label) {
    b.title = label;
    b.setAttribute('aria-label', label);
  }
}
document.querySelector('.brand').onclick = (e) => {
  e.preventDefault();
  page(document.body.dataset.mode === 'listener' ? 'home' : 'discover');
};

const musicOnline = openOnline;
let onlineMusicVersion = 0;
openOnline = function (item) {
  musicOnline(item);
  const version = ++onlineMusicVersion;
  $('#online-music')?.remove();
  const info = el('div', undefined, 'online-music');
  info.id = 'online-music';
  info.setAttribute('aria-live', 'polite');
  $('#online-frame').after(info);
  const show = (description) => {
    if (onlineItem?.url !== item.url || version !== onlineMusicVersion) return;
    const music = descriptionMusic(description);
    info.replaceChildren();
    if (music.bpm) info.append(el('span', music.bpm + ' BPM', 'music-chip'));
    if (music.key)
      info.append(el('span', music.key + (music.scale ? ' ' + music.scale : ''), 'music-chip'));
    if (music.bpm || music.key) info.append(el('small', 'Из описания'));
  };
  if (item.description) show(item.description);
  if (item.service === 'youtube')
    (async () => {
      try {
        for (let n = 0; n < 65; n++) {
          if (onlineItem?.url !== item.url || version !== onlineMusicVersion) return;
          const r = await api('/api/description/' + item.id);
          if (r.status === 'done') {
            show(r.description);
            return;
          }
          if (r.status === 'error') return;
          await new Promise((resolve) => setTimeout(resolve, 800));
        }
      } catch {}
    })();
};

const importLabel = document.querySelector('.import-button');
importLabel.setAttribute('tabindex', '0');
importLabel.setAttribute('role', 'button');
importLabel.onkeydown = (e) => {
  if (e.key === 'Enter' || e.code === 'Space') {
    e.preventDefault();
    $('#import').click();
  }
};
audio.addEventListener('error', () => {
  if (playingId)
    toast('Не удалось воспроизвести файл. Сохраните его и откройте во внешнем плеере.');
});

let playLocalJob,
  restoreLocalJob,
  pendingLocalRestore,
  enqueueLocalJob,
  handlePlayerKey,
  pausePlayback;
const basePlay = playTrack;
const workspace = installWorkspace({
  api,
  toast,
  report,
  time,
  music: resolvedMusic,
  metric,
  tile,
  cover: coverArt,
  favorite: favoriteButton,
  compact: compactJob,
  statuses,
  setInspected: (id) => {
    inspectedId = id;
  },
  jobs: () => jobs,
  playing: () => playingId,
  inspected: () => inspectedId,
  pageName: () => activePage,
  openCatalog: () => page('discover'),
  handlePlayerKey: (event, step, opts) => handlePlayerKey?.(event, step, opts),
  pausePlayback: () => pausePlayback?.(),
  audio,
  clearPlaying: () => {
    playingId = null;
    audio.pause();
    audio.removeAttribute('src');
    audio.load();
    $('#player-title').textContent = 'Выберите трек';
    $('#player-artist').textContent = '';
    $('#player-art').replaceChildren(coverArt({ id: 'idle' }));
    $('#player-favorite').classList.remove('is-favorite');
    $('#player-favorite').setAttribute('aria-pressed', 'false');
    $('#player-favorite').setAttribute('aria-label', 'В избранное');
    for (const c of document.querySelectorAll(
      '#player .player-center button,#player #seek,#player-favorite,#player-trim',
    ))
      c.disabled = true;
    $('#elapsed').textContent = '0:00';
    $('#duration').textContent = '0:00';
    $('#seek').value = 0;
    $('#seek').max = 100;
    $('#seek').style.setProperty('--range-fill', '0%');
    syncPlayback();
  },
  enqueueTrack: (j) => enqueueLocalJob?.(j),
  play: (j, queue) => (playLocalJob ? playLocalJob(j, queue) : basePlay(j)),
  trim: (j) => openTrim(j),
  action: (j, label) => rowAction(j, label)?.click(),
  refresh: () => refresh(),
  openOriginal,
  onlineItems: () => searchItems,
  openOnline: (item) => openOnline(item),
  playerInfo,
  restore: (j, position) => {
    if (restoreLocalJob) restoreLocalJob(j, position);
    else pendingLocalRestore = { j, position };
  },
  sync: () => syncPlayback(),
});
render = () => workspace.render();
renderInspector = () => workspace.renderInspector();
renderQueue = () => workspace.renderQueue();
playTrack = (j) => workspace.play(j);
adjacent = (d) => workspace.adjacent(d);
const basicSync = syncPlayback;
syncPlayback = () => {
  basicSync();
  workspace.syncPlayer();
};
audio.onplay = syncPlayback;
audio.onpause = syncPlayback;
const basicClose = closeOnline;
closeOnline = () => {
  workspace.clearOnline();
  basicClose();
};
const basicOpen = openOnline;
openOnline = (item) => {
  basicOpen(item);
  workspace.attachOnline(item);
};
showUpdates = () => workspace.updateUpdates();
showUpdates();
const stateRead = (key, fallback) => {
  try {
    return JSON.parse(localStorage.getItem(key)) ?? fallback;
  } catch {
    return fallback;
  }
};
const qualityMemory = stateRead('quality-memory', {}),
  basicChoose = choose;
choose = (f) => {
  basicChoose(f);
  localStorage.setItem('download-format', f);
  $('#quality').value = qualityMemory[f] || $('#quality').value;
  $('#quality').dispatchEvent(new Event('sync-select'));
};
$('#quality').onchange = () => {
  qualityMemory[selected] = $('#quality').value;
  localStorage.setItem('quality-memory', JSON.stringify(qualityMemory));
};
const savedDownloadFormat = localStorage.getItem('download-format');
choose(formats[savedDownloadFormat] ? savedDownloadFormat : selected);
const oldDiscoverQuality = discoverQuality;
discoverQuality = () => {
  oldDiscoverQuality();
  localStorage.setItem('discover-format', $('#discover-format').value);
  $('#discover-quality').value =
    qualityMemory[$('#discover-format').value] || $('#discover-quality').value;
  $('#discover-format').dispatchEvent(new Event('sync-select'));
  $('#discover-quality').dispatchEvent(new Event('sync-select'));
};
$('#discover-format').onchange = discoverQuality;
$('#discover-quality').onchange = () => {
  qualityMemory[$('#discover-format').value] = $('#discover-quality').value;
  localStorage.setItem('quality-memory', JSON.stringify(qualityMemory));
};
const savedDiscoverFormat = localStorage.getItem('discover-format');
if (formats[savedDiscoverFormat]) $('#discover-format').value = savedDiscoverFormat;
discoverQuality();
const pasteHandler = $('#paste').onclick;
$('#paste').onclick = async () => {
  await pasteHandler();
  $('#url').dispatchEvent(new Event('input'));
};
$('#url').addEventListener('input', () => {
  if (syncingUrlDraft) return;
  const text = $('#url').value.trim(),
    value = inferService(text);
  if (/^https:\/\/\S+$/.test(text) && value !== service) {
    sourceDrafts[value] = text;
    source(value, { auto: true });
  }
});
const searchCache = stateRead('discover-cache', {});
function cacheSearch() {
  searchCache[discoverService] = {
    query: $('#discover-query').value,
    items: searchItems.slice(0, 30).map(({ description, ...item }) => item),
    page: searchPage,
    scroll: $('#workspace').scrollTop,
  };
  localStorage.setItem('discover-cache', JSON.stringify(searchCache));
}
discoverSource = (value) => {
  cacheSearch();
  cancelSearch();
  discoverService = value;
  localStorage.setItem('discover-service', JSON.stringify(value));
  document.body.dataset.service = value;
  for (const b of document.querySelectorAll('[data-discover]')) {
    b.classList.toggle('active', b.dataset.discover === value);
    b.setAttribute('aria-selected', String(b.dataset.discover === value));
  }
  const cached = searchCache[value];
  searchItems = cached?.items || [];
  searchPage = cached?.page || 1;
  searchQuery = cached?.query || '';
  $('#discover-query').value = searchQuery;
  $('#discover-message').textContent = searchItems.length ? 'Найдено: ' + searchItems.length : '';
  if (!searchItems.length && !searchQuery)
    $('#discover-results').replaceChildren(welcomeSearchBlock());
  else renderDiscover();
  searchControls();
  requestAnimationFrame(() => ($('#workspace').scrollTop = cached?.scroll || 0));
};
const runSearch = searchOnline;
searchOnline = async (more) => {
  const genBefore = searchGeneration;
  await runSearch(more);
  if (searchGeneration === genBefore + 1) cacheSearch();
};
let searchCacheTimer;
$('#discover-query').addEventListener('input', () => {
  clearTimeout(searchCacheTimer);
  searchCacheTimer = setTimeout(cacheSearch, 400);
});
if (searchCache[discoverService]) {
  const cached = searchCache[discoverService];
  searchItems = cached.items || [];
  searchPage = cached.page || 1;
  searchQuery = cached.query || '';
  $('#discover-query').value = searchQuery;
  if (searchItems.length) {
    $('#discover-message').textContent = 'Найдено: ' + searchItems.length;
    renderDiscover();
  }
  searchControls();
}
for (const b of document.querySelectorAll('[data-discover]')) {
  const active = b.dataset.discover === discoverService;
  b.classList.toggle('active', active);
  b.setAttribute('aria-selected', String(active));
}
const scrolls = stateRead('page-scrolls', {}),
  navigate = page;
let pageInitialized = false;
page = (name) => {
  if (pageInitialized) scrolls[activePage] = $('#workspace').scrollTop;
  pageInitialized = true;
  navigate(name);
  $('#workspace').scrollTop = scrolls[name] || 0;
  workspace.savePreferences();
  localStorage.setItem('page-scrolls', JSON.stringify(scrolls));
};
const savedPage = stateRead('workspace-state', {}).page;
const defaultLandingPage = document.body.dataset.mode === 'listener' ? 'home' : 'discover';
page(
  ['home', 'discover', 'download', 'library', 'favorites', 'settings'].includes(savedPage)
    ? savedPage === 'home' && document.body.dataset.mode !== 'listener'
      ? 'discover'
      : savedPage
    : defaultLandingPage,
);
const flushPreferences = window.yoump3FlushPreferences;
window.yoump3FlushPreferences = async () => {
  scrolls[activePage] = $('#workspace').scrollTop;
  localStorage.setItem('page-scrolls', JSON.stringify(scrolls));
  workspace.saveTrackPosition();
  workspace.savePreferences();
  await flushPreferences();
};
installLiquidMotion();
let healthChecking = false;
checkHealth = () => {
  if (healthChecking || ready) return;
  healthChecking = true;
  api('/api/health')
    .then((h) => {
      ready = h.ready;
      $('#engine').textContent = ready ? 'Готов к работе' : 'Инструменты недоступны';
      button();
    })
    .catch(() => {})
    .finally(() => {
      healthChecking = false;
    });
};
checkHealth();
await refresh();
$('#workspace').scrollTop = scrolls[activePage] || 0;
window.addEventListener('yoump3-before-pagehide', () => {
  scrolls[activePage] = $('#workspace').scrollTop;
  localStorage.setItem('page-scrolls', JSON.stringify(scrolls));
});
scheduleRefresh = () => {
  clearTimeout(refreshTimer);
  const active = jobs.some((j) => !terminal(j) || j.analysisStatus === 'running' || j.editing);
  refreshTimer = setTimeout(
    async () => {
      if (!document.hidden) await refresh();
      scheduleRefresh();
    },
    active ? 1500 : 30000,
  );
};
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) {
    refresh().finally(scheduleRefresh);
  }
});
scheduleRefresh();

// --- Local Music Platform Integration (YaMusic 1:1 Player + Floating Sidebar + Dual Mode + Catalog) ---
{
  // Clear legacy auto-advance so MusicPlayer owns dual-audio 0ms transitions & crossfade
  audio.onended = null;

  let musicPlatform = null;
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
    onPrefetch: (tracks) => musicPlatform?.prepareTracks(tracks),
  });

  let playbackMode = document.body.dataset.mode;
  let awaitingSession = true;
  let saveTimer;
  let lastSave = 0;
  function savePlayback() {
    clearTimeout(saveTimer);
    if (!musicEngine.current) return;
    lastSave = Date.now();
    const value = serializePlayback(musicEngine);
    if (value) {
      try {
        localStorage.setItem('playback-' + playbackMode, value);
      } catch {
        toast('Не удалось сохранить очередь на этом устройстве');
      }
    }
  }
  function restorePlayback() {
    if (!awaitingSession || !jobsTag || document.body.dataset.mode !== playbackMode) return;
    awaitingSession = false;
    if (musicEngine.current) return;
    const saved = parsePlayback(
      localStorage.getItem('playback-' + playbackMode),
      jobs,
      jobToMusicTrack,
    );
    if (saved) musicEngine.restoreSession(saved);
  }
  const flushWithWorkspace = window.yoump3FlushPreferences;
  window.yoump3FlushPreferences = async () => {
    savePlayback();
    await flushWithWorkspace();
  };
  window.addEventListener('yoump3-before-pagehide', savePlayback);
  let previousState;
  musicEngine.addEventListener('change', () => {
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
  musicEngine.addEventListener('change', () => {
    const volume = String(musicEngine.volume);
    if (volume === savedVolume) return;
    localStorage.setItem('volume', volume);
    savedVolume = volume;
  });
  musicEngine.addEventListener('playererror', (ev) => {
    if (ev.detail) toast(String(ev.detail));
  });
  musicEngine.addEventListener('trackunavailable', (ev) => {
    const detail = ev.detail;
    if (!detail || detail.recovered) return;
    if (detail.autoSkipped && detail.message) {
      toast(detail.message);
    }
  });
  musicEngine.addEventListener('playbacknotice', (ev) => {
    if (ev.detail) toast(String(ev.detail));
  });

  function downloadOptions() {
    return {
      mode: document.body.dataset.mode,
      format: selected || 'mp3',
      quality: $('#quality')?.value || '320',
    };
  }

  async function downloadCatalogTrack(track, { silent = false, options = downloadOptions() } = {}) {
    if (!track || track.source === 'local') return { duplicate: true };
    const { mode, format, quality } = options;
    if (document.body.dataset.mode !== mode) return { error: 'Режим изменён' };
    try {
      const result = await api('/api/music/download/' + encodeURIComponent(track.id), {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-YouMP3-Mode': mode },
        body: JSON.stringify({ track, format, quality }),
      });
      if (!result.id) throw Error('Сервер не подтвердил загрузку');
      if (document.body.dataset.mode === mode && !silent) {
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
      if (!silent && document.body.dataset.mode === mode) toast(error);
      return { error };
    }
  }

  let floatingSidebar = null;
  let ymPlayerUI = null;

  musicEngine.addEventListener('trackchange', () => {
    const t = musicEngine.current;
    playingId = t?.source === 'local' ? t.job_id || t.id : null;
    previewEnd = null;
    if (playingId) {
      const job = jobs.find((j) => j.id === playingId);
      if (job) playerInfo(job);
    }
    syncPlayback();
  });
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

  // Seed initial navigation entry
  recordNavEntry(activePage);

  // Mouse Back / Forward side buttons (button 3 & 4) + Alt+Left / Alt+Right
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

  const prevPageFn = page;
  page = (name) => {
    prevPageFn(name);
    recordNavEntry(name);
    if (name === 'detail' && !navRestoring) $('#workspace').scrollTop = 0;
    const isListener = musicPlatform?.state.mode === 'listener';
    const catalogLibrary = isListener || document.body.dataset.studioView === 'catalog';
    if (name === 'home' && isListener) void musicPlatform.renderHomePage();
    if (name === 'favorites') {
      if (isListener) {
        musicPlatform.renderFavoritesPage();
        void musicPlatform.refreshMusicLibrary();
      } else if (catalogLibrary) {
        musicPlatform.setLibraryTab('favorites');
      }
    }
    if (name === 'library' && catalogLibrary) {
      if (musicPlatform.state.libraryTab === 'favorites') musicPlatform.setLibraryTab('tracks');
      void musicPlatform.refreshMusicLibrary();
    }
    if (name === 'settings') void refreshCacheStats();
    requestAnimationFrame(() => {
      document.querySelectorAll('.tab-pill-group').forEach((g) => syncTabPill(g));
    });
  };

  // Re-bind sidebar nav clicks to the wrapped page() function
  for (const b of document.querySelectorAll('.sidebar button[data-page]')) {
    b.onclick = () => page(b.dataset.page);
  }

  function setStudioView(view) {
    document.body.dataset.studioView = view;
    const group = document.querySelector('.studio-library-switch');
    if (group) selectPillButton(group, 'data-studio-view', view);
    else {
      for (const btn of document.querySelectorAll('button[data-studio-view]')) {
        const active = btn.dataset.studioView === view;
        btn.classList.toggle('active', active);
        btn.setAttribute('aria-pressed', String(active));
      }
    }
    if (view === 'catalog') {
      musicPlatform.setLibraryTab(activePage === 'favorites' ? 'favorites' : 'tracks');
      void musicPlatform.refreshMusicLibrary();
    } else render();
  }
  for (const btn of document.querySelectorAll('button[data-studio-view]'))
    btn.onclick = () => setStudioView(btn.dataset.studioView);

  function applyAppMode(mode) {
    const isStudio = mode === 'studio';
    document.body.dataset.mode = isStudio ? 'studio' : 'listener';
    const pillLabel = $('#mode-pill-label');
    if (pillLabel) pillLabel.textContent = isStudio ? 'Студия' : 'Слушатель';
    const pillIcon = $('#mode-toggle-pill [data-icon]');
    if (pillIcon)
      pillIcon.replaceChildren(createIcon(isStudio ? 'sliders-horizontal' : 'headphones'));
    if (isStudio) setStudioView('files');
    else delete document.body.dataset.studioView;

    // Context panel is hidden by default in Listener mode, open by default in Studio mode
    const hidePanel = !isStudio;
    document.body.classList.toggle('panel-hidden', hidePanel);
    document.body.classList.remove('inspector-drawer');

    // If user leaves Studio mode while on Download page, move cleanly to Home;
    // if entering Studio mode while on Home, move cleanly to Search.
    if (!isStudio && !$('#download-page').hidden) {
      page('home');
    } else if (isStudio && !$('#home-page')?.hidden) {
      page('discover');
    }
    musicPlatform?.renderListenerLibrary();
    if (!isStudio) musicPlatform?.renderFavoritesPage();
  }

  musicPlatform = createMusicPlatformController({
    api,
    engine: musicEngine,
    getLocalJobs: () => jobs,
    onPlayTrack: (track, queue, opts) => {
      closeOnline();
      playingId = track.source === 'local' ? track.job_id || track.id : null;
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
      if (typeof renderTasteArtistsSettings === 'function') renderTasteArtistsSettings();
    },
    onLyricsOffsetsSynced: (offsets) => ymPlayerUI?.syncLyricsOffsets(offsets),
    onToast: toast,
    onSidebarPlaylistsChanged: (playlists, activeId) => {
      floatingSidebar?.renderPlaylists(playlists, activeId);
    },
    onShowPage: (name) => page(name),
    onNavigateBack: () => navigateHistory(-1),
    onModeChanged: (mode) => {
      savePlayback();
      playbackMode = mode;
      awaitingSession = true;
      closeOnline();
      playingId = null;
      musicEngine.reset();
      jobsTag = '';
      jobs = [];
      signature = '';
      render();
      applyAppMode(mode);
      if (activePage === 'detail') page(mode === 'listener' ? 'home' : 'discover');
      else if (activePage === 'home' && mode === 'studio') page('discover');
      else if (activePage === 'favorites' || activePage === 'library') page(activePage);
      void refresh();
      void refreshCacheStats();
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
        if (track?.id && /^dz:\d+$/.test(track.id)) {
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
      onAnalyzeTrack: async (track) => {
        const jobId = track?.job_id || (track?.source === 'local' ? track.id : null);
        if (!jobId) {
          toast('Сначала скачайте трек для анализа BPM и тональности');
          return;
        }
        try {
          await api('/api/analyze/' + jobId, { method: 'POST' });
          toast('Анализ BPM и тональности запущен');
          await refresh();
        } catch (e) {
          toast(e.message || 'Не удалось запустить анализ');
        }
      },
      onTrimTrack: (track) => {
        const jobId = track?.job_id || (track?.source === 'local' ? track.id : null);
        const job = jobs.find((j) => j.id === jobId);
        if (!job) {
          toast('Обрезка доступна для скачанных треков');
          return;
        }
        ymPlayerUI.collapseFullPlayer();
        openTrim(job);
      },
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
      onEditMetadata: (track) => {
        const jobId = track?.job_id || (track?.source === 'local' ? track.id : null);
        const job = jobs.find((j) => j.id === jobId);
        if (!job) return;
        ymPlayerUI.collapseFullPlayer();
        rowAction(job, 'Изменить данные')?.click();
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
          { signal, headers: { 'X-YouMP3-Mode': document.body.dataset.mode } },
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
        const headers = { 'X-YouMP3-Mode': document.body.dataset.mode };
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
                  'X-YouMP3-Mode': document.body.dataset.mode,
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
          } catch {
            // Keep backend fallback data (which may already have API annotations + LRCLIB lines)
          }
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
        } catch {
          // Local cache already saved; ignore transient server errors
        }
      },
      onToast: toast,
      getMode: () => musicPlatform.state.mode,
    },
  });

  // Bridge local YouMP3 playTrack() into the unified YaMusic player engine + Customizable Hotkeys
  pausePlayback = () => musicEngine.pause();
  let hotkeysMap = loadHotkeys();
  let recordingHotkeyAction = '';

  function openQuickSearchAction() {
    if (typeof window.yoump3QuickSearch === 'function') {
      window.yoump3QuickSearch();
      return;
    }
    page('discover');
    if ($('#catalog-mode-box')?.hidden) $('[data-search-source=catalog]')?.click();
    const input = $('#catalog-search-input');
    input?.focus();
    input?.select();
  }

  handlePlayerKey = (event, step, opts = {}) => {
    if (recordingHotkeyAction) return false;
    const target = event.target instanceof Element ? event.target : null;
    const editing =
      opts.editing ??
      Boolean(target?.matches('input,textarea,select') || target?.isContentEditable);
    const hasModifier = event.ctrlKey || event.metaKey || event.altKey;
    const matched = matchHotkeyAction(event, hotkeysMap);

    // Quick search works even when typing if bound with a modifier (e.g. Ctrl+K)
    if (matched === 'quickSearch' && (!editing || hasModifier) && !opts.inFullPlayer) {
      if (!event.repeat) openQuickSearchAction();
      return true;
    }
    if (editing) return false;
    if (opts.online && matched !== 'quickSearch') return false;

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

    // Convenience non-conflicting secondary defaults (Shift+Arrows = ±15s, KeyK = toggle)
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
  };
  enqueueLocalJob = (job) => {
    ymPlayerUI.enqueueTrack(jobToMusicTrack(job), true);
    return true;
  };
  playLocalJob = (j, orderedJobs) => {
    if (!j || j.status !== 'done') return;
    closeOnline();
    const queue = (orderedJobs || jobs)
      .filter((x) => x.status === 'done' && !x.deletedAt)
      .map(jobToMusicTrack);
    musicEngine.play(queue.find((t) => t.id === j.id) || jobToMusicTrack(j), queue);
    workspace.renderInspector?.();
  };

  restoreLocalJob = (job, position) => {
    if (job.status !== 'done' || job.deletedAt || musicEngine.current) return;
    const queue = jobs.filter((j) => j.status === 'done' && !j.deletedAt).map(jobToMusicTrack);
    const track = jobToMusicTrack(job);
    musicEngine.restore(track, queue, position >= track.duration_sec - 0.3 ? 0 : position);
  };
  restorePlayback();
  if (pendingLocalRestore) {
    restoreLocalJob(pendingLocalRestore.j, pendingLocalRestore.position);
    pendingLocalRestore = null;
  }

  // Refresh Listener Library & Favorites whenever local jobs update
  const origRefresh = refresh;
  refresh = async (...args) => {
    const before = jobs;
    const out = await origRefresh(...args);
    restorePlayback();
    if (jobs !== before) {
      musicPlatform.renderListenerLibrary();
      musicPlatform.renderFavoritesPage();
    }
    return out;
  };

  // Mount floating collapsible sidebar with playlists & drag-and-drop
  floatingSidebar = mountFloatingSidebar({
    sidebar: document.querySelector('.sidebar'),
    shell: document.querySelector('.app-shell'),
    onOpenPlaylist: (id) => musicPlatform.openPlaylist(id),
    onCreatePlaylist: (anchor) => void musicPlatform.promptNewPlaylist(anchor),
    onDropTrackToPlaylist: (id, track) =>
      void musicPlatform.togglePlaylistTrack(id, track, 'add').catch(report),
  });

  // Mount Home, Favorites, Catalog Search, Detail View, and Listener Library
  musicPlatform.mountHomePage($('#home-page'));
  musicPlatform.mountFavoritesPage($('#favorites-page'));
  musicPlatform.mountCatalogSearch($('#discover-page'), {
    onCloseRawSource: () => {
      void cancelSearch();
      closeOnline();
    },
    onSwitchRawSource: (svc, query) => {
      discoverSource(svc);
      if (query && $('#discover-query')) {
        $('#discover-query').value = query;
        searchOnline();
      }
    },
  });
  musicPlatform.mountDetailRoot($('#detail-page'));
  musicPlatform.mountListenerLibrary($('#listener-library-view'));
  mountAccountWidget({
    slot: $('#account-widget-slot'),
    api,
    onToast: toast,
    onSynced: () => void musicPlatform.refreshMusicLibrary(),
  });

  // Titlebar Mode Pill & Context Panel Toggle
  $('#mode-toggle-pill')?.addEventListener('click', () => void musicPlatform.openModePicker());

  // Settings: Recommendations — Favorite Taste Artists + optional Last.fm API key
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

  // Settings: Recommendations — 4 Keyless Wave Sources + Genius API Token + Custom Hotkeys
  const ALL_WAVE_SOURCES = ['deezer', 'ytmusic', 'playlists', 'musicmap'];
  function loadWaveSourcesSet() {
    const raw = (localStorage.getItem('wave-sources') || '').trim();
    if (!raw) return new Set(ALL_WAVE_SOURCES);
    const list = raw
      .split(',')
      .map((s) => s.trim().toLowerCase())
      .filter((s) => ALL_WAVE_SOURCES.includes(s));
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

  const geniusTokenInput = $('#genius-api-token-input');
  const geniusTokenSave = $('#genius-api-token-save');
  const updateGeniusBadge = () => {
    const badge = $('#genius-token-badge');
    if (badge) {
      const hasTok = Boolean((localStorage.getItem('genius-api-token') || '').trim());
      badge.textContent = hasTok ? 'Токен задан' : 'Без ключа';
    }
  };
  if (geniusTokenInput) {
    geniusTokenInput.value = localStorage.getItem('genius-api-token') || '';
  }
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

  // Settings: Customizable Hotkeys UI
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

  // Settings: Mode Switcher + Crossfade + Audio Cache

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

  // Hydrate newly added static data-icon placeholders in titlebar, sidebar, settings, discover
  for (const holder of document.querySelectorAll('[data-icon]')) {
    if (!holder.querySelector('svg')) holder.replaceChildren(createIcon(holder.dataset.icon));
  }

  // Apply saved mode & load music library
  applyAppMode(musicPlatform.state.mode);
  if (musicPlatform.state.mode === 'listener') {
    if (activePage === 'home') void musicPlatform.renderHomePage();
    else if (activePage === 'favorites') page('favorites');
  }
  void musicPlatform.refreshMusicLibrary().then(() => renderTasteArtistsSettings());
  void refreshCacheStats();
}
