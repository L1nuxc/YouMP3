import { iconMarkup } from './icons.js';
import {
  animateDropdown,
  interfaceMotion,
  springFrames,
  springState,
  stepSpring,
  systemReducedMotion,
  unit,
} from './ym-springs.js';

const roll = springFrames(340, 26, 400);
const chevron = springFrames(300, 18, 500);
const press = springFrames(500, 18, 400);
const check = springFrames(260, 26, 400);
const leadingEdge = springFrames(620, 36, 400);
const trailingEdge = springFrames(200, 20, 400);

function esc(value) {
  return String(value ?? '').replace(
    /[&<>"']/g,
    (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c],
  );
}

let activeClose = null;

export function closeActiveSpringSelect() {
  activeClose?.(false, true);
}

export function mountNativeSpringSelect(select, cleanLabelText) {
  if (!select || select.dataset.enhanced === 'true') return;
  select.dataset.enhanced = 'true';

  const wrap = document.createElement('span');
  wrap.className = 'custom-select';
  const trigger = document.createElement('button');
  trigger.type = 'button';
  trigger.className = 'select-trigger spring-select';
  trigger.setAttribute('role', 'combobox');
  trigger.setAttribute('aria-haspopup', 'listbox');
  trigger.setAttribute('aria-expanded', 'false');

  const labelBox = document.createElement('span');
  labelBox.className = 'spring-select-label';
  const valueSpan = document.createElement('span');
  valueSpan.className = 'spring-select-value';
  labelBox.append(valueSpan);
  trigger.append(labelBox);
  trigger.insertAdjacentHTML('beforeend', iconMarkup('chevron-down'));

  select.before(wrap);
  wrap.append(select, trigger);
  select.hidden = true;
  select.tabIndex = -1;

  const arrow = trigger.querySelector('svg');
  let listeners;
  let panel = null;
  let panelAnimation;
  let indicatorAnimation;
  let highlightAnimation;
  let triggerAnimation;
  let valueAnimations = [];
  let activeRow;
  let lastLabelText = '';

  const getLabel = () =>
    select.getAttribute('aria-label') ||
    (typeof cleanLabelText === 'function' ? cleanLabelText(select) : '') ||
    select.id ||
    'Выбор';

  function sync(animateRoll = false) {
    const nextText = select.selectedOptions[0]?.textContent || 'Выбрать';
    const prevText = lastLabelText;
    lastLabelText = nextText;
    valueSpan.textContent = nextText;
    trigger.disabled = select.disabled;
    trigger.setAttribute('aria-label', `${getLabel()}: ${nextText}`);

    if (animateRoll && prevText && prevText !== nextText && interfaceMotion()) {
      valueAnimations.forEach((a) => a.cancel());
      const leaving = document.createElement('span');
      leaving.className = 'spring-select-old';
      leaving.setAttribute('aria-hidden', 'true');
      leaving.textContent = prevText;
      valueSpan.after(leaving);
      const incoming = valueSpan.animate(
        roll.map((p) => ({ opacity: unit(p), translate: `0 ${(1 - p) * 20}px` })),
        400,
      );
      const outgoing = leaving.animate(
        roll.map((p) => ({ opacity: unit(1 - p), translate: `0 ${-p * 20}px` })),
        400,
      );
      const remove = () => leaving.remove();
      outgoing.onfinish = remove;
      outgoing.oncancel = remove;
      valueAnimations = [incoming, outgoing];
    }
  }

  sync(false);
  select.addEventListener('change', () => sync(false));
  select.addEventListener('sync-select', () => sync(false));
  const observer = new MutationObserver(() => sync(false));
  observer.observe(select, { attributes: true, childList: true, subtree: true });

  function pressTrigger(scale) {
    triggerAnimation?.cancel();
    if (interfaceMotion()) {
      triggerAnimation = trigger.animate(
        press.map((progress) => ({ scale: String(scale + (1 - scale) * progress) })),
        400,
      );
    }
  }

  function indicate(isOpen, animate) {
    if (!arrow) return;
    const from = getComputedStyle(arrow).transform;
    indicatorAnimation?.cancel();
    trigger.setAttribute('aria-expanded', String(isOpen));
    if (!animate || !interfaceMotion()) return;
    const parts = from.match(/^matrix\(([^,]+),\s*([^,]+)/);
    const angle = parts ? (Math.atan2(Number(parts[2]), Number(parts[1])) * 180) / Math.PI : 0;
    const start = angle < -90 ? angle + 360 : angle;
    indicatorAnimation = arrow.animate(
      chevron.map((progress) => ({
        transform: `rotate(${start + ((isOpen ? 180 : 0) - start) * progress}deg)`,
      })),
      { duration: 500 },
    );
  }

  function close(restoreFocus = false, animate = true) {
    const wasOpen = Boolean(listeners);
    listeners?.abort();
    listeners = undefined;
    if (activeClose === close) activeClose = null;
    if (wasOpen) indicate(false, animate);
    const currentPanel = panel;
    if (!currentPanel) return;
    if (!wasOpen && animate) return;
    if (restoreFocus && trigger.isConnected) trigger.focus({ preventScroll: true });
    currentPanel.inert = true;
    panelAnimation?.cancel();
    const cleanup = () => {
      if (currentPanel.matches(':popover-open')) {
        try {
          currentPanel.hidePopover();
        } catch {}
      }
      currentPanel.remove();
      if (panel === currentPanel) panel = null;
    };
    const closing = animate ? animateDropdown(currentPanel, [], false) : undefined;
    panelAnimation = closing;
    if (closing) {
      closing.onfinish = () => {
        if (panelAnimation === closing) cleanup();
        closing.cancel();
      };
      closing.oncancel = () => {
        if (panel === currentPanel && !listeners) cleanup();
      };
    } else {
      cleanup();
    }
  }

  function open() {
    if (listeners) {
      close(true);
      return;
    }
    activeClose?.(false, false);
    if (panel) {
      panel.remove();
      panel = null;
    }

    const p = document.createElement('div');
    p.id = 'select-' + (select.id || 'opt') + '-' + Math.random().toString(36).slice(2, 8);
    p.className = 'spring-dropdown select-popup';
    p.setAttribute('popover', 'manual');
    p.setAttribute('role', 'listbox');
    p.setAttribute('aria-label', getLabel());

    const list = document.createElement('div');
    list.className = 'spring-dropdown-list';
    const highlight = document.createElement('span');
    highlight.className = 'spring-dropdown-highlight';
    highlight.setAttribute('aria-hidden', 'true');
    highlight.hidden = true;
    list.append(highlight);

    const rows = [];
    for (const option of select.options) {
      const row = document.createElement('button');
      row.type = 'button';
      row.className = 'spring-dropdown-option select-option';
      row.setAttribute('role', 'option');
      row.dataset.value = option.value;
      row.setAttribute('aria-selected', String(option.selected));
      row.setAttribute('aria-pressed', String(option.selected));
      row.disabled = option.disabled;
      row.innerHTML = `<span>${esc(option.textContent)}</span>${iconMarkup('check')}`;
      list.append(row);
      rows.push(row);
    }
    p.append(list);

    const host = select.closest('dialog[open]') || document.body;
    host.append(p);
    panel = p;
    activeClose = close;
    trigger.setAttribute('aria-controls', p.id);

    activeRow = undefined;
    function pointAt(row) {
      const previous = activeRow;
      if (previous === row) return;
      activeRow = row;
      const from = highlight.offsetTop;
      const height = highlight.offsetHeight;
      highlightAnimation?.cancel();
      highlight.hidden = !row;
      if (!row) return;
      const to = row.offsetTop;
      const size = row.offsetHeight;
      highlight.style.top = `${to}px`;
      highlight.style.height = `${size}px`;
      if (!previous || !interfaceMotion()) return;
      const topFrames = to > from ? trailingEdge : leadingEdge;
      const bottomFrames = to > from ? leadingEdge : trailingEdge;
      highlightAnimation = highlight.animate(
        topFrames.map((progress, i) => {
          const y = from + (to - from) * progress;
          return {
            top: `${y}px`,
            height: `${Math.max(0, from + height + (to + size - from - height) * bottomFrames[i] - y)}px`,
          };
        }),
        { duration: 400 },
      );
    }

    function position(makeRoom = false) {
      if (!trigger.isConnected) {
        close(false, false);
        return;
      }
      const scroller = trigger.closest('#workspace, main');
      let anchor = trigger.getBoundingClientRect();
      const viewport = scroller?.getBoundingClientRect();
      if (viewport && (anchor.bottom < viewport.top || anchor.top > viewport.bottom)) {
        close(false, false);
        return;
      }
      const bottom = Math.min(window.innerHeight, viewport?.bottom ?? window.innerHeight) - 10;
      p.style.width = `${Math.min(Math.max(anchor.width, 196), window.innerWidth - 20)}px`;
      p.style.maxHeight = 'min(340px, calc(100dvh - 20px))';
      const idealHeight = p.offsetHeight;
      if (makeRoom && scroller && viewport) {
        const shift = Math.min(
          idealHeight - (bottom - anchor.bottom - 8),
          anchor.top - viewport.top - 8,
        );
        if (shift > 0) {
          scroller.scrollTop += Math.ceil(shift);
          anchor = trigger.getBoundingClientRect();
        }
      }
      const below = bottom - anchor.bottom - 8;
      const above = anchor.top - Math.max(10, (viewport?.top ?? 0) + 10) - 8;
      const minimum = Math.min(idealHeight, 112);
      const useAbove = below < minimum && above > below;
      p.dataset.side = useAbove ? 'above' : 'below';
      p.style.maxHeight = `${Math.max(0, Math.min(340, useAbove ? above : below))}px`;
      const left = Math.max(10, Math.min(window.innerWidth - p.offsetWidth - 10, anchor.left));
      p.style.left = `${left}px`;
      p.style.top = `${useAbove ? anchor.top - p.offsetHeight - 8 : anchor.bottom + 8}px`;
    }

    p.showPopover();
    indicate(true, true);
    listeners = new AbortController();
    const { signal } = listeners;
    position(true);
    if (signal.aborted) return;

    const current =
      rows.find((row) => row.dataset.value === select.value && !row.disabled) ||
      rows.find((row) => !row.disabled);
    if (current) {
      list.scrollTop = Math.max(
        0,
        current.offsetTop - (list.clientHeight - current.offsetHeight) / 2,
      );
    }
    pointAt(current);
    current?.focus({ preventScroll: true });
    panelAnimation = animateDropdown(p, rows, true);

    for (const row of rows) {
      row.addEventListener('pointerenter', () => {
        if (!row.disabled) pointAt(row);
      });
      row.addEventListener('focus', () => pointAt(row));
      row.addEventListener('click', () => {
        pressTrigger(0.955);
        const nextVal = row.dataset.value;
        const changed = nextVal !== select.value;
        if (changed) {
          select.value = nextVal;
          rows.forEach((opt) => {
            const sel = opt === row;
            opt.setAttribute('aria-selected', String(sel));
            opt.setAttribute('aria-pressed', String(sel));
          });
          if (interfaceMotion()) {
            const tick = row.querySelector('svg :is(path, polyline)');
            tick?.animate(
              check.map((progress) => ({
                strokeDasharray: '22',
                strokeDashoffset: String(22 * (1 - unit(progress))),
              })),
              400,
            );
          }
          sync(true);
          select.dispatchEvent(new Event('change', { bubbles: true }));
        }
        close(true);
      });
    }

    p.addEventListener(
      'keydown',
      (event) => {
        const enabled = rows.filter((row) => !row.hidden && !row.disabled);
        if (!enabled.length) return;
        const idx = enabled.indexOf(document.activeElement);
        if ((event.key === 'Enter' || event.key === ' ') && idx >= 0) {
          event.preventDefault();
          if (!event.repeat) enabled[idx].click();
          return;
        }
        if (event.key === 'Escape') {
          event.preventDefault();
          event.stopPropagation();
          close(true);
          return;
        }
        if (event.key === 'Tab') {
          close(false);
          return;
        }
        let next;
        if (event.key === 'ArrowDown') next = enabled[Math.min(enabled.length - 1, idx + 1)];
        else if (event.key === 'ArrowUp')
          next = idx < 0 ? enabled.at(-1) : enabled[Math.max(0, idx - 1)];
        else if (event.key === 'Home') next = enabled[0];
        else if (event.key === 'End') next = enabled.at(-1);
        else return;
        event.preventDefault();
        next.focus();
      },
      { signal },
    );

    const reposition = () => position();
    window.addEventListener('resize', reposition, { signal });
    trigger.closest('#workspace, main')?.addEventListener('scroll', reposition, {
      signal,
      passive: true,
    });
    document.addEventListener(
      'pointerdown',
      (event) => {
        if (!event.composedPath().includes(p) && !event.composedPath().includes(trigger)) {
          close(false);
        }
      },
      { signal },
    );
    document.addEventListener(
      'focusin',
      (event) => {
        if (!event.composedPath().includes(p) && !event.composedPath().includes(trigger)) {
          close(false);
        }
      },
      { signal },
    );
  }

  trigger.addEventListener('click', () => {
    if (listeners) close(true);
    else open();
    pressTrigger(0.965);
  });
  trigger.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && listeners) {
      event.preventDefault();
      event.stopPropagation();
      close(true);
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    event.preventDefault();
    if (!listeners) open();
    else activeRow?.focus();
  });
}

