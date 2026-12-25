// Compositor-only FLIP motion engine for YouMP3 Studio (zero layout thrashing).
const reducedMotion = () =>
  window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;

const SPRING_VISCOUS =
  'linear(0, 0.006, 0.025 2.8%, 0.101 6.1%, 0.539 18.9%, 0.721 25.3%, 0.849 31.5%, 0.937 38.1%, 0.968 41.8%, 0.991 45.7%, 1.006 50.1%, 1.015 55%, 1.017 63.9%, 1.001 85.6%, 1)';

function animateLiquidBox(pill, from, to, axis = 'y') {
  if (!pill || !to || to.width === 0 || to.height === 0) return;
  pill.style.opacity = '1';
  pill.style.transform = `translate3d(${to.x}px, ${to.y}px, 0)`;
  if (axis === 'xy') {
    pill.style.width = `${to.width}px`;
    pill.style.height = `${to.height}px`;
  } else if (axis === 'x') {
    pill.style.width = `${to.width}px`;
  } else {
    pill.style.height = `${to.height}px`;
  }

  if (!from || reducedMotion() || !pill.animate) return;
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const dist = Math.hypot(dx, dy);
  if (
    dist < 0.5 &&
    Math.abs(to.width - from.width) < 0.5 &&
    Math.abs(to.height - from.height) < 0.5
  ) {
    return;
  }

  // Pure transform FLIP (compositor-only, no width/height animation frames).
  const startScaleX = (axis === 'x' || axis === 'xy') && to.width > 0 ? from.width / to.width : 1;
  const startScaleY =
    (axis === 'y' || axis === 'xy') && to.height > 0 ? from.height / to.height : 1;
  const stretch = Math.min(0.14, dist / 300);
  const midX = from.x + dx * 0.45;
  const midY = from.y + dy * 0.45;
  const horizontal = axis === 'x' || (axis === 'xy' && Math.abs(dx) >= Math.abs(dy));
  const midScaleX = horizontal ? ((startScaleX + 1) / 2) * (1 + stretch) : 1 - stretch * 0.16;
  const midScaleY = horizontal ? 1 - stretch * 0.14 : ((startScaleY + 1) / 2) * (1 + stretch);

  const frames = [
    {
      transform: `translate3d(${from.x}px, ${from.y}px, 0) scale(${startScaleX.toFixed(4)}, ${startScaleY.toFixed(4)})`,
    },
    {
      transform: `translate3d(${midX.toFixed(1)}px, ${midY.toFixed(1)}px, 0) scale(${midScaleX.toFixed(4)}, ${midScaleY.toFixed(4)})`,
      offset: 0.35,
    },
    {
      transform: `translate3d(${to.x}px, ${to.y}px, 0) scale(1, 1)`,
    },
  ];

  for (const a of pill.getAnimations()) a.cancel();
  pill.animate(frames, {
    duration: 320,
    easing: SPRING_VISCOUS,
    fill: 'none',
  });
}

function measureRelative(container, el) {
  if (!container || !el || !container.getClientRects().length) return null;
  const cr = container.getBoundingClientRect();
  const er = el.getBoundingClientRect();
  if (!er.width || !er.height) return null;
  return {
    x: er.left - cr.left - container.clientLeft + container.scrollLeft,
    y: er.top - cr.top - container.clientTop + container.scrollTop,
    width: er.width,
    height: er.height,
  };
}

