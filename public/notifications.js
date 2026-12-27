// A bounded deck. Pause the same clock that drives the undo outline.
const entries = [];
let timer;
let clearAll;

function action(text, run) {
  const button = document.createElement('button');
  button.type = 'button';
  button.textContent = text;
  button.onclick = run;
  return button;
}

function dismiss(entry) {
  const host = document.getElementById('toast');
  const index = entries.indexOf(entry);
  if (index < 0) return;
  entries.splice(index, 1);
  entry.row.remove();
  clearAll.hidden = entries.length < 2;
  if (!entries.length) {
    clearInterval(timer);
    timer = null;
    if (host.matches(':popover-open')) host.hidePopover();
    host.hidden = true;
  }
}

export function toast(message, { undo } = {}) {
  const host = document.getElementById('toast');
  if (!host || !message) return;
  const text = String(message);
  if (!undo && entries.some((e) => e.text === text)) return;
  if (!clearAll) {
    clearAll = action('Закрыть все', () => [...entries].forEach(dismiss));
    clearAll.className = 'toast-all';
    host.append(clearAll);
  }
  if (entries.length >= 3) dismiss(entries[0]);
  const row = document.createElement('div');
  row.className = 'toast-line';
  const label = document.createElement('span');
  label.textContent = text;
  row.append(label);
  const duration = undo ? 4500 : text.length > 65 || /ошиб|не удалось/i.test(text) ? 4100 : 2100;
  const entry = { text, row, duration, remaining: duration };
  if (undo) {
    const button = action('Отменить', async () => {
      dismiss(entry);
      try {
        await undo();
      } catch (error) {
        toast(error.message);
      }
    });
    button.className = 'toast-undo';
    button.insertAdjacentHTML(
      'beforeend',
      '<svg aria-hidden="true" viewBox="0 0 84 30" preserveAspectRatio="none"><rect x="1" y="1" width="82" height="28" rx="14" pathLength="100"/></svg>',
    );
    entry.ring = button.querySelector('rect');
    row.append(button);
  }
  const close = action('×', () => dismiss(entry));
  close.setAttribute('aria-label', 'Закрыть уведомление');
  row.append(close);
  entries.push(entry);
  clearAll.hidden = entries.length < 2;
  host.append(row);
  host.hidden = false;
  if (host.showPopover && !host.matches(':popover-open')) host.showPopover();
  if (!timer) {
    let last = performance.now();
    timer = setInterval(() => {
      const now = performance.now();
      const elapsed = now - last;
      last = now;
      if (host.matches(':hover,:focus-within')) return;
      for (const e of [...entries]) {
        e.remaining -= elapsed;
        if (e.ring) e.ring.style.strokeDashoffset = 100 * (1 - e.remaining / e.duration);
        if (e.remaining <= 0) dismiss(e);
      }
    }, 60);
  }
}
