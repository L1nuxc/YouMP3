const { app, BrowserWindow, dialog, session, ipcMain, clipboard, shell } = require('electron');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const createSplash = require('./splash.cjs');
let backend,
  window,
  splash,
  quitting = false;
if (!app.requestSingleInstanceLock()) app.quit();
else {
  app.on('second-instance', () => {
    if (window && !window.isDestroyed() && window.isVisible()) {
      if (window.isMinimized()) window.restore();
      window.show();
      window.focus();
    } else if (splash && !splash.isDestroyed()) {
      splash.show();
      splash.focus();
    }
  });
  const tools = app.isPackaged
    ? path.join(process.resourcesPath, 'tools')
    : path.join(__dirname, '..', 'tools');
  process.env.YTDLP_PATH = path.join(tools, 'yt-dlp.exe');
  process.env.FFMPEG_PATH = path.join(tools, 'ffmpeg.exe');
  process.env.YOUMP3_NODE = path.join(tools, 'node.exe');
  process.env.YOUMP3_SEARCH_PLUGINS = app.isPackaged
    ? path.join(process.resourcesPath, 'search-plugins')
    : path.join(__dirname, '..', 'search-plugins');
  process.env.YOUMP3_DOWNLOADS = path.join(app.getPath('userData'), 'audio');
  process.env.YOUMP3_EXPORTS = app.getPath('downloads');
  process.env.PORT = '0';
  // Start importing and binding the local backend in parallel with Chromium init.
  const backendPromise = import(pathToFileURL(path.join(__dirname, '..', 'server.mjs')).href)
    .then(async (mod) => ({ mod, port: await mod.listening }))
    .then(
      (value) => ({ value }),
      (error) => ({ error }),
    );
  app
    .whenReady()
    .then(async () => {
      if (quitting) return;
      splash = createSplash(BrowserWindow, app.getVersion(), path.join(__dirname, 'icon.png'));
      const resolved = await backendPromise;
      if (resolved.error) throw resolved.error;
      const started = resolved.value;
      backend = started.mod;
      if (quitting) {
        backend.stopWorkers();
        backend.server.close();
        return;
      }
      const port = started.port,
        origin = `http://127.0.0.1:${port}`;
      session.defaultSession.setPermissionRequestHandler((_wc, _permission, callback) =>
        callback(false),
      );
      session.defaultSession.on('will-download', (_event, item) => {
        item.setSaveDialogOptions({
          defaultPath: path.join(app.getPath('downloads'), item.getFilename()),
        });
      });
      window = new BrowserWindow({
        width: 1440,
        height: 960,
        minWidth: 760,
        minHeight: 640,
        show: false,
        title: 'YouMP3',
        backgroundColor: '#0b0b0b',
        icon: path.join(__dirname, 'icon.png'),
        titleBarStyle: 'hidden',
        frame: false,
        autoHideMenuBar: true,
        webPreferences: {
          preload: path.join(__dirname, 'preload.cjs'),
          nodeIntegration: false,
          contextIsolation: true,
          sandbox: true,
        },
      });
      let revealed = false;
      const revealMain = () => {
        if (revealed) return;
        revealed = true;
        if (window && !window.isDestroyed()) {
          window.show();
          window.focus();
        }
        if (splash && !splash.isDestroyed()) splash.destroy();
        splash = null;
      };
      window.once('ready-to-show', revealMain);
      require('./zoom.cjs')(window.webContents);
      const trusted = (event) => {
        if (!window || window.isDestroyed() || event.sender !== window.webContents)
          throw new Error('Недопустимый источник');
        const frameUrl = event.senderFrame?.url;
        if (!frameUrl) throw new Error('Недопустимый источник');
        let frameOrigin;
        try {
          frameOrigin = new URL(frameUrl).origin;
        } catch {
          throw new Error('Недопустимый источник');
        }
        if (frameOrigin !== origin) throw new Error('Недопустимый источник');
      };
      require('./window-controls.cjs')(window, ipcMain, trusted);
      let closing = false,
        closeRequested = false;
      const flushBeforeExit = async () => {
        let timer;
        try {
          await backend.waitForMaintenance();
          if (window && !window.isDestroyed()) {
            await Promise.race([
              window.webContents.executeJavaScript(
                'Promise.all([window.yoump3FlushGames?.(),window.yoump3FlushPreferences?.()])',
              ),
              new Promise((resolve) => {
                timer = setTimeout(resolve, 2500);
                timer.unref();
              }),
            ]);
          }
        } catch {
        } finally {
          if (timer) clearTimeout(timer);
        }
      };
      const updateHandlers = new Map();
      let updatesInitialized = false;
      const initUpdates = () => {
        if (updatesInitialized) return;
        updatesInitialized = true;
        require('./updates.cjs')(
          app,
          { handle: (channel, fn) => updateHandlers.set(channel, fn) },
          trusted,
          backend,
        );
      };
      const initialUpdateState = {
        status: app.isPackaged ? 'idle' : 'development',
        version: app.getVersion(),
        message: app.isPackaged ? '' : 'Обновления доступны в установленном приложении.',
      };
      ipcMain.handle('updates-state', (event) => {
        trusted(event);
        if (!updatesInitialized) return initialUpdateState;
        return updateHandlers.get('updates-state')(event);
      });
      for (const channel of ['updates-check', 'updates-download', 'updates-install']) {
        ipcMain.handle(channel, async (event, ...args) => {
          trusted(event);
          initUpdates();
          if (channel === 'updates-install') {
            await flushBeforeExit();
            closing = true;
          }
          const result = await updateHandlers.get(channel)(event, ...args);
          if (channel === 'updates-install' && result?.error) closing = false;
          return result;
        });
      }
      if (!app.isPackaged) {
        initUpdates();
      } else {
        window.webContents.once('did-finish-load', () => {
          const timer = setTimeout(initUpdates, 1200);
          timer.unref();
        });
      }
      ipcMain.handle('choose-folder', async (event) => {
        trusted(event);
        const result = await dialog.showOpenDialog(window, {
          properties: ['openDirectory', 'createDirectory'],
          defaultPath: backend.settings.folder || app.getPath('downloads'),
        });
        if (!result.canceled) await backend.setFolder(result.filePaths[0]);
        return backend.settings;
      });
      ipcMain.handle('clipboard-read', (event) => {
        trusted(event);
        return clipboard.readText();
      });
      ipcMain.handle('clipboard-write', (event, text) => {
        trusted(event);
        clipboard.writeText(String(text).slice(0, 4096));
      });
      ipcMain.handle('show-file', (event, id) => {
        trusted(event);
        shell.showItemInFolder(backend.fileFor(String(id)));
      });
      ipcMain.handle('export-tracks', async (event, ids) => {
        trusted(event);
        if (!Array.isArray(ids) || ids.length > 1000) throw Error('Выберите до 1000 треков.');
        const r = await dialog.showOpenDialog(window, {
          title: 'Папка для экспорта треков',
          properties: ['openDirectory', 'createDirectory'],
        });
        if (r.canceled) return null;
        return backend.exportTo(ids, r.filePaths[0]);
      });
      ipcMain.handle('backup-create', async (event) => {
        trusted(event);
        const r = await dialog.showOpenDialog(window, {
          title: 'Папка для резервной копии',
          properties: ['openDirectory', 'createDirectory'],
        });
        if (r.canceled) return null;
        return { folder: await backend.backupTo(r.filePaths[0]) };
      });
      ipcMain.handle('backup-restore', async (event) => {
        trusted(event);
        const r = await dialog.showOpenDialog(window, {
          title: 'Папка YouMP3-backup с файлом backup.json',
          properties: ['openDirectory'],
        });
        if (r.canceled) return null;
        return backend.restoreFrom(r.filePaths[0]);
      });
      ipcMain.handle('open-auth-url', async (event, value) => {
        trusted(event);
        const u = new URL(String(value));
        if (
          u.protocol !== 'http:' ||
          u.hostname !== 'localhost' ||
          u.port !== String(port) ||
          u.pathname !== '/auth-google.html' ||
          u.username ||
          u.password
        )
          throw new Error('Недопустимая ссылка авторизации');
        await shell.openExternal(u.href);
      });
      ipcMain.handle('open-source', async (event, value) => {
        trusted(event);
        const u = new URL(String(value));
        if (
          u.protocol !== 'https:' ||
          ![
            'www.youtube.com',
            'youtube.com',
            'soundcloud.com',
            'www.soundcloud.com',
            'on.soundcloud.com',
            'm.soundcloud.com',
            'youtu.be',
            'music.youtube.com',
            'm.youtube.com',
            'www.deezer.com',
            'deezer.com',
          ].includes(u.hostname) ||
          u.username ||
          u.password ||
          u.port
        )
          throw new Error('Недопустимая ссылка');
        await shell.openExternal(u.href);
      });
      window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
      window.webContents.on('will-navigate', (event, url) => {
        try {
          if (new URL(url).origin !== origin) event.preventDefault();
        } catch {
          event.preventDefault();
        }
      });
      window.on('close', async (event) => {
        if (closing) return;
        event.preventDefault();
        if (closeRequested) return;
        closeRequested = true;
        try {
          await flushBeforeExit();
        } finally {
          closing = true;
          if (window && !window.isDestroyed()) window.close();
        }
      });
      await window.loadURL(origin);
      setTimeout(revealMain, 1500).unref();
    })
    .catch((error) => {
      if (splash && !splash.isDestroyed()) splash.destroy();
      splash = null;
      if (!quitting) dialog.showErrorBox('YouMP3', error.message);
      app.quit();
    });
  app.on('window-all-closed', () => {
    quitting = true;
    app.quit();
  });
  app.on('will-quit', () => {
    quitting = true;
    backend?.stopWorkers();
    backend?.server.close();
  });
}
