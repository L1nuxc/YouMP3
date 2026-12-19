function splashMarkup(version) {
  const safeVersion = String(version || '').replace(/[^0-9A-Za-z._-]/g, '');
  return `<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8" />
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; user-select: none; }
  html, body {
    width: 100%;
    height: 100%;
    overflow: hidden;
    background: #0b0b0b;
    color: #ededed;
    font-family: 'Segoe UI Variable', 'Segoe UI', system-ui, -apple-system, sans-serif;
    -webkit-font-smoothing: antialiased;
  }
  .shell {
    position: relative;
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 14px;
    background:
      radial-gradient(260px 140px at 50% 0%, rgba(255, 255, 255, 0.065), transparent 72%),
      linear-gradient(180deg, #101010 0%, #0b0b0b 100%);
    border: 1px solid rgba(255, 255, 255, 0.09);
  }
  .mark {
    width: 62px;
    height: 62px;
    border-radius: 17px;
    background: #151515;
    border: 1px solid rgba(255, 255, 255, 0.1);
    box-shadow: 0 14px 36px rgba(0, 0, 0, 0.55), inset 0 1px 0 rgba(255, 255, 255, 0.06);
    display: flex;
    align-items: center;
    justify-content: center;
    animation: rise 360ms cubic-bezier(0.22, 1, 0.36, 1) both;
  }
  .mark svg {
    width: 34px;
    height: 26px;
  }
  .mark path {
    stroke-dasharray: 120;
    stroke-dashoffset: 0;
    animation: pulse 2s ease-in-out infinite;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    animation: rise 400ms cubic-bezier(0.22, 1, 0.36, 1) 40ms both;
  }
  .brand strong {
    font-size: 19px;
    font-weight: 650;
    letter-spacing: -0.45px;
    color: #ffffff;
  }
  .ver {
    font-size: 10.5px;
    font-family: ui-monospace, 'Cascadia Code', Consolas, monospace;
    color: #8f8f8f;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.08);
    padding: 2px 7px;
    border-radius: 999px;
  }
  .status {
    font-size: 12px;
    color: #8b8b8b;
    letter-spacing: 0.01em;
    animation: rise 420ms cubic-bezier(0.22, 1, 0.36, 1) 80ms both;
  }
  .bar {
    width: 176px;
    height: 3px;
    margin-top: 6px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.08);
    overflow: hidden;
    position: relative;
  }
  .bar::after {
    content: '';
    position: absolute;
    inset: 0 auto 0 0;
    width: 44%;
    border-radius: inherit;
    background: linear-gradient(90deg, transparent, #ededed, transparent);
    animation: slide 1.15s cubic-bezier(0.4, 0, 0.2, 1) infinite;
  }
  @keyframes rise {
    from { opacity: 0; transform: translateY(6px); }
    to { opacity: 1; transform: translateY(0); }
  }
  @keyframes slide {
    0% { transform: translateX(-110%); }
    100% { transform: translateX(330%); }
  }
  @keyframes pulse {
    0%, 100% { opacity: 1; }
    50% { opacity: 0.65; }
  }
</style>
</head>
<body>
  <div class="shell">
    <div class="mark">
      <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 48" aria-hidden="true">
        <path d="M6 9C13 9 15 35 23 35S32 9 39 9s9 20 18 13M23 35l-5 10" fill="none" stroke="#eeeeee" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
    </div>
    <div class="brand">
      <strong>YouMP3</strong>
      ${safeVersion ? `<span class="ver">v${safeVersion}</span>` : ''}
    </div>
    <div class="status">Запуск локальной студии…</div>
    <div class="bar"></div>
  </div>
</body>
</html>`;
}

module.exports = function createSplash(BrowserWindow, version, iconPath) {
  const splash = new BrowserWindow({
    width: 390,
    height: 242,
    frame: false,
    resizable: false,
    maximizable: false,
    minimizable: false,
    movable: true,
    show: false,
    backgroundColor: '#0b0b0b',
    title: 'YouMP3',
    icon: iconPath,
    webPreferences: {
      nodeIntegration: false,
      contextIsolation: true,
      sandbox: true,
    },
  });
  splash.setMenuBarVisibility(false);
  splash.once('ready-to-show', () => {
    if (!splash.isDestroyed()) splash.show();
  });
  splash
    .loadURL('data:text/html;charset=utf-8,' + encodeURIComponent(splashMarkup(version)))
    .catch(() => {});
  return splash;
};
