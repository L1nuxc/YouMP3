import { iconMarkup } from './icons.js';

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function normStr(s) {
  return String(s || '')
    .toLowerCase()
    .replace(/ё/g, 'е')
    .replace(/[^a-z0-9а-я]+/gi, ' ')
    .trim();
}

export function parseTxtLines(raw) {
  const out = [];
  const seen = new Set();
  for (const line of String(raw || '').split(/\r?\n/)) {
    let s = line.trim().replace(/^\uFEFF/, '');
    if (!s) continue;
    if (s.startsWith('#EXTINF:')) {
      const idx = s.indexOf(',');
      if (idx >= 0) s = s.slice(idx + 1).trim();
      else continue;
    } else if (s.startsWith('#')) {
      continue;
    }
    if (/^https?:\/\//i.test(s)) continue;
    s = s.replace(/^\d{1,4}[.)]\s+/, '').trim();
    if (!s) continue;
    let artist = '';
    let title = s;
    for (const sep of [' — ', ' – ', ' - ', '\t']) {
      const pos = s.indexOf(sep);
      if (pos > 0) {
        artist = s.slice(0, pos).trim().replace(/^"|"$/g, '');
        title = s
          .slice(pos + sep.length)
          .trim()
          .replace(/^"|"$/g, '');
        break;
      }
    }
    const key = `${artist.toLowerCase()}::${title.toLowerCase()}`;
    if (title && !seen.has(key)) {
      seen.add(key);
      out.push({ artist, title });
      if (out.length >= 1000) break;
    }
  }
  return out;
}

function pickBestCatalogMatch(tracks, target) {
  if (!Array.isArray(tracks) || !tracks.length) return null;
  const wantT = normStr(target.title);
  const wantA = normStr(target.artist);
  let best = tracks[0];
  let bestScore = -1;
  for (const item of tracks.slice(0, 8)) {
    const gt = normStr(item.title);
    const ga = normStr(item.artist);
    let score = 0;
    if (wantT && gt === wantT) score += 60;
    else if (wantT && (gt.includes(wantT) || wantT.includes(gt))) score += 35;
    if (wantA) {
      if (ga === wantA) score += 45;
      else if (ga.includes(wantA) || wantA.includes(ga)) score += 25;
      else {
        const firstA = wantA.split(' ')[0];
        if (firstA && firstA.length >= 2 && ga.includes(firstA)) score += 15;
      }
    }
    if (/karaoke|караоке|minus|минусовка|ringtone|cover version/i.test(item.title || '')) {
      score -= 40;
    }
    if (score > bestScore) {
      bestScore = score;
      best = item;
    }
  }
  return bestScore >= 20 ? best : tracks[0];
}

