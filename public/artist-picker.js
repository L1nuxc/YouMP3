import { iconMarkup } from './icons.js';
import { artworkSize } from './ym-player-engine.js';

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function allowMotion() {
  return !window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

let pickerSession = 0;

/**
 * Interactive Favorite Artists picker modal (adapted from YaMusic).
 * Clicking any artist selects them and dynamically expands similar artists around them.
 */
export async function openArtistPicker({ api, onSaved, onToast }) {
  const session = ++pickerSession;
  let dialog = document.getElementById('artist-picker-dialog');
  if (!dialog) {
    dialog = document.createElement('dialog');
    dialog.id = 'artist-picker-dialog';
    dialog.className = 'artist-picker-dialog';
    document.body.append(dialog);
  }

  const active = () => session === pickerSession && dialog.open;

  dialog.innerHTML = `
    <div class="artist-picker-shell">
      <div class="artist-picker-head">
        <div class="artist-picker-head-text">
          <h2>Любимые исполнители</h2>
          <p>Выберите артистов — «Моя волна» и главная подстроятся под ваш вкус. При выборе рядом появятся похожие.</p>
        </div>
        <button type="button" class="artist-picker-close" data-close-picker aria-label="Закрыть">${iconMarkup('close')}</button>
      </div>
      <div class="artist-picker-body">
        <p class="artist-picker-status" role="status">Загружаем исполнителей…</p>
      </div>
    </div>
  `;
  dialog.querySelector('[data-close-picker]')?.addEventListener('click', () => dialog.close());
  dialog.onclick = (e) => {
    if (e.target === dialog) dialog.close();
  };
  if (!dialog.open) dialog.showModal();

  try {
    const favorites = await api('/api/music/taste-artists');
    if (!active()) return;

    const selected = new Map(
      (favorites?.artists || []).map((a) => [
        Number(a.id),
        { id: Number(a.id), name: a.name || '', picture_url: a.picture_url || '' },
      ]),
    );
    const known = new Map(selected);
    const relatedCache = new Map();

    let query = '';
    let nextIndex = 0;
    let pageRequest = null;
    const relatedRequests = new Map();
    const expanded = new Set();
    let timer = 0;
    let saving = false;

    const shell = dialog.querySelector('.artist-picker-shell');
    shell.innerHTML = `
      <div class="artist-picker-head">
        <div class="artist-picker-head-text">
          <h2>Любимые исполнители</h2>
          <p>Выберите артистов — «Моя волна» и главная подстроятся под ваш вкус. При выборе рядом появятся похожие.</p>
        </div>
        <button type="button" class="artist-picker-close" data-close-picker aria-label="Закрыть">${iconMarkup('close')}</button>
      </div>
      <form id="artist-picker-form" class="artist-picker-form">
        <div class="artist-picker-top">
          <div class="artist-picker-search">
            ${iconMarkup('search')}
            <input id="artist-picker-search" type="search" placeholder="Найти исполнителя…" autocomplete="off" maxlength="160" aria-label="Поиск исполнителя" />
          </div>
          <div class="chosen-artists" aria-label="Выбранные исполнители"></div>
        </div>
        <div class="artist-picker-body" id="artist-picker-scroll">
          <div class="artist-picker-grid"></div>
          <p class="artist-picker-status" role="status"></p>
          <button class="artist-load-more" type="button" hidden>Загрузить ещё</button>
          <div class="artist-picker-sentinel" aria-hidden="true"></div>
        </div>
        <div class="artist-picker-footer">
          <span class="artist-picker-count" data-count></span>
          <div class="artist-picker-footer-actions">
            <button type="button" class="artist-picker-cancel" data-close-picker>Отмена</button>
            <button class="artist-picker-save" type="submit">${iconMarkup('check')}<span>Сохранить</span></button>
          </div>
        </div>
      </form>
    `;

    for (const closeBtn of shell.querySelectorAll('[data-close-picker]')) {
      closeBtn.addEventListener('click', () => dialog.close());
    }

    const form = shell.querySelector('#artist-picker-form');
    const input = form.querySelector('#artist-picker-search');
    const scrollBody = form.querySelector('#artist-picker-scroll');
    const grid = form.querySelector('.artist-picker-grid');
    const status = form.querySelector('.artist-picker-status');
    const more = form.querySelector('.artist-load-more');
    const sentinel = form.querySelector('.artist-picker-sentinel');

    function choiceMarkup(artist) {
      const pic = artist.picture_url ? artworkSize(artist.picture_url, 180) : '';
      const chosen = selected.has(artist.id);
      return `<button type="button" class="artist-choice${chosen ? ' selected' : ''}" data-artist-id="${artist.id}" aria-pressed="${chosen}" title="${esc(artist.name)}">
        <span class="artist-choice-image">
          ${pic ? `<img src="${esc(pic)}" alt="" loading="lazy" referrerpolicy="no-referrer" />` : iconMarkup('circle-user-round')}
          <span class="artist-choice-check">${iconMarkup('check')}</span>
        </span>
        <strong class="artist-choice-name">${esc(artist.name)}</strong>
      </button>`;
    }

    function renderSelection() {
      form.querySelector('[data-count]').textContent = `Выбрано ${selected.size} из 50`;
      const chips = form.querySelector('.chosen-artists');
      chips.innerHTML = [...selected.values()]
        .map(
          (a) =>
            `<button type="button" class="chosen-artist-chip" data-artist-id="${a.id}" aria-label="Убрать ${esc(a.name)}"><span>${esc(a.name)}</span>${iconMarkup('close')}</button>`,
        )
        .join('');
      for (const btn of grid.querySelectorAll('[data-artist-id]')) {
        const chosen = selected.has(Number(btn.dataset.artistId));
        btn.classList.toggle('selected', chosen);
        btn.setAttribute('aria-pressed', String(chosen));
      }
    }

    function insertNeighbors(anchor, artists) {
      const tiles = new Map(
        [...grid.querySelectorAll('.artist-choice')].map((tile) => [
          Number(tile.dataset.artistId),
          tile,
        ]),
      );
      const moving = new Map();
      const motion = allowMotion();
      if (motion) {
        const vp = scrollBody.getBoundingClientRect();
        for (const tile of tiles.values()) {
          const rect = tile.getBoundingClientRect();
          if (rect.bottom >= vp.top && rect.top <= vp.bottom) moving.set(tile, rect);
        }
      }
      const anchorTop = anchor.getBoundingClientRect().top;
      const neighbors = [];
      for (const raw of artists) {
        const artist = {
          id: Number(raw.id),
          name: raw.name || '',
          picture_url: raw.picture_url || '',
        };
        if (!artist.id || !artist.name) continue;
        known.set(artist.id, artist);
        const existing = tiles.get(artist.id);
        if (
          artist.id === Number(anchor.dataset.artistId) ||
          existing?.dataset.suggested ||
          expanded.has(artist.id) ||
          relatedRequests.has(artist.id)
        ) {
          continue;
        }
        const tpl = document.createElement('template');
        if (!existing) tpl.innerHTML = choiceMarkup(artist);
        const tile = existing || tpl.content.firstElementChild;
        tile.dataset.suggested = '1';
        tiles.set(artist.id, tile);
        neighbors.push(tile);
        if (neighbors.length >= 6) break;
      }
      if (!neighbors.length) return;
      const split = Math.floor(neighbors.length / 2);
      anchor.before(...neighbors.slice(0, split));
      anchor.after(...neighbors.slice(split));
      scrollBody.scrollTop += anchor.getBoundingClientRect().top - anchorTop;

      if (!motion) return;
      for (const [tile, before] of moving) {
        tile.getAnimations().forEach((a) => a.cancel());
        const after = tile.getBoundingClientRect();
        if (before.left !== after.left || before.top !== after.top) {
          tile.animate(
            [
              { translate: `${before.left - after.left}px ${before.top - after.top}px` },
              { translate: '0 0' },
            ],
            { duration: 300, easing: 'cubic-bezier(.2,.8,.2,1)' },
          );
        }
      }
      neighbors.forEach((tile, idx) => {
        if (moving.has(tile)) return;
        tile.animate(
          [
            { opacity: 0, scale: 0.84 },
            { opacity: 1, scale: 1 },
          ],
          {
            duration: 240,
            delay: Math.abs(idx - split) * 24,
            fill: 'backwards',
            easing: 'ease-out',
          },
        );
      });
    }

    async function showNeighbors(artist, anchor) {
      if (expanded.has(artist.id) || relatedRequests.has(artist.id)) return;
      const cached = relatedCache.get(artist.id);
      if (cached) {
        expanded.add(artist.id);
        insertNeighbors(anchor, cached);
        return;
      }
      const controller = new AbortController();
      relatedRequests.set(artist.id, controller);
      anchor.setAttribute('aria-busy', 'true');
      try {
        const data = await api(`/api/catalog/artist/${encodeURIComponent(artist.id)}/related`, {
          signal: controller.signal,
        });
        if (!active() || controller.signal.aborted) return;
        const list = data?.artists || [];
        relatedCache.set(artist.id, list);
        expanded.add(artist.id);
        insertNeighbors(anchor, list);
      } catch {
        /* Silently skip neighbor expansion on network error */
      } finally {
        if (relatedRequests.get(artist.id) === controller) relatedRequests.delete(artist.id);
        anchor.removeAttribute('aria-busy');
      }
    }

    async function loadPage() {
      if (!active() || pageRequest || nextIndex === null) return;
      const idx = nextIndex;
      const controller = new AbortController();
      pageRequest = controller;
      observer.unobserve(sentinel);
      more.disabled = true;
      status.textContent = 'Загружаем исполнителей…';

      try {
        let artists = [];
        let next = null;
        if (query) {
          const data = await api(
            `/api/catalog/search?q=${encodeURIComponent(query)}&type=artists&record=0`,
            { signal: controller.signal },
          );
          artists = data?.artists || [];
          next = null;
        } else {
          const data = await api(`/api/catalog/artist-suggestions?index=${idx}`, {
            signal: controller.signal,
          });
          artists = data?.artists || [];
          next = data?.next_index ?? null;
        }
        if (!active() || controller.signal.aborted) return;

        const seen = new Set(
          [...grid.querySelectorAll('[data-artist-id]')].map((el) => Number(el.dataset.artistId)),
        );
        const seenNames = new Set(
          [...grid.querySelectorAll('.artist-choice-name')].map((el) =>
            el.textContent.trim().toLowerCase(),
          ),
        );
        const fresh = [];
        for (const raw of artists) {
          const a = {
            id: Number(raw.id),
            name: String(raw.name || '').trim(),
            picture_url: raw.picture_url || '',
          };
          const nameKey = a.name.toLowerCase();
          if (a.id > 0 && a.name && !seen.has(a.id) && !seenNames.has(nameKey)) {
            seen.add(a.id);
            seenNames.add(nameKey);
            known.set(a.id, a);
            fresh.push(a);
          }
        }
        grid.insertAdjacentHTML('beforeend', fresh.map(choiceMarkup).join(''));
        nextIndex = next;
        status.textContent = grid.childElementCount
          ? ''
          : query
            ? 'Ничего не найдено.'
            : 'Найдите исполнителя по имени.';
        more.hidden = nextIndex === null;
        if (nextIndex !== null) observer.observe(sentinel);
      } catch (err) {
        if (!active() || controller.signal.aborted) return;
        status.textContent = err?.message || 'Не удалось загрузить исполнителей.';
        more.hidden = false;
      } finally {
        if (pageRequest === controller) {
          pageRequest = null;
          more.disabled = false;
        }
      }
    }

    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) void loadPage();
      },
      { root: scrollBody, rootMargin: '0px 0px 140px' },
    );

    more.addEventListener('click', () => void loadPage());
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') e.preventDefault();
    });
    input.addEventListener('input', () => {
      clearTimeout(timer);
      observer.unobserve(sentinel);
      pageRequest?.abort();
      pageRequest = null;
      query = input.value.trim();
      for (const c of relatedRequests.values()) c.abort();
      relatedRequests.clear();
      expanded.clear();
      nextIndex = 0;
      grid.replaceChildren();
      scrollBody.scrollTop = 0;
      more.hidden = true;
      status.textContent = 'Загружаем исполнителей…';
      timer = window.setTimeout(() => void loadPage(), query ? 280 : 0);
    });

    form.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-artist-id]');
      if (!btn || saving) return;
      const id = Number(btn.dataset.artistId);
      const artist = known.get(id);
      if (!artist) return;
      if (selected.has(id)) {
        selected.delete(id);
      } else if (selected.size < 50) {
        selected.set(id, artist);
      } else {
        onToast?.('Можно выбрать до 50 исполнителей');
        return;
      }
      grid.addEventListener(
        'error',
        (e) => {
          const img = e.target;
          if (!(img instanceof HTMLImageElement)) return;
          const holder = img.closest('.artist-choice-image');
          if (!holder) return;
          img.insertAdjacentHTML('beforebegin', iconMarkup('circle-user-round'));
          img.remove();
        },
        true,
      );

      renderSelection();
      if (selected.has(id) && grid.contains(btn)) {
        void showNeighbors(artist, btn);
      }
    });

    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      if (saving) return;
      saving = true;
      const submitBtn = form.querySelector('.artist-picker-save');
      submitBtn.disabled = true;
      submitBtn.querySelector('span').textContent = 'Сохраняем…';
      try {
        const res = await api('/api/music/taste-artists', {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ artists: [...selected.values()] }),
        });
        if (active()) dialog.close();
        await onSaved?.(res?.artists || [...selected.values()]);
        onToast?.('Любимые исполнители сохранены — рекомендации обновятся');
      } catch (err) {
        onToast?.(err?.message || 'Не удалось сохранить выбор');
      } finally {
        saving = false;
        if (form.isConnected) {
          submitBtn.disabled = false;
          submitBtn.querySelector('span').textContent = 'Сохранить';
        }
      }
    });

    const onClose = () => {
      clearTimeout(timer);
      pageRequest?.abort();
      for (const c of relatedRequests.values()) c.abort();
      observer.disconnect();
      dialog.removeEventListener('close', onClose);
    };
    dialog.addEventListener('close', onClose);

    grid.addEventListener(
      'error',
      (e) => {
        const img = e.target;
        if (!(img instanceof HTMLImageElement)) return;
        const holder = img.closest('.artist-choice-image');
        if (!holder) return;
        img.insertAdjacentHTML('beforebegin', iconMarkup('circle-user-round'));
        img.remove();
      },
      true,
    );

    renderSelection();
    input.focus();
    void loadPage();
  } catch (err) {
    if (active()) {
      const st = dialog.querySelector('.artist-picker-status');
      if (st) st.textContent = err?.message || 'Не удалось открыть список исполнителей';
    }
  }
}
