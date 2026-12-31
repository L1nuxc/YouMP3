// Spring parameters from Design Bookmark's Spring Dropdown and Toggle Switch.
export function springState(position) {
  return { position, velocity: 0 };
}

const frameSeconds = 1 / 60;

export function stepSpring(state, target, stiffness, damping, seconds) {
  const dt = Math.min(seconds, 1 / 30) / 4;
  for (let i = 0; i < 4; i++) {
    state.velocity += (stiffness * (target - state.position) - damping * state.velocity) * dt;
    state.position += state.velocity * dt;
  }
  return state.position;
}

export function springFrames(stiffness, damping, duration) {
  const state = springState(0);
  const frames = Math.round(duration / (frameSeconds * 1000));
  return Array.from({ length: frames + 1 }, (_, i) => {
    if (i === 0) return 0;
    if (i === frames) return 1;
    return stepSpring(state, 1, stiffness, damping, frameSeconds);
  });
}

export const unit = (value) => Math.max(0, Math.min(1, value));
export const systemReducedMotion = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
export const interfaceMotion = () =>
  !systemReducedMotion() && document.documentElement.dataset.motion !== 'off';

const settle = springFrames(300, 23, 500);
const fade = springFrames(400, 34, 500);
const rowSpring = springFrames(300, 24, 400);

export function animateDropdown(panel, rows = [], opens = true) {
  if (!interfaceMotion()) return undefined;
  const edge = panel.dataset.side === 'above' ? 'top' : 'bottom';
  const frames = settle.map((height, i) => {
    const progress = opens ? height : 1 - height;
    const clamped = unit(progress);
    const inset = `${100 * (1 - clamped)}%`;
    return {
      clipPath:
        edge === 'top'
          ? `inset(${inset} 0 0 round var(--ym-small-radius, 16px))`
          : `inset(0 0 ${inset} round var(--ym-small-radius, 16px))`,
      transformOrigin: edge === 'top' ? 'center bottom' : 'center top',
      transform: `scale(${0.94 + 0.06 * clamped})`,
      opacity: unit(opens ? fade[i] : 1 - fade[i]),
    };
  });
  const animation = panel.animate(frames, { duration: 420, fill: opens ? 'none' : 'forwards' });
  if (opens && rows.length) {
    const visible = panel.getBoundingClientRect();
    const visibleRows = rows.filter((row) => {
      const rect = row.getBoundingClientRect();
      return (
        !row.matches(':disabled') &&
        rect.height > 0 &&
        rect.top < visible.bottom &&
        rect.bottom > visible.top
      );
    });
    const total = visibleRows.length;
    const stepMs = total > 1 ? Math.min(28, Math.floor(190 / (total - 1))) : 0;
    visibleRows.forEach((row, index) => {
      // When opening upward from bottom, reveal rows smoothly bottom-to-top gliding upward
      const orderIndex = edge === 'top' ? total - 1 - index : index;
      const offsetPx = edge === 'top' ? 16 : -14;
      row.animate(
        rowSpring.map((progress) => ({
          opacity: unit(progress),
          translate: `0 ${(1 - progress) * offsetPx}px`,
        })),
        { duration: 360, delay: 24 + orderIndex * stepMs, fill: 'backwards' },
      );
    });
  }
  return animation;
}
