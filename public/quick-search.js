import { iconMarkup } from './icons.js';
import { artworkSize, getTrackArtists } from './ym-player-engine.js';

function esc(value) {
  return String(value ?? '').replace(
    /[&<>"']/g,
    (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c],
  );
}

function fmtDur(sec) {
  const s = Math.max(0, Math.round(Number(sec) || 0));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

export function createQuickSearchPalette({
  api,
  getCatalogSourcesParam,
  getLocalData,
  isTrackLiked,
  onPlayTrack,
  onToggleLike,
  onOpenArtist,
  onOpenAlbum,
  onOpenPlaylist,
  onNavigate,
  onCreatePlaylist,
  onOpenFullSearch,
  onRemoveSearchHistory,
}) {
  const dialog = document.createElement('dialog');
  dialog.className = 'quick-search-modal';
  dialog.setAttribute('aria-label', 'Быстрый поиск');
  dialog.innerHTML = `
    <div class="quick-search-box">
      <div class="quick-search-input-row">
        <span class="quick-search-icon">${iconMarkup('search')}</span>
        <input type="search" id="quick-search-input" spellcheck="false" autocomplete="off"
          placeholder="Треки, артисты, альбомы или плейлисты…" aria-label="Быстрый поиск" />
        <button type="button" class="music-row-btn" id="quick-search-clear" hidden aria-label="Очистить">${iconMarkup('x')}</button>
        <kbd class="quick-search-esc">Esc</kbd>
      </div>
      <div class="quick-search-body" id="quick-search-body" role="listbox"></div>
      <div class="quick-search-footer">
        <div class="quick-search-hints">
          <span><kbd>↑↓</kbd> выбор</span>
          <span><kbd>Enter</kbd> открыть</span>
          <span><kbd>Esc</kbd> закрыть</span>
        </div>
        <button type="button" class="quick-search-all-btn" id="quick-search-open-all" hidden>
          Все результаты в поиске →
        </button>
      </div>
    </div>
  `;
  document.body.append(dialog);

  const input = dialog.querySelector('#quick-search-input');
  const clearBtn = dialog.querySelector('#quick-search-clear');
  const body = dialog.querySelector('#quick-search-body');
  const openAllBtn = dialog.querySelector('#quick-search-open-all');

  let debounceTimer = 0;
  let activeAbort = null;
  let activeIndex = -1;
  let itemMap = new Map();
  let lastCatalogResult = null;
  let currentQuery = '';

  function getFocusableRows() {
    return [...body.querySelectorAll('.qs-item')];
  }

  function setActiveIndex(nextIdx) {
    const rows = getFocusableRows();
    if (!rows.length) {
      activeIndex = -1;
      return;
    }
    const clamped = ((nextIdx % rows.length) + rows.length) % rows.length;
    activeIndex = clamped;
    rows.forEach((row, i) => {
      const active = i === clamped;
      row.classList.toggle('is-active', active);
      row.setAttribute('aria-selected', String(active));
      if (active) row.scrollIntoView({ block: 'nearest' });
    });
  }

  function renderLocalTrackRow(track, queue) {
    const key = `t:${track.id}`;
    itemMap.set(key, { kind: 'track', track, queue });
    const liked = Boolean(isTrackLiked?.(track));
    const artists = getTrackArtists(track)
      .map((a) => a.name)
      .join(', ');
    const cover = track.cover_url
      ? `<img src="${esc(artworkSize(track.cover_url, 56))}" alt="" referrerpolicy="no-referrer" />`
      : iconMarkup('music-2');
    return `<div class="qs-item" data-qs-key="${esc(key)}" role="option" tabindex="-1">
      <span class="qs-art">${cover}</span>
      <span class="qs-meta"><strong>${esc(track.title)}</strong><small>${esc(artists || track.artist || '')}</small></span>
      <span class="qs-dur">${fmtDur(track.duration_sec)}</span>
      <button type="button" class="music-row-btn qs-like${liked ? ' liked' : ''}" data-qs-like="${esc(track.id)}" aria-label="${liked ? 'Убрать из любимого' : 'В любимое'}" title="${liked ? 'Убрать из любимого' : 'В любимое'}">${iconMarkup('heart')}</button>
    </div>`;
  }

  function renderEmptyState() {
    itemMap.clear();
    const { searchHistory = [], playlists = [], recentTracks = [] } = getLocalData?.() || {};
    const parts = [];

    const cleanHistory = searchHistory
      .map((h) => (typeof h === 'string' ? h : String(h?.query || '')).trim())
      .filter((q) => q && q !== '[object Object]');
    if (cleanHistory.length) {
      parts.push(`<div class="qs-group">
        <div class="qs-group-head">Недавний поиск</div>
        <div class="qs-chips">
          ${cleanHistory
            .slice(0, 8)
            .map(
              (q) => `<span class="qs-chip-wrap">
                <button type="button" class="pill-chip" data-qs-query="${esc(q)}">${iconMarkup('clock')}${esc(q)}</button>
                <button type="button" class="qs-chip-del" data-qs-del-hist="${esc(q)}" aria-label="Удалить">${iconMarkup('x')}</button>
              </span>`,
            )
            .join('')}
        </div>
      </div>`);
    }

    const shortcuts = [
      { key: 'nav:home', icon: 'home', label: 'Главная', sub: 'Подборки и поток' },
      { key: 'nav:library', icon: 'library', label: 'Библиотека', sub: 'Всё на одной странице' },
      { key: 'nav:favorites', icon: 'heart', label: 'Любимое', sub: 'Понравившиеся треки' },
      { key: 'act:new-playlist', icon: 'plus', label: 'Создать плейлист', sub: 'Новая подборка' },
    ];
    for (const s of shortcuts) itemMap.set(s.key, { kind: 'shortcut', id: s.key });
    parts.push(`<div class="qs-group">
      <div class="qs-group-head">Быстрые действия</div>
      ${shortcuts
        .map(
          (s) => `<div class="qs-item" data-qs-key="${esc(s.key)}" role="option" tabindex="-1">
            <span class="qs-art qs-icon-art">${iconMarkup(s.icon)}</span>
            <span class="qs-meta"><strong>${esc(s.label)}</strong><small>${esc(s.sub)}</small></span>
          </div>`,
        )
        .join('')}
    </div>`);

    if (playlists.length) {
      parts.push(`<div class="qs-group">
        <div class="qs-group-head">Ваши плейлисты</div>
        ${playlists
          .slice(0, 4)
          .map((p) => {
            const key = `pl:${p.id}`;
            itemMap.set(key, { kind: 'playlist', id: p.id });
            const cover = p.cover_url || p.tracks?.[0]?.cover_url || '';
            return `<div class="qs-item" data-qs-key="${esc(key)}" role="option" tabindex="-1">
              <span class="qs-art">${cover ? `<img src="${esc(artworkSize(cover, 56))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('list-music')}</span>
              <span class="qs-meta"><strong>${esc(p.title)}</strong><small>Плейлист · ${p.tracks?.length || 0} тр.</small></span>
            </div>`;
          })
          .join('')}
      </div>`);
    }

    if (recentTracks.length) {
      parts.push(`<div class="qs-group">
        <div class="qs-group-head">Недавно слушали</div>
        ${recentTracks
          .slice(0, 4)
          .map((t) => renderLocalTrackRow(t, recentTracks))
          .join('')}
      </div>`);
    }

    body.innerHTML = parts.join('');
    openAllBtn.hidden = true;
    activeIndex = -1;
  }

  function renderResults(q, catalogData = null, loading = false) {
    itemMap.clear();
    const norm = q.trim().toLowerCase();
    const { localTracks = [], playlists = [] } = getLocalData?.() || {};
    const matchStr = (s) =>
      String(s || '')
        .toLowerCase()
        .includes(norm);

    const matchedPlaylists = playlists
      .filter((p) => matchStr(p.title) || matchStr(p.description))
      .slice(0, 3);
    const matchedLocal = localTracks
      .filter((t) => matchStr(t.title) || matchStr(t.artist) || matchStr(t.album))
      .slice(0, 4);

    const localIds = new Set(matchedLocal.map((t) => t.id));
    const catArtists = (catalogData?.artists || []).slice(0, 3);
    const catAlbums = (catalogData?.albums || []).slice(0, 3);
    const catTracks = (catalogData?.tracks || []).filter((t) => !localIds.has(t.id)).slice(0, 6);

    const sections = [];

    if (matchedPlaylists.length) {
      sections.push(`<div class="qs-group">
        <div class="qs-group-head">Плейлисты</div>
        ${matchedPlaylists
          .map((p) => {
            const key = `pl:${p.id}`;
            itemMap.set(key, { kind: 'playlist', id: p.id });
            const cover = p.cover_url || p.tracks?.[0]?.cover_url || '';
            return `<div class="qs-item" data-qs-key="${esc(key)}" role="option" tabindex="-1">
              <span class="qs-art">${cover ? `<img src="${esc(artworkSize(cover, 56))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('list-music')}</span>
              <span class="qs-meta"><strong>${esc(p.title)}</strong><small>Плейлист · ${p.tracks?.length || 0} тр.</small></span>
            </div>`;
          })
          .join('')}
      </div>`);
    }

    if (matchedLocal.length) {
      sections.push(`<div class="qs-group">
        <div class="qs-group-head">В вашей библиотеке</div>
        ${matchedLocal.map((t) => renderLocalTrackRow(t, matchedLocal)).join('')}
      </div>`);
    }

    if (catArtists.length) {
      sections.push(`<div class="qs-group">
        <div class="qs-group-head">Артисты</div>
        ${catArtists
          .map((a) => {
            const key = `ar:${a.id}`;
            itemMap.set(key, { kind: 'artist', id: a.id });
            return `<div class="qs-item" data-qs-key="${esc(key)}" role="option" tabindex="-1">
              <span class="qs-art is-round">${a.picture_url ? `<img src="${esc(artworkSize(a.picture_url, 56))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('circle-user-round')}</span>
              <span class="qs-meta"><strong>${esc(a.name)}</strong><small>Исполнитель</small></span>
            </div>`;
          })
          .join('')}
      </div>`);
    }

    if (catAlbums.length) {
      sections.push(`<div class="qs-group">
        <div class="qs-group-head">Альбомы</div>
        ${catAlbums
          .map((a) => {
            const key = `al:${a.id}`;
            itemMap.set(key, { kind: 'album', id: a.id });
            return `<div class="qs-item" data-qs-key="${esc(key)}" role="option" tabindex="-1">
              <span class="qs-art">${a.cover_url ? `<img src="${esc(artworkSize(a.cover_url, 56))}" alt="" referrerpolicy="no-referrer" />` : iconMarkup('disc-3')}</span>
              <span class="qs-meta"><strong>${esc(a.title)}</strong><small>${esc(a.artist || 'Альбом')}</small></span>
            </div>`;
          })
          .join('')}
      </div>`);
    }

    if (catTracks.length) {
      sections.push(`<div class="qs-group">
        <div class="qs-group-head">Треки из каталога</div>
        ${catTracks.map((t) => renderLocalTrackRow(t, catTracks)).join('')}
      </div>`);
    }

    if (loading) {
      sections.push(`<div class="qs-loading">Ищем в каталоге…</div>`);
    } else if (!sections.length) {
      sections.push(
        `<div class="qs-empty">${iconMarkup('search')}<p>Ничего не найдено по запросу «${esc(q)}».</p></div>`,
      );
    }

    body.innerHTML = sections.join('');
    openAllBtn.hidden = !norm;
    if (activeIndex < 0 && getFocusableRows().length) setActiveIndex(0);
  }

  function triggerSearch(raw) {
    currentQuery = raw;
    clearBtn.hidden = !raw;
    const q = raw.trim();
    clearTimeout(debounceTimer);
    activeAbort?.abort();
    activeAbort = null;
    lastCatalogResult = null;
    activeIndex = -1;

    if (!q) {
      renderEmptyState();
      return;
    }

    // Immediate local results (0ms)
    renderResults(q, null, true);

    debounceTimer = setTimeout(async () => {
      const controller = new AbortController();
      activeAbort = controller;
      try {
        const srcParam = typeof getCatalogSourcesParam === 'function' ? getCatalogSourcesParam() : '';
        const data = await api(
          `/api/catalog/search?q=${encodeURIComponent(q)}&type=all${srcParam ? '&sources=' + encodeURIComponent(srcParam) : ''}`,
          { signal: controller.signal },
        );
        if (controller.signal.aborted || input.value.trim() !== q) return;
        lastCatalogResult = data;
        renderResults(q, data, false);
      } catch (err) {
        if (err?.name === 'AbortError' || input.value.trim() !== q) return;
        renderResults(q, null, false);
      }
    }, 180);
  }

  function activateEntry(entry) {
    if (!entry) return;
    if (entry.kind === 'track') {
      close();
      onPlayTrack?.(entry.track, entry.queue?.length ? entry.queue : [entry.track]);
    } else if (entry.kind === 'artist') {
      close();
      onOpenArtist?.(entry.id);
    } else if (entry.kind === 'album') {
      close();
      onOpenAlbum?.(entry.id);
    } else if (entry.kind === 'playlist') {
      close();
      onOpenPlaylist?.(entry.id);
    } else if (entry.kind === 'shortcut') {
      close();
      if (entry.id === 'act:new-playlist') onCreatePlaylist?.();
      else onNavigate?.(entry.id.slice(4));
    }
  }

  function open(initialQuery = '') {
    if (!dialog.open) dialog.showModal();
    if (initialQuery) input.value = initialQuery;
    input.focus();
    input.select();
    triggerSearch(input.value);
  }

  function close() {
    clearTimeout(debounceTimer);
    activeAbort?.abort();
    activeAbort = null;
    if (dialog.open) dialog.close();
  }

  input.addEventListener('input', () => triggerSearch(input.value));
  clearBtn.addEventListener('click', () => {
    input.value = '';
    input.focus();
    triggerSearch('');
  });
  openAllBtn.addEventListener('click', () => {
    const q = input.value.trim();
    close();
    if (q) onOpenFullSearch?.(q);
  });

  dialog.addEventListener('click', (event) => {
    if (event.target === dialog) {
      close();
      return;
    }
    const delHist = event.target.closest('[data-qs-del-hist]');
    if (delHist) {
      event.stopPropagation();
      void Promise.resolve(onRemoveSearchHistory?.(delHist.dataset.qsDelHist)).then(() => {
        if (!input.value.trim()) renderEmptyState();
      });
      return;
    }
    const chipQ = event.target.closest('[data-qs-query]');
    if (chipQ) {
      input.value = chipQ.dataset.qsQuery;
      input.focus();
      triggerSearch(input.value);
      return;
    }
    const likeBtn = event.target.closest('[data-qs-like]');
    if (likeBtn) {
      event.stopPropagation();
      const row = likeBtn.closest('.qs-item');
      const entry = row ? itemMap.get(row.dataset.qsKey) : null;
      if (entry?.track) {
        void Promise.resolve(onToggleLike?.(entry.track)).then(() => {
          const liked = Boolean(isTrackLiked?.(entry.track));
          likeBtn.classList.toggle('liked', liked);
          likeBtn.setAttribute('aria-label', liked ? 'Убрать из любимого' : 'В любимое');
        });
      }
      return;
    }
    const row = event.target.closest('.qs-item');
    if (row) {
      activateEntry(itemMap.get(row.dataset.qsKey));
    }
  });

  dialog.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      setActiveIndex(activeIndex + 1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      setActiveIndex(activeIndex - 1);
    } else if (event.key === 'Enter') {
      const rows = getFocusableRows();
      if (activeIndex >= 0 && rows[activeIndex]) {
        event.preventDefault();
        activateEntry(itemMap.get(rows[activeIndex].dataset.qsKey));
      } else if (input.value.trim()) {
        event.preventDefault();
        const q = input.value.trim();
        close();
        onOpenFullSearch?.(q);
      }
    } else if (event.key === 'Escape') {
      event.preventDefault();
      close();
    }
  });

  return { open, close, isOpen: () => dialog.open };
}
