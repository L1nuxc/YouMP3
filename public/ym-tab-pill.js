import { interfaceMotion, springFrames } from './ym-springs.js';

const lead = springFrames(620, 40, 500);
const trail = springFrames(170, 19, 500);
const sidebarHighlight = springFrames(380, 28, 420);
const running = new WeakMap();

export function syncTabPill(group, animate = false) {
  if (!group) return;
  const selected = group.querySelector(
    ':scope > [aria-pressed="true"], :scope > [aria-current="page"], :scope > .active, :scope > .selected',
  );
  let pill = group.querySelector(':scope > .tab-pill');
  if (!selected) {
    if (pill) pill.hidden = true;
    return;
  }
  if (!group.offsetWidth) return;
  if (!pill) {
    pill = document.createElement('span');
    pill.className = 'tab-pill';
    pill.setAttribute('aria-hidden', 'true');
    group.prepend(pill);
  }
  pill.hidden = false;

  const styles = getComputedStyle(pill);
  const vertical = group.classList.contains('desktop-navigation');
  const start = vertical ? 'top' : 'left';
  const size = vertical ? 'height' : 'width';
  const target = vertical ? selected.offsetTop : selected.offsetLeft;
  const length = vertical ? selected.offsetHeight : selected.offsetWidth;
  const from = parseFloat(styles[start]) || 0;
  const oldLength = parseFloat(pill.style[size]) ? parseFloat(styles[size]) || 0 : 0;
  running.get(group)?.cancel();
  pill.style[start] = `${target}px`;
  pill.style[size] = `${length}px`;

  if (!vertical && group.scrollWidth > group.clientWidth) {
    selected.scrollIntoView({
      inline: 'nearest',
      block: 'nearest',
      behavior: interfaceMotion() ? 'smooth' : 'instant',
    });
  }

  if (
    !animate ||
    !oldLength ||
    !interfaceMotion() ||
    (Math.abs(from - target) < 0.5 && Math.abs(oldLength - length) < 0.5)
  ) {
    return;
  }

  if (vertical) {
    running.set(
      group,
      pill.animate(
        sidebarHighlight.map((p) => ({ top: `${from + (target - from) * p}px` })),
        420,
      ),
    );
    return;
  }

  const starts = target >= from ? trail : lead;
  const ends = target >= from ? lead : trail;
  const animation = pill.animate(
    starts.map((progress, i) => {
      const first = from + (target - from) * progress;
      const last = from + oldLength + (target + length - from - oldLength) * ends[i];
      // Keep the stretch local even when jumping several pills at once.
      const stretch = Math.min(1, (Math.max(length, oldLength) + 36) / Math.max(1, last - first));
      const width = (last - first) * stretch;
      const offset = target >= from ? last - width : first;
      return {
        [start]: `${offset}px`,
        [size]: `${Math.max(0, width)}px`,
      };
    }),
    { duration: 500 },
  );
  running.set(group, animation);
}

export function selectPillButton(group, attribute, value) {
  if (!group) return;
  const str = String(value);
  group.querySelectorAll(':scope > button').forEach((button) => {
    const active = button.getAttribute(attribute) === str;
    button.classList.toggle('selected', active);
    button.classList.toggle('active', active);
    button.setAttribute('aria-pressed', String(active));
  });
  syncTabPill(group, true);
}

let mounted = false;
export function mountPillGroups() {
  const layout = () =>
    document.querySelectorAll('.tab-pill-group').forEach((group) => syncTabPill(group));
  if (mounted) {
    layout();
    return;
  }
  mounted = true;
  window.addEventListener('resize', layout);
  void document.fonts?.ready?.then(layout);
  document.addEventListener(
    'keydown',
    (event) => {
      const button =
        event.target instanceof Element ? event.target.closest('.tab-pill-group > button') : null;
      if (
        !button ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        !['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)
      ) {
        return;
      }
      const options = Array.from(
        button.parentElement.querySelectorAll(':scope > button:not(:disabled)'),
      );
      const index = options.indexOf(button);
      const next =
        event.key === 'Home'
          ? options[0]
          : event.key === 'End'
            ? options.at(-1)
            : options[
                (index + (event.key === 'ArrowRight' ? 1 : -1) + options.length) % options.length
              ];
      if (!next) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      next.focus();
      next.click();
    },
    true,
  );
  layout();
}