function downloadTxtFile(filename, content) {
  const safeName =
    String(filename || 'playlist')
      .replace(/[\\/:*?"<>|]+/g, '_')
      .trim() || 'playlist';
  const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = safeName.endsWith('.txt') ? safeName : `${safeName}.txt`;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/**
 * Modal for importing playlists / libraries from Yandex Music, Spotify, or TXT files.
 * Flow: URL/File -> Convert to editable TXT (downloadable) -> Import to Playlist / Liked / Both.
 */
export function openExternalImportModal({
  api,
  onImported,
  onOpenPlaylist,
  onShowFavorites,
  onToast,
}) {
  let dialog = document.getElementById('external-import-dialog');
  if (!dialog) {
    dialog = document.createElement('dialog');
    dialog.id = 'external-import-dialog';
    dialog.className = 'artist-picker-dialog external-import-dialog';
    document.body.append(dialog);
  }

  let running = false;
  let aborted = false;
  let lastCreatedPlaylistId = '';

  dialog.innerHTML = `
    <div class="ext-import-shell">
      <header class="ext-import-head">
        <div>
          <h2>Импорт из Яндекс Музыки, Spotify и SoundCloud</h2>
          <p>Вставьте ссылку на публичный плейлист, альбом или трек, либо загрузите .txt / .m3u / .csv — переведём в список и добавим в библиотеку.</p>
        </div>
        <button type="button" class="artist-picker-close" id="ext-import-close" aria-label="Закрыть">${iconMarkup('close')}</button>
      </header>

      <div class="ext-import-body">
        <div class="ext-import-source-row">
          <input
            type="url"
            id="ext-import-url"
            placeholder="https://music.yandex.ru/..., https://open.spotify.com/... или https://soundcloud.com/..."
            autocomplete="off"
            spellcheck="false"
            aria-label="Ссылка на плейлист Яндекс Музыки, Spotify или SoundCloud"
          />
          <button type="button" class="music-btn-primary" id="ext-import-parse-btn">${iconMarkup('sparkles')}В TXT</button>
        </div>

        <div class="ext-import-meta-row">
          <label class="ext-import-field">
            <span>Название плейлиста</span>
            <input type="text" id="ext-import-title" maxlength="100" value="Импортированный плейлист" placeholder="Название нового плейлиста" />
          </label>
          <div class="ext-import-txt-tools">
            <label class="pill-chip" for="ext-import-file">${iconMarkup('folder-plus')}Загрузить .txt</label>
            <input type="file" id="ext-import-file" accept=".txt,.csv,.m3u,.m3u8" hidden />
            <button type="button" class="pill-chip" id="ext-import-download-txt" disabled>${iconMarkup('download')}Скачать .txt</button>
          </div>
        </div>

        <div class="ext-import-txt-wrap">
          <div class="ext-import-txt-head">
            <span>Список треков (TXT · по одному на строку: Исполнитель - Название)</span>
            <strong id="ext-import-line-count">0 треков</strong>
          </div>
          <textarea
            id="ext-import-textarea"
            rows="8"
            spellcheck="false"
            placeholder="Например:&#10;5opka, MellSher - Imbalance&#10;Face - СПАСАТЕЛЬНЫЙ КРУГ&#10;Дайте танк (!) - М"
          ></textarea>
        </div>

        <div class="ext-import-target">
          <span class="ext-import-target-label">Куда добавить треки</span>
          <div class="ext-import-target-pills" role="radiogroup" aria-label="Куда добавить треки">
            <label class="ext-target-option">
              <input type="radio" name="ext-import-dest" value="playlist" checked />
              <span>Создать плейлист</span>
            </label>
            <label class="ext-target-option">
              <input type="radio" name="ext-import-dest" value="liked" />
              <span>В «Любимое»</span>
            </label>
            <label class="ext-target-option">
              <input type="radio" name="ext-import-dest" value="both" />
              <span>Плейлист + «Любимое»</span>
            </label>
          </div>
        </div>

        <div class="ext-import-progress" id="ext-import-progress" hidden>
          <div class="ext-import-progress-bar"><span id="ext-import-progress-fill"></span></div>
          <p id="ext-import-status" role="status"></p>
        </div>
      </div>

      <footer class="ext-import-footer">
        <span class="ext-import-hint" id="ext-import-summary">Готово к распознаванию или вставке списка</span>
        <div class="ext-import-footer-actions">
          <button type="button" class="artist-picker-cancel" id="ext-import-cancel">Закрыть</button>
          <button type="button" class="music-btn-primary" id="ext-import-run-btn" disabled>${iconMarkup('check')}<span>Импортировать</span></button>
        </div>
      </footer>
    </div>
  `;

  const urlInput = dialog.querySelector('#ext-import-url');
  const parseBtn = dialog.querySelector('#ext-import-parse-btn');
  const titleInput = dialog.querySelector('#ext-import-title');
  const fileInput = dialog.querySelector('#ext-import-file');
  const downloadBtn = dialog.querySelector('#ext-import-download-txt');
  const textarea = dialog.querySelector('#ext-import-textarea');
  const lineCountEl = dialog.querySelector('#ext-import-line-count');
  const progressBox = dialog.querySelector('#ext-import-progress');
  const progressFill = dialog.querySelector('#ext-import-progress-fill');
  const statusEl = dialog.querySelector('#ext-import-status');
  const summaryEl = dialog.querySelector('#ext-import-summary');
  const runBtn = dialog.querySelector('#ext-import-run-btn');
  const cancelBtn = dialog.querySelector('#ext-import-cancel');
  const closeBtn = dialog.querySelector('#ext-import-close');

  const updateCounts = () => {
    const parsed = parseTxtLines(textarea.value);
    lineCountEl.textContent = `${parsed.length} треков`;
    downloadBtn.disabled = parsed.length === 0;
    runBtn.disabled = running || parsed.length === 0;
    return parsed;
  };

  const closeModal = () => {
    if (running) {
      aborted = true;
      statusEl.textContent = 'Останавливаем импорт…';
      return;
    }
    dialog.close();
  };

  closeBtn.onclick = closeModal;
  cancelBtn.onclick = closeModal;
  let backdropDown = false;
  dialog.onmousedown = (e) => {
    backdropDown = e.target === dialog;
  };
  dialog.onmouseup = (e) => {
    if (backdropDown && e.target === dialog && !running) dialog.close();
    backdropDown = false;
  };

  textarea.addEventListener('input', updateCounts);

  downloadBtn.addEventListener('click', () => {
    const content = textarea.value.trim();
    if (!content) return;
    downloadTxtFile(titleInput.value.trim() || 'yoump3-import', content);
    onToast?.('Файл .txt сохранён');
  });

  fileInput.addEventListener('change', async () => {
    const file = fileInput.files?.[0];
    if (!file) return;
    try {
      const raw = await file.text();
      const tracks = parseTxtLines(raw);
      const txt = tracks.map((t) => (t.artist ? `${t.artist} - ${t.title}` : t.title)).join('\n');
      textarea.value = txt;
      const stem = file.name.replace(/\.[^.]+$/, '').trim();
      if (stem) titleInput.value = stem;
      updateCounts();
      summaryEl.textContent = `Загружено из файла: ${tracks.length} треков`;
    } catch {
      onToast?.('Не удалось прочитать файл');
    }
    fileInput.value = '';
  });

  parseBtn.addEventListener('click', async () => {
    const url = urlInput.value.trim();
    if (!url) {
      urlInput.focus();
      onToast?.('Вставьте ссылку Яндекс Музыки, Spotify или SoundCloud');
      return;
    }
    parseBtn.disabled = true;
    const prevHtml = parseBtn.innerHTML;
    parseBtn.textContent = 'Загружаем…';
    summaryEl.textContent = 'Получаем список треков и переводим в TXT…';
    try {
      const res = await api('/api/music/import-external/parse', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ url }),
      });
      textarea.value = res.txt || '';
      if (res.title) titleInput.value = res.title;
      const count = updateCounts().length;
      const srcName =
        res.source === 'yandex'
          ? 'Яндекс Музыки'
          : res.source === 'spotify'
            ? 'Spotify'
            : res.source === 'soundcloud'
              ? 'SoundCloud'
              : 'текста';
      summaryEl.textContent = `Распознано из ${srcName}: ${count} треков (можно отредактировать или скачать .txt)`;
      onToast?.(`Готово! Распознано треков: ${count}`);
    } catch (err) {
      summaryEl.textContent = err?.message || 'Не удалось загрузить плейлист';
      onToast?.(err?.message || 'Не удалось распознать ссылку');
    } finally {
      parseBtn.disabled = false;
      parseBtn.innerHTML = prevHtml;
    }
  });

  runBtn.addEventListener('click', async () => {
    const lines = updateCounts();
    if (!lines.length || running) return;
    const dest = dialog.querySelector('input[name="ext-import-dest"]:checked')?.value || 'playlist';
    const wantPlaylist = dest === 'playlist' || dest === 'both';
    const wantLiked = dest === 'liked' || dest === 'both';
    const playlistTitle = titleInput.value.trim() || 'Импортированный плейлист';

    running = true;
    aborted = false;
    lastCreatedPlaylistId = '';
    runBtn.disabled = true;
    parseBtn.disabled = true;
    cancelBtn.textContent = 'Остановить';
    progressBox.hidden = false;
    progressFill.style.width = '0%';
    statusEl.textContent = `Ищем треки в каталоге: 0 из ${lines.length}…`;

    const matched = [];
    const seenIds = new Set();
    let processed = 0;
    let failedCount = 0;

    // Resolve in small parallel batches of 3 to stay fast & gentle on API limits
    const batchSize = 3;
    for (let i = 0; i < lines.length; i += batchSize) {
      if (aborted) break;
      const slice = lines.slice(i, i + batchSize);
      const results = await Promise.all(
        slice.map(async (item) => {
          const q = item.artist ? `${item.artist} ${item.title}` : item.title;
          try {
            const data = await api(
              `/api/catalog/search?q=${encodeURIComponent(q)}&type=tracks&record=0`,
            );
            return pickBestCatalogMatch(data?.tracks || [], item);
          } catch {
            return null;
          }
        }),
      );
      for (const found of results) {
        processed++;
        if (found?.id && !seenIds.has(found.id)) {
          seenIds.add(found.id);
          matched.push(found);
        } else if (!found) {
          failedCount++;
        }
      }
      const pct = Math.round((processed / lines.length) * 100);
      progressFill.style.width = `${pct}%`;
      statusEl.textContent = `Поиск: ${processed} из ${lines.length} · найдено ${matched.length}${failedCount ? ` · не найдено ${failedCount}` : ''}`;
    }

    try {
      if (matched.length) {
        if (wantPlaylist) {
          statusEl.textContent = `Создаём плейлист «${playlistTitle}» (${matched.length} треков)…`;
          const created = await api('/api/music/playlists', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
              title: playlistTitle,
              description: `Импортировано треков: ${matched.length}`,
              tracks: matched,
            }),
          });
          lastCreatedPlaylistId = created?.id || '';
        }
        if (wantLiked) {
          statusEl.textContent = `Добавляем в «Любимое» (${matched.length} треков)…`;
          for (let i = 0; i < matched.length; i++) {
            const tr = matched[i];
            await api('/api/music/favorites/' + encodeURIComponent(tr.id), {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ track: tr }),
            }).catch(() => {});
          }
        }
        await onImported?.();
      }

      const finalMsg = aborted
        ? `Остановлено · импортировано ${matched.length} из ${lines.length}`
        : matched.length
          ? `Готово! Импортировано ${matched.length} из ${lines.length} треков${failedCount ? ` (не найдено: ${failedCount})` : ''}`
          : 'Не удалось найти треки в каталоге. Проверьте формат строк.';
      statusEl.textContent = finalMsg;
      summaryEl.textContent = finalMsg;
      if (matched.length) {
        onToast?.(finalMsg);
        dialog.close();
        if (wantPlaylist && lastCreatedPlaylistId) {
          onOpenPlaylist?.(lastCreatedPlaylistId);
        } else if (wantLiked) {
          onShowFavorites?.();
        }
      }
    } catch (err) {
      statusEl.textContent = err?.message || 'Ошибка сохранения импорта';
      onToast?.(err?.message || 'Не удалось сохранить импорт');
    } finally {
      running = false;
      parseBtn.disabled = false;
      cancelBtn.textContent = 'Закрыть';
      updateCounts();
    }
  });

  if (!dialog.open) dialog.showModal();
  urlInput.focus();
}
