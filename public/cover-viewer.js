import { iconMarkup } from './icons.js';

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

export function safeCoverUrl(url) {
  if (!url || typeof url !== 'string') return '';
  const trimmed = url.trim();
  if (!trimmed) return '';
  if (/^\/(?!\/)/.test(trimmed)) return trimmed;
  if (/^data:image\/(jpeg|png|webp|gif);base64,[a-zA-Z0-9+/=]+$/.test(trimmed)) {
    return trimmed;
  }
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:' ? parsed.href : '';
  } catch {
    return '';
  }
}

/**
 * Upgrade known music CDN artwork URLs to the highest available resolution
 * while preserving aspect ratio (no forced square crop on rectangular images).
 * Local paths and unknown hosts are preserved untouched.
 */
export function resolveHighResCover(url) {
  const clean = safeCoverUrl(url);
  if (!clean || clean.startsWith('/') || clean.startsWith('data:')) return clean;

  // Yandex Music: avatars.yandex.net/get-music-content/.../200x200 -> 1000x1000
  if (/^https?:\/\/avatars\.yandex\.net\//i.test(clean)) {
    if (clean.includes('%%')) return clean.replace(/%%/g, '1000x1000');
    return clean.replace(/\/(?:\d+x\d+|m\d+x\d+|orig)(\?.*)?$/i, '/1000x1000$1');
  }

  // Deezer CDN: 56x56 / 250x250 / 500x500 -> 1000x1000
  if (/^https:\/\/cdn-images\.dzcdn\.net\/images\/(?:artist|cover|playlist)\/[a-f0-9]{32}\//i.test(clean)) {
    return clean.replace(
      /\/(?:56x56|250x250|500x500)(-000000-80-0-0\.jpg)$/i,
      '/1000x1000$1',
    );
  }

  // Apple Music / iTunes (mzstatic.com): 100x100bb.jpg / 600x600bb.jpg -> 1200x1200bb.jpg
  if (/^https?:\/\/[^/]*\.mzstatic\.com\//i.test(clean)) {
    return clean.replace(/\/\d+x\d+(bb\.[a-z0-9]+)(\?.*)?$/i, '/1200x1200$1$2');
  }

  // Google / YouTube Music (lh3.googleusercontent.com, yt3.ggpht.com, yt3.googleusercontent.com):
  // Use =s1200 to request up to 1200px on longest side without cropping aspect ratio.
  if (/^https?:\/\/(?:lh\d+\.googleusercontent\.com|yt\d+\.(?:ggpht\.com|googleusercontent\.com))\//i.test(clean)) {
    if (/=(?:w\d+-h\d+|s\d+)[^?#]*/i.test(clean)) {
      return clean.replace(/=(?:w\d+-h\d+|s\d+)[^?#]*/i, '=s1200');
    }
    return clean;
  }

  // YouTube thumbnails (i.ytimg.com / img.youtube.com): upgrade to maxresdefault
  if (/^https?:\/\/(?:i\d*\.ytimg\.com|img\.youtube\.com)\/vi(?:_webp)?\/[^/]+\//i.test(clean)) {
    return clean.replace(
      /\/(?:default|mqdefault|hqdefault|sddefault)\.(jpg|webp)(\?.*)?$/i,
      '/maxresdefault.$1$2',
    );
  }

  // SoundCloud (i1.sndcdn.com): upgrade small thumbs to t500x500
  if (/^https?:\/\/i\d*\.sndcdn\.com\//i.test(clean)) {
    return clean.replace(
      /-(?:large|badge|small|tiny|mini|t\d+x\d+|crop)\.(jpg|png|webp)(\?.*)?$/i,
      '-t500x500.$1$2',
    );
  }

  return clean;
}

/**
 * Build a deduplicated fallback URL chain from highest resolution down to the original preview.
 */
export function buildCoverFallbackChain(url, previewSrc = '') {
  const clean = safeCoverUrl(url);
  const preview = safeCoverUrl(previewSrc);
  const chain = [];
  const push = (u) => {
    if (u && !chain.includes(u)) chain.push(u);
  };

  if (clean) {
    const hi = resolveHighResCover(clean);
    push(hi);

    // YouTube maxresdefault may 404 on older/rare videos: fall back through sddefault -> hqdefault
    if (/^https?:\/\/(?:i\d*\.ytimg\.com|img\.youtube\.com)\/vi(?:_webp)?\/[^/]+\/maxresdefault\./i.test(hi)) {
      push(hi.replace(/\/maxresdefault\./i, '/sddefault.'));
      push(hi.replace(/\/maxresdefault\./i, '/hqdefault.'));
    }

    // Yandex 1000x1000 fallback to 400x400 if an old asset lacks 1000x1000
    if (/^https?:\/\/avatars\.yandex\.net\/.+\/1000x1000(\?.*)?$/i.test(hi)) {
      push(hi.replace(/\/1000x1000(\?.*)?$/i, '/400x400$1'));
    }

    push(clean);
  }
  push(preview);
  return chain;
}

let viewerDialog = null;
let previousFocus = null;
let activeLoadToken = 0;
let globalListenersBound = false;

export function isCoverViewerOpen() {
  return Boolean(viewerDialog && viewerDialog.open);
}

export function closeCoverViewer(restoreFocus = true) {
  if (!viewerDialog || !viewerDialog.open) return;
  activeLoadToken++;
  const target = restoreFocus ? previousFocus : null;
  previousFocus = null;
  viewerDialog.close();
  viewerDialog.innerHTML = '';
  if (target && target.isConnected && typeof target.focus === 'function') {
    try {
      target.focus({ preventScroll: true });
    } catch {}
  }
}

function ensureViewerDialog() {
  if (!globalListenersBound && typeof window !== 'undefined') {
    globalListenersBound = true;
    window.addEventListener('yoump3-profile-changing', () => closeCoverViewer(false));
    window.addEventListener(
      'keydown',
      (event) => {
        if (event.key === 'Escape' && isCoverViewerOpen()) {
          event.preventDefault();
          event.stopImmediatePropagation();
          closeCoverViewer(true);
        }
      },
      true,
    );
  }
  if (viewerDialog && viewerDialog.isConnected) return viewerDialog;
  viewerDialog = document.createElement('dialog');
  viewerDialog.id = 'yoump3-cover-viewer';
  viewerDialog.className = 'cover-viewer-dialog';
  viewerDialog.setAttribute('aria-label', 'Просмотр обложки');

  viewerDialog.addEventListener('cancel', (event) => {
    event.preventDefault();
    closeCoverViewer(true);
  });

  let pointerDownOnBackdrop = false;
  viewerDialog.addEventListener('pointerdown', (event) => {
    pointerDownOnBackdrop =
      event.target === viewerDialog || event.target.classList?.contains('cover-viewer-stage');
  });
  viewerDialog.addEventListener('click', (event) => {
    const el = event.target instanceof Element ? event.target : null;
    if (el?.closest('[data-cover-close]')) {
      event.stopPropagation();
      closeCoverViewer(true);
      return;
    }
    if (
      pointerDownOnBackdrop &&
      (event.target === viewerDialog || el?.classList.contains('cover-viewer-stage'))
    ) {
      event.stopPropagation();
      closeCoverViewer(true);
    }
    pointerDownOnBackdrop = false;
  });

  document.body.append(viewerDialog);
  return viewerDialog;
}

function loadImageWithChain(urls, token, { onLoaded, onFailed }) {
  let idx = 0;
  const attempt = () => {
    if (token !== activeLoadToken) return;
    if (idx >= urls.length) {
      onFailed();
      return;
    }
    const candidate = urls[idx++];
    const img = new Image();
    img.referrerPolicy = 'no-referrer';
    img.decoding = 'async';
    img.onload = () => {
      if (token !== activeLoadToken) return;
      // Reject YouTube 120x90 grey placeholder returned for missing maxresdefault
      if (
        /maxresdefault\./i.test(candidate) &&
        img.naturalWidth <= 120 &&
        img.naturalHeight <= 90 &&
        idx < urls.length
      ) {
        attempt();
        return;
      }
      if (img.naturalWidth > 0 && img.naturalHeight > 0) {
        onLoaded(candidate, img.naturalWidth, img.naturalHeight);
      } else {
        attempt();
      }
    };
    img.onerror = () => {
      if (token !== activeLoadToken) return;
      attempt();
    };
    img.src = candidate;
  };
  attempt();
}

/**
 * Open the shared fullscreen cover/image viewer.
 * Never alters playback, timeline, scroll position, or active page.
 *
 * @param {object} opts
 * @param {string} [opts.src] - Primary cover/image URL
 * @param {string} [opts.previewSrc] - Already-loaded thumbnail shown immediately while HD loads
 * @param {string[]} [opts.collage] - Optional 4-image array for playlist 2x2 collage
 * @param {string} [opts.title] - Caption title (track, album, playlist, artist)
 * @param {string} [opts.subtitle] - Caption subtitle (artist, kind, source)
 * @param {HTMLElement} [opts.triggerEl] - Element to restore focus to on close
 */
export function openCoverViewer({
  src = '',
  previewSrc = '',
  collage = [],
  title = '',
  subtitle = '',
  triggerEl = null,
} = {}) {
  const collageList = Array.isArray(collage)
    ? collage.map((u) => safeCoverUrl(u)).filter(Boolean).slice(0, 4)
    : [];
  const isCollage = !safeCoverUrl(src) && collageList.length >= 4;
  const primaryChain = isCollage ? [] : buildCoverFallbackChain(src || collageList[0] || '', previewSrc);

  if (!isCollage && !primaryChain.length) {
    return false;
  }

  const dialog = ensureViewerDialog();
  // Always re-append to body so top-layer stacking sits above any already-open modal (e.g. #ym-full-player).
  if (dialog.open) dialog.close();
  document.body.append(dialog);

  previousFocus =
    triggerEl && triggerEl.isConnected
      ? triggerEl
      : document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;

  const captionTitle = String(title || '').trim();
  const captionSub = String(subtitle || '').trim();

  dialog.innerHTML = `
    <div class="cover-viewer-stage">
      <button type="button" class="cover-viewer-close" data-cover-close aria-label="Закрыть просмотр обложки" title="Закрыть (Esc)">${iconMarkup('x')}</button>
      <div class="cover-viewer-media-wrap">
        <div class="cover-viewer-loader" data-cover-loader aria-label="Загрузка обложки">
          <span class="cover-viewer-spinner" aria-hidden="true"></span>
        </div>
        <div class="cover-viewer-canvas" data-cover-canvas></div>
        <div class="cover-viewer-error" data-cover-error hidden>
          ${iconMarkup(typeof navigator !== 'undefined' && !navigator.onLine ? 'wifi-off' : 'disc-3')}
          <strong>${typeof navigator !== 'undefined' && !navigator.onLine ? 'Нет подключения к сети' : 'Не удалось загрузить обложку'}</strong>
          <p>${typeof navigator !== 'undefined' && !navigator.onLine ? 'Изображение недоступно офлайн.' : 'Источник не вернул картинку. Попробуйте повторить.'}</p>
          <button type="button" class="music-btn-secondary" data-cover-retry>Повторить</button>
        </div>
      </div>
      ${
        captionTitle || captionSub
          ? `<div class="cover-viewer-caption">
              ${captionTitle ? `<strong>${esc(captionTitle)}</strong>` : ''}
              ${captionSub ? `<span>${esc(captionSub)}</span>` : ''}
            </div>`
          : ''
      }
    </div>
  `;

  const loaderEl = dialog.querySelector('[data-cover-loader]');
  const canvasEl = dialog.querySelector('[data-cover-canvas]');
  const errorEl = dialog.querySelector('[data-cover-error]');
  const retryBtn = dialog.querySelector('[data-cover-retry]');
  const closeBtn = dialog.querySelector('[data-cover-close]');

  const startLoad = () => {
    const runToken = ++activeLoadToken;
    errorEl.hidden = true;
    loaderEl.hidden = false;
    canvasEl.innerHTML = '';

    if (isCollage) {
      const grid = document.createElement('div');
      grid.className = 'cover-viewer-collage';
      canvasEl.append(grid);

      let settled = 0;
      let loadedAny = false;
      const doneTile = (ok) => {
        if (runToken !== activeLoadToken) return;
        settled++;
        if (ok) loadedAny = true;
        if (settled >= collageList.length) {
          loaderEl.hidden = true;
          if (!loadedAny) {
            canvasEl.innerHTML = '';
            errorEl.hidden = false;
          }
        }
      };

      for (const tileSrc of collageList) {
        const slot = document.createElement('div');
        slot.className = 'cover-viewer-collage-tile';
        grid.append(slot);
        const chain = buildCoverFallbackChain(tileSrc);
        loadImageWithChain(chain, runToken, {
          onLoaded(resolvedUrl) {
            const img = document.createElement('img');
            img.src = resolvedUrl;
            img.alt = '';
            img.referrerPolicy = 'no-referrer';
            img.decoding = 'async';
            slot.replaceChildren(img);
            doneTile(true);
          },
          onFailed() {
            slot.innerHTML = `<span class="cover-viewer-tile-fallback">${iconMarkup('disc-3')}</span>`;
            doneTile(false);
          },
        });
      }
      return;
    }

    // Single image: if we have an already-available preview distinct from HD, show it softly while HD loads
    const safePreview = safeCoverUrl(previewSrc);
    let previewImg = null;
    if (safePreview && safePreview !== primaryChain[0]) {
      previewImg = document.createElement('img');
      previewImg.className = 'cover-viewer-img is-preview';
      previewImg.src = safePreview;
      previewImg.alt = captionTitle || 'Обложка';
      previewImg.referrerPolicy = 'no-referrer';
      previewImg.onerror = () => previewImg?.remove();
      canvasEl.append(previewImg);
    }

    loadImageWithChain(primaryChain, runToken, {
      onLoaded(resolvedUrl) {
        loaderEl.hidden = true;
        const img = document.createElement('img');
        img.className = 'cover-viewer-img';
        img.src = resolvedUrl;
        img.alt = captionTitle || 'Обложка';
        img.referrerPolicy = 'no-referrer';
        img.decoding = 'async';
        canvasEl.replaceChildren(img);
      },
      onFailed() {
        loaderEl.hidden = true;
        canvasEl.innerHTML = '';
        errorEl.hidden = false;
      },
    });
  };

  retryBtn?.addEventListener('click', (e) => {
    e.stopPropagation();
    startLoad();
  });

  dialog.showModal();
  closeBtn?.focus({ preventScroll: true });
  startLoad();
  return true;
}
