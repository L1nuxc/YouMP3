import { unit } from './ym-springs.js';

export function formatTime(seconds) {
  const n = Number.isFinite(seconds) ? Math.max(0, Math.floor(seconds)) : 0;
  return `${Math.floor(n / 60)}:${String(n % 60).padStart(2, '0')}`;
}

const volumeFeedback = new WeakMap();

export function showCurrentVolume(input) {
  if (input) volumeFeedback.get(input)?.();
}

export function playerRange(kind, value, max, disabled = false) {
  const seek = kind === 'seek';
  return `<div class="player-range">
    <input type="range" data-${kind} min="0" max="${max}" step="${seek ? '0.1' : '0.01'}" value="${value}"
      aria-label="${seek ? 'Позиция в треке' : 'Громкость'}"${disabled ? ' disabled' : ''}/>
    <span class="player-range-tooltip" aria-hidden="true" hidden></span>
  </div>`;
}

export function mountPlayerRanges(root) {
  if (!root) return;
  for (const range of root.querySelectorAll('.player-range')) {
    const input = range.querySelector('input');
    const tooltip = range.querySelector('.player-range-tooltip');
    if (!input || !tooltip) continue;
    const seek = input.hasAttribute('data-seek');
    let feedbackTimer = 0;
    const hide = () => {
      window.clearTimeout(feedbackTimer);
      feedbackTimer = 0;
      tooltip.hidden = true;
    };
    const show = (progress, value) => {
      const radius =
        (parseFloat(getComputedStyle(input).getPropertyValue('--range-thumb-size')) || 7) / 2;
      tooltip.textContent = seek ? formatTime(value) : `${Math.round(value * 100)}%`;
      tooltip.style.left = `${radius + progress * Math.max(0, input.offsetWidth - radius * 2)}px`;
      tooltip.hidden = false;
    };
    if (!seek) {
      volumeFeedback.set(input, () => {
        if (!input.offsetWidth) return;
        window.clearTimeout(feedbackTimer);
        show(input.valueAsNumber, input.valueAsNumber);
        feedbackTimer = window.setTimeout(hide, 900);
      });
    }
    const preview = (event) => {
      if (feedbackTimer) return;
      const max = Number(input.max);
      if (event.pointerType !== 'mouse' || input.disabled || !max) {
        hide();
        return;
      }
      const bounds = input.getBoundingClientRect();
      const radius =
        (parseFloat(getComputedStyle(input).getPropertyValue('--range-thumb-size')) || 7) / 2;
      const progress = unit(
        (event.clientX - bounds.left - radius) / Math.max(1, bounds.width - radius * 2),
      );
      const value = progress * max;
      show(progress, value);
    };
    input.addEventListener('pointerenter', preview);
    input.addEventListener('pointermove', preview);
    input.addEventListener('pointerleave', hide);
    input.addEventListener('pointercancel', hide);
  }
}