function createLiquidTracker(container, activeSelector, pillClass, axis, hostClass) {
  if (!container) return { measure: () => null, apply: () => {}, schedule: () => {} };
  const pill = document.createElement('span');
  pill.className = pillClass;
  pill.setAttribute('aria-hidden', 'true');
  container.prepend(pill);
  container.classList.add(hostClass);

  let lastRect = null;
  let rafId = 0;
  let pendingInstant = true;

  const measure = () => {
    if (!container.getClientRects().length) return { hidden: true };
    const active = container.querySelector(activeSelector);
    if (!active) return { missing: true };
    const next = measureRelative(container, active);
    if (!next) return { hidden: true };
    const target =
      axis === 'xy'
        ? next
        : axis === 'x'
          ? { x: next.x, y: 0, width: next.width, height: next.height }
          : { x: 0, y: next.y, width: next.width, height: next.height };
    return { target };
  };

  const apply = (measured, instant = false) => {
    if (!pill.isConnected) container.prepend(pill);
    if (!measured || measured.hidden) return;
    if (measured.missing) {
      if (pill.style.opacity !== '0') pill.style.opacity = '0';
      return;
    }
    const { target } = measured;
    if (
      lastRect &&
      Math.abs(target.x - lastRect.x) < 0.5 &&
      Math.abs(target.y - lastRect.y) < 0.5 &&
      Math.abs(target.width - lastRect.width) < 0.5 &&
      Math.abs(target.height - lastRect.height) < 0.5 &&
      pill.style.opacity === '1'
    ) {
      return;
    }
    animateLiquidBox(pill, instant ? null : lastRect, target, axis);
    lastRect = target;
  };

  const schedule = (instant = false) => {
    if (!instant) pendingInstant = false;
    if (rafId) return;
    rafId = requestAnimationFrame(() => {
      const useInstant = pendingInstant;
      rafId = 0;
      pendingInstant = true;
      apply(measure(), useInstant);
    });
  };

  new ResizeObserver(() => schedule(true)).observe(container);
  new MutationObserver((records) => {
    for (const r of records) {
      if (r.target !== pill) {
        schedule(false);
        return;
      }
    }
  }).observe(container, {
    subtree: true,
    attributes: true,
    attributeFilter: ['class'],
    childList: true,
  });

  schedule(true);
  return { measure, apply, schedule };
}

export function installLiquidMotion() {
  const sidebar = document.querySelector('.sidebar');
  const trackers = [
    {
      tracker: createLiquidTracker(
        sidebar,
        'button[data-page].active',
        'liquid-nav-pill',
        'y',
        'has-liquid-pill',
      ),
      animateOnPage: true,
    },
    {
      tracker: createLiquidTracker(
        document.querySelector('.source-tabs'),
        'button.active',
        'liquid-tab-bar',
        'x',
        'has-liquid-bar',
      ),
      animateOnPage: false,
    },
    {
      tracker: createLiquidTracker(
        document.querySelector('.discovery-tabs'),
        'button.active',
        'liquid-tab-bar',
        'x',
        'has-liquid-bar',
      ),
      animateOnPage: false,
    },
    {
      tracker: createLiquidTracker(
        document.querySelector('#formats'),
        'button.active',
        'liquid-chip-pill',
        'xy',
        'has-liquid-chip',
      ),
      animateOnPage: false,
    },
    {
      tracker: createLiquidTracker(
        document.querySelector('#library-sources'),
        ':scope > button.active',
        'liquid-chip-pill',
        'xy',
        'has-liquid-chip',
      ),
      animateOnPage: false,
    },
  ];

  // Batched read-then-write sync on page/service switch (zero layout thrashing).
  let syncRaf = 0;
  const syncAll = () => {
    if (syncRaf) return;
    syncRaf = requestAnimationFrame(() => {
      syncRaf = 0;
      const measurements = trackers.map(({ tracker }) => tracker.measure());
      trackers.forEach(({ tracker, animateOnPage }, i) =>
        tracker.apply(measurements[i], !animateOnPage),
      );
    });
  };

  new MutationObserver(syncAll).observe(document.body, {
    attributes: true,
    attributeFilter: ['data-page', 'data-service', 'data-mode'],
  });
  window.addEventListener('resize', syncAll);
  document.fonts?.ready?.then(syncAll);

  // Elastic pop burst on favorite toggle (replays reliably on every click)
  const fav = document.querySelector('#player-favorite');
  if (fav) {
    fav.addEventListener('animationend', () => fav.classList.remove('pop-burst'));
    fav.addEventListener('click', () => {
      if (fav.disabled || document.querySelector('#player')?.classList.contains('is-empty')) return;
      fav.classList.remove('pop-burst');
      void fav.offsetWidth;
      fav.classList.add('pop-burst');
    });
  }

  syncAll();
}
