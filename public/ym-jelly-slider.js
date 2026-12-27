import { interfaceMotion, springState, stepSpring, unit } from './ym-springs.js';

export function crossfadeLabel(seconds) {
  const val = Number(seconds) || 0;
  return val > 0 ? `${val.toLocaleString('ru-RU')} с` : 'Выкл.';
}

export function mountJellySlider(input, options = {}) {
  const slider = input?.closest('.jelly-slider');
  if (!slider || slider.dataset.jellyMounted === 'true') return;
  slider.dataset.jellyMounted = 'true';

  const formatLabel =
    typeof options.formatLabel === 'function' ? options.formatLabel : crossfadeLabel;
  const formatAria =
    typeof options.ariaValueText === 'function'
      ? options.ariaValueText
      : (value, text) => (Number(value) ? text : 'Выключен');

  const label = slider.querySelector('.jelly-label');
  const output =
    slider.parentElement?.querySelector('output') || document.getElementById('crossfade-label');
  const minVal = () => (Number.isFinite(Number(input.min)) ? Number(input.min) : 0);
  const maxVal = () => Math.max(minVal() + 1, Number(input.max) || 8);
  const ratio = () => unit(((Number(input.value) || minVal()) - minVal()) / (maxVal() - minVal()));

  const position = springState(ratio());
  const bubble = springState(0);
  const lag = springState(position.position);
  const press = springState(1);

  let pointer;
  let pointerTarget = position.position;
  let keyboard = false;
  let hover = false;
  let released = false;
  let frame = 0;
  let last = 0;

  function applyStatic() {
    const r = ratio();
    position.position = lag.position = r;
    position.velocity = lag.velocity = 0;
    slider.style.setProperty('--jelly-position', String(r));
    slider.style.setProperty('--jelly-lag', String(r));
    const text = formatLabel(input.value);
    if (label) label.textContent = text;
    if (output) output.textContent = text;
    input.setAttribute('aria-valuetext', formatAria(input.value, text));
  }

  function updatePointer(event) {
    const rect = slider.getBoundingClientRect();
    const raw = (event.clientX - rect.left - 12) / Math.max(1, rect.width - 24);
    const extra = raw - unit(raw);
    pointerTarget = unit(raw) + Math.sign(extra) * Math.min(0.075, Math.abs(extra) * 0.4);
  }

  function render(now) {
    frame = 0;
    const dt = Math.max(0, now - last) / 1000;
    last = now;
    const dragging = pointer !== undefined;
    const target = dragging ? pointerTarget : ratio();
    const rise = dragging || keyboard ? 1 : 0;
    const scale = dragging ? 1.16 : hover ? 1.08 : 1;
    const motion = interfaceMotion();
    if (motion) {
      stepSpring(
        position,
        target,
        dragging ? 900 : released ? 300 : 420,
        dragging ? 50 : released ? 14 : 34,
        dt,
      );
      stepSpring(lag, position.position, 260, 18, dt);
      stepSpring(bubble, rise, 420, 22, dt);
      stepSpring(press, scale, 520, 16, dt);
    } else {
      position.position = lag.position = ratio();
      bubble.position = rise;
      press.position = 1;
      position.velocity = lag.velocity = bubble.velocity = press.velocity = 0;
    }
    const stretch = 1 + Math.min(Math.abs(position.velocity) * 0.035, 0.4);
    slider.style.setProperty('--jelly-position', String(position.position));
    slider.style.setProperty('--jelly-lag', String(lag.position));
    slider.style.setProperty('--jelly-rise', String(unit(bubble.position)));
    slider.style.setProperty('--jelly-scale-x', String(stretch * press.position));
    slider.style.setProperty('--jelly-scale-y', String(press.position / stretch));
    slider.style.setProperty(
      '--jelly-tilt',
      `${Math.max(-20, Math.min(20, (lag.position - position.position) * 135))}deg`,
    );
    const unsettled =
      Math.abs(position.position - target) +
      Math.abs(lag.position - position.position) +
      Math.abs(bubble.position - rise) +
      Math.abs(press.position - scale) +
      Math.abs(position.velocity) +
      Math.abs(lag.velocity) +
      Math.abs(bubble.velocity) +
      Math.abs(press.velocity);
    if (motion && slider.isConnected && unsettled > 0.001) {
      frame = requestAnimationFrame(render);
    }
  }

  function update() {
    if (frame) return;
    last = performance.now();
    frame = requestAnimationFrame(render);
  }

  applyStatic();

  input.addEventListener('input', () => {
    const text = formatLabel(input.value);
    if (label) label.textContent = text;
    if (output) output.textContent = text;
    input.setAttribute('aria-valuetext', formatAria(input.value, text));
    update();
  });
  input.addEventListener('pointerdown', (event) => {
    if (event.button !== 0) return;
    pointer = event.pointerId;
    keyboard = released = false;
    updatePointer(event);
    update();
  });
  input.addEventListener('pointermove', (event) => {
    if (pointer !== event.pointerId) return;
    updatePointer(event);
    update();
  });
  const end = (event) => {
    if (pointer !== event.pointerId) return;
    pointer = undefined;
    released = true;
    update();
  };
  input.addEventListener('pointerup', end);
  input.addEventListener('pointercancel', end);
  input.addEventListener('lostpointercapture', end);
  input.addEventListener('pointerenter', (event) => {
    hover = event.pointerType === 'mouse';
    update();
  });
  input.addEventListener('pointerleave', () => {
    hover = false;
    update();
  });
  input.addEventListener('focus', () => {
    keyboard = input.matches(':focus-visible');
    update();
  });
  input.addEventListener('keydown', () => {
    keyboard = true;
    released = false;
    update();
  });
  input.addEventListener('blur', () => {
    keyboard = false;
    pointer = undefined;
    update();
  });

  return { sync: applyStatic };
}
