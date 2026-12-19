module.exports = function installZoomShortcuts(webContents) {
  webContents.on('before-input-event', (event, input) => {
    if (input.type !== 'keyDown' || !input.control || input.alt || input.meta) return;
    let change;
    if (['Equal', 'NumpadAdd'].includes(input.code) || ['=', '+'].includes(input.key)) change = 1;
    else if (['Minus', 'NumpadSubtract'].includes(input.code) || input.key === '-') change = -1;
    else if (['Digit0', 'Numpad0'].includes(input.code) || input.key === '0') change = 0;
    else return;
    // Consume the native menu shortcut too, so one press changes zoom only once.
    event.preventDefault();
    webContents.setZoomLevel(
      change === 0 ? 0 : Math.max(-5, Math.min(5, webContents.getZoomLevel() + change)),
    );
  });
};
