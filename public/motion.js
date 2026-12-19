// Liquid, springy, and viscous FLIP motion engine for YouMP3 Studio.
const reducedMotion = () =>
  window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;

const SPRING_VISCOUS =
  'linear(0, 0.006, 0.025 2.8%, 0.101 6.1%, 0.539 18.9%, 0.721 25.3%, 0.849 31.5%, 0.937 38.1%, 0.968 41.8%, 0.991 45.7%, 1.006 50.1%, 1.015 55%, 1.017 63.9%, 1.001 85.6%, 1)';

function animateLiquidBox(pill, from, to, axis = 'y') {
  if (!pill || !to || to.width === 0 || to.height === 0) return;
  pill.style.opacity = '1';
  const applyEnd = () => {
    pill.style.transform = `translate3d(${to.x}px, ${to.y}px, 0)`;
    if (axis === 'x') pill.style.width = `${to.width}px`;
    else pill.style.height = `${to.height}px`;
  };
  if (!from || reducedMotion() || !pill.animate) {
    applyEnd();
    return;
  }
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const dist = Math.hypot(dx, dy);
  if (dist < 1 && Math.abs(to.width - from.width) < 1 && Math.abs(to.height - from.height) < 1) {
    applyEnd();
    return;
  }
  const stretch = Math.min(0.18, dist / 260);
  const midX = from.x + dx * 0.45;
  const midY = from.y + dy * 0.45;
  const midScale =
    axis === 'y'
      ? `scaleY(${(1 + stretch).toFixed(3)}) scaleX(${(1 - stretch * 0.35).toFixed(3)})`
      : `scaleX(${(1 + stretch).toFixed(3)}) scaleY(${(1 - stretch * 0.25).toFixed(3)})`;

  const frames =
    axis === 'y'
      ? [
          {
            transform: `translate3d(${from.x}px, ${from.y}px, 0) scaleY(1) scaleX(1)`,
            height: `${from.height}px`,
          },
          {
            transform: `translate3d(${midX}px, ${midY}px, 0) ${midScale}`,
            height: `${(from.height + to.height) / 2}px`,
            offset: 0.35,
          },
          {
            transform: `translate3d(${to.x}px, ${to.y}px, 0) scaleY(1) scaleX(1)`,
            height: `${to.height}px`,
          },
        ]
      : [
          {
            transform: `translate3d(${from.x}px, ${from.y}px, 0) scaleX(1) scaleY(1)`,
            width: `${from.width}px`,
          },
          {
            transform: `translate3d(${midX}px, ${midY}px, 0) ${midScale}`,
            width: `${(from.width + to.width) / 2}px`,
            offset: 0.35,
          },
          {
            transform: `translate3d(${to.x}px, ${to.y}px, 0) scaleX(1) scaleY(1)`,
            width: `${to.width}px`,
          },
        ];

  applyEnd();
  pill.getAnimations().forEach((a) => a.cancel());
  pill.animate(frames, {
    duration: 420,
    easing: SPRING_VISCOUS,
    fill: 'none',
  });
}

function measureRelative(container, el) {
  if (!container || !el) return null;
  const cr = container.getBoundingClientRect();
  const er = el.getBoundingClientRect();
  if (!er.width || !er.height) return null;
  return {
    x: er.left - cr.left,
    y: er.top - cr.top,
    width: er.width,
    height: er.height,
  };
}

function createLiquidTracker(container, activeSelector, pillClass, axis, hostClass) {
  if (!container) return () => {};
  const pill = document.createElement('span');
  pill.className = pillClass;
  pill.setAttribute('aria-hidden', 'true');
  container.prepend(pill);
  container.classList.add(hostClass);

  let lastRect = null;
  const update = (instant = false) => {
    const active = container.querySelector(activeSelector);
    if (!active) {
      pill.style.opacity = '0';
      return;
    }
    const next = measureRelative(container, active);
    if (!next) return;
    const target =
      axis === 'x'
        ? { x: next.x, y: 0, width: next.width, height: next.height }
        : { x: 0, y: next.y, width: next.width, height: next.height };
    animateLiquidBox(pill, instant ? null : lastRect, target, axis);
    lastRect = target;
  };

  container.addEventListener('click', () => requestAnimationFrame(() => update(false)));
  new ResizeObserver(() => update(true)).observe(container);
  new MutationObserver(() => requestAnimationFrame(() => update(false))).observe(container, {
    subtree: true,
    attributes: true,
    attributeFilter: ['class'],
    childList: true,
  });

  requestAnimationFrame(() => update(true));
  return update;
}

function applyStagger(root) {
  if (!root) return;
  const groups = [
    '#jobs .track-tile',
    '#discover-results .search-card',
    '#recent .recent-item',
    '.settings-card > section',
  ];
  for (const sel of groups) {
    const items = root.querySelectorAll(sel);
    items.forEach((el, i) => {
      el.style.setProperty('--stagger-i', String(Math.min(i, 14)));
    });
  }
}

export function installLiquidMotion() {
  const sidebar = document.querySelector('.sidebar');
  const syncSidebar = createLiquidTracker(
    sidebar,
    'button[data-page].active',
    'liquid-nav-pill',
    'y',
    'has-liquid-pill',
  );

  const syncSourceTabs = createLiquidTracker(
    document.querySelector('.source-tabs'),
    'button.active',
    'liquid-tab-bar',
    'x',
    'has-liquid-bar',
  );

  const syncDiscoverTabs = createLiquidTracker(
    document.querySelector('.discovery-tabs'),
    'button.active',
    'liquid-tab-bar',
    'x',
    'has-liquid-bar',
  );

  const syncFormats = createLiquidTracker(
    document.querySelector('#formats'),
    'button.active',
    'liquid-chip-pill',
    'x',
    'has-liquid-chip',
  );

  const syncFilters = createLiquidTracker(
    document.querySelector('#library-sources'),
    ':scope > button.active',
    'liquid-chip-pill',
    'x',
    'has-liquid-chip',
  );

  const syncAll = () => {
    syncSidebar(false);
    syncSourceTabs(true);
    syncDiscoverTabs(true);
    syncFormats(true);
    syncFilters(true);
    applyStagger(document);
  };

  // Re-sync liquid indicators when page switches
  new MutationObserver(() => requestAnimationFrame(syncAll)).observe(document.body, {
    attributes: true,
    attributeFilter: ['data-page', 'data-service'],
  });

  // Apply stagger whenever lists re-render
  const workspace = document.querySelector('#workspace');
  if (workspace) {
    new MutationObserver(() => applyStagger(workspace)).observe(workspace, {
      childList: true,
      subtree: true,
    });
  }

  // Elastic pop burst on favorite toggle
  const fav = document.querySelector('#player-favorite');
  if (fav) {
    fav.addEventListener('click', () => {
      fav.classList.remove('pop-burst');
      void fav.offsetWidth;
      fav.classList.add('pop-burst');
    });
  }

  // Re-sync on window resize
  window.addEventListener('resize', () => {
    syncSidebar(true);
    syncSourceTabs(true);
    syncDiscoverTabs(true);
    syncFormats(true);
    syncFilters(true);
  });

  requestAnimationFrame(syncAll);
}
