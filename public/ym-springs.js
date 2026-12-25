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
    const inset = `${100 * (1 - unit(progress))}%`;
    return {
      clipPath:
        edge === 'top'
          ? `inset(${inset} 0 0 round var(--ym-small-radius, 16px))`
          : `inset(0 0 ${inset} round var(--ym-small-radius, 16px))`,
      transformOrigin: edge === 'top' ? 'center bottom' : 'center top',
      transform: `scale(${0.9 + 0.1 * progress}, ${Math.max(1, progress)})`,
      opacity: unit(opens ? fade[i] : 1 - fade[i]),
    };
  });
  const animation = panel.animate(frames, { duration: 500, fill: opens ? 'none' : 'forwards' });
  if (opens && rows.length) {
    const visible = panel.getBoundingClientRect();
    rows
      .filter((row) => {
        const rect = row.getBoundingClientRect();
        return (
          !row.matches(':disabled') &&
          rect.height > 0 &&
          rect.top < visible.bottom &&
          rect.bottom > visible.top
        );
      })
      .slice(0, 8)
      .forEach((row, index) => {
        row.animate(
          rowSpring.map((progress) => ({
            opacity: unit(progress),
            translate: `0 ${(progress - 1) * (edge === 'top' ? -14 : 14)}px`,
          })),
          { duration: 400, delay: 50 + index * 45, fill: 'backwards' },
        );
      });
  }
  return animation;
}
