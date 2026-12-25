module.exports = function registerWindowControls(win, ipcMain, trusted) {
  ipcMain.handle('window-control', (event, action) => {
    trusted(event);
    if (event.senderFrame !== win.webContents.mainFrame) throw Error('Недопустимый источник');
    switch (action) {
      case 'minimize':
        win.minimize();
        break;
      case 'maximize':
        if (win.isMaximized()) win.unmaximize();
        else win.maximize();
        break;
      case 'close':
        win.close();
        return;
      case 'state':
        return win.isMaximized();
      default:
        throw Error('Неизвестное действие окна');
    }
  });
  const sync = () => {
    if (!win.isDestroyed()) win.webContents.send('window-maximized', win.isMaximized());
  };
  win.on('maximize', sync);
  win.on('unmaximize', sync);
  win.once('closed', () => ipcMain.removeHandler('window-control'));
};
