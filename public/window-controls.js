const desktop = window.desktop;
const shapes = {
  minimize: '<path d="M3 8h10"/>',
  maximize: '<rect x="3" y="3" width="10" height="10" rx="2"/>',
  restore:
    '<path d="M5.5 4V3a1 1 0 0 1 1-1H13a1 1 0 0 1 1 1v6.5a1 1 0 0 1-1 1h-1"/><rect x="2" y="5.5" width="8.5" height="8.5" rx="1.5"/>',
  close: '<path d="m3.5 3.5 9 9m0-9-9 9"/>',
};
let maximized = false;
function updateButton(button, name, label) {
  button.title = label;
  button.setAttribute('aria-label', label);
  button.innerHTML =
    '<svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">' +
    shapes[name] +
    '</svg>';
}
function updateMaximize(button) {
  updateButton(
    button,
    maximized ? 'restore' : 'maximize',
    maximized ? 'Восстановить размер окна' : 'Развернуть окно',
  );
}
function sync(value) {
  maximized = value;
  document.querySelectorAll('[data-window-action="maximize"]').forEach(updateMaximize);
}
if (desktop?.windowControl) {
  desktop.onWindowMaximized(sync);
  // A modal makes the title bar inert. Keep the same controls in the modal's top layer.
  document.addEventListener(
    'toggle',
    (event) => {
      const d = event.target;
      if (!(d instanceof HTMLDialogElement) || d.classList.contains('full-player-dialog')) return;
      if (d.matches(':modal')) {
        const group = mountWindowControls(d);
        if (group) {
          group.popover = 'manual';
          group.showPopover();
        }
      } else d.querySelector(':scope > .window-controls')?.remove();
    },
    true,
  );
  void desktop.windowControl('state').then(sync);
}

export function mountWindowControls(header) {
  if (!header || !desktop?.windowControl || header.querySelector('.window-controls')) return;
  const group = document.createElement('div');
  group.className = 'window-controls';
  group.setAttribute('role', 'group');
  group.setAttribute('aria-label', 'Управление окном');
  for (const action of ['minimize', 'maximize', 'close']) {
    const button = document.createElement('button');
    button.type = 'button';
    button.dataset.windowAction = action;
    if (action === 'maximize') updateMaximize(button);
    else updateButton(button, action, action === 'close' ? 'Закрыть окно' : 'Свернуть окно');
    button.addEventListener('click', () => void desktop.windowControl(action));
    group.append(button);
  }
  header.append(group);
  return group;
}