export function mountSpringSwitch(input) {
  const track = input?.parentElement;
  if (!track || track.dataset.switchMounted === 'true') return;
  track.dataset.switchMounted = 'true';
  const position = springState(Number(input.checked));
  const stretch = springState(0);
  let frame = 0;
  const reset = () => {
    position.position = Number(input.checked);
    position.velocity = stretch.velocity = stretch.position = 0;
    track.removeAttribute('style');
  };
  input.addEventListener('change', () => {
    cancelAnimationFrame(frame);
    if (systemReducedMotion()) {
      reset();
      return;
    }
    const target = Number(input.checked);
    stretch.velocity = 60;
    let last = performance.now();
    const tick = (now) => {
      if (!input.isConnected || systemReducedMotion()) {
        reset();
        return;
      }
      const dt = Math.max(0, now - last) / 1000;
      last = now;
      const p = stepSpring(position, target, 320, 18, dt);
      const grow = unit(stepSpring(stretch, 0, 300, 20, dt)) * 10;
      track.style.setProperty('--switch-fill', `${unit(p) * 100}%`);
      track.style.setProperty('--switch-grow', `${grow}px`);
      track.style.setProperty('--switch-x', `${p * 20 - target * grow * unit(p)}px`);
      if (
        Math.abs(p - target) +
          Math.abs(position.velocity) +
          Math.abs(stretch.position) +
          Math.abs(stretch.velocity) <
        0.015
      ) {
        reset();
      } else {
        frame = requestAnimationFrame(tick);
      }
    };
    tick(last);
  });
}
