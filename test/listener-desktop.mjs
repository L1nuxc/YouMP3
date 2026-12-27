// Windows integration test. Run with a built Tauri binary and Playwright installed.
// A fresh WebView2 profile and synthetic PCM fixtures keep the user's library isolated.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, mkdtemp, writeFile, readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const require = createRequire(import.meta.url);
const { chromium } = require(
  require.resolve('playwright-core', {
    paths: [process.cwd(), path.join(process.env.APPDATA, 'npm/node_modules/@playwright/cli')],
  }),
);
const exe = path.resolve(process.argv[2] || 'src-tauri/target/debug/yoump3.exe');
const root = await mkdtemp(path.resolve('src-tauri/target/listener-check-'));
const profile = path.join(root, 'profile');
const ids = [randomUUID(), randomUUID()];
for (const id of ids) {
  const size = 8 * 48000 * 2;
  const wav = Buffer.alloc(size + 44);
  wav.write('RIFF');
  wav.writeUInt32LE(size + 36, 4);
  wav.write('WAVEfmt ', 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(48000, 24);
  wav.writeUInt32LE(96000, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write('data', 36);
  wav.writeUInt32LE(size, 40);
  for (let i = 0; i < size / 2; i++) wav.writeInt16LE(100 * Math.sin(i / 30), 44 + 2 * i);
  await mkdir(path.join(root, 'audio', id), { recursive: true });
  await writeFile(path.join(root, 'audio', id, 'audio.wav'), wav);
}
const child = spawn(exe, [], {
  windowsHide: true,
  stdio: 'inherit',
  env: {
    ...process.env,
    YOUMP3_DOWNLOADS: path.join(root, 'audio'),
    WEBVIEW2_USER_DATA_FOLDER: profile,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
      '--remote-debugging-port=0 --remote-debugging-address=127.0.0.1',
  },
});
let browser;
let page;
async function until(fn, label, timeout = 30000) {
  const end = Date.now() + timeout;
  do {
    const value = await fn();
    if (value) return value;
    if (child.exitCode !== null) throw Error('Application exited: ' + child.exitCode);
    await delay(100);
  } while (Date.now() < end);
  throw Error('Timed out waiting for ' + label);
}
try {
  const port = await until(
    async () => {
      const file = await readFile(
        path.join(profile, 'EBWebView', 'DevToolsActivePort'),
        'utf8',
      ).catch(() => '');
      return Number(file.split('\n')[0]);
    },
    'WebView2 port',
    60000,
  );
  browser = await chromium.connectOverCDP('http://127.0.0.1:' + port);
  page = await until(
    () =>
      browser
        .contexts()
        .flatMap((c) => c.pages())
        .find((p) => p.url().startsWith('http://127.0.0.1:')),
    'main window',
  );
  page.on('pageerror', (e) => console.error('WebView error', e.message));
  page.setDefaultTimeout(30000);
  page.on('response', (response) => {
    if (!response.url().endsWith('/api/desktop/invoke')) return;
    const body = response.request().postDataJSON();
    if (body.cmd === 'window_control' && body.args.action !== 'state') {
      console.log('Window command', body.args.action, response.status());
    }
  });
  await page.waitForSelector('.titlebar [data-window-action="maximize"]');
  assert.equal(await page.locator('body').getAttribute('data-mode'), 'listener');
  for (const endpoint of ['invoke', 'events']) {
    const result = await fetch(new URL('/api/desktop/' + endpoint, page.url()), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ cmd: 'native_audio_capabilities' }),
    });
    assert.equal(result.status, 403);
  }
  const updater = await page.evaluate(() => window.desktop.updateState());
  assert.equal(updater.version, JSON.parse(await readFile('package.json', 'utf8')).version);
  console.log('Updater', updater.status, updater.version);
  const caps = await page.evaluate(() => window.desktop.nativeAudio.capabilities());
  console.log('Native capabilities', caps);
  assert.equal(caps.available, true);
  await page.evaluate(() => window.desktop.setMinimizeToTray(false));
  const maximize = page.locator('.titlebar [data-window-action="maximize"]');
  const initial = await page.evaluate(() => window.desktop.windowControl('state'));
  for (const expected of [!initial, initial]) {
    const toggled = page.waitForResponse(
      (response) =>
        response.url().endsWith('/api/desktop/invoke') &&
        response.request().postDataJSON().args?.action === 'maximize',
    );
    await maximize.evaluate((button) => button.click());
    assert.equal((await toggled).status(), 200);
    await until(
      async () => (await page.evaluate(() => window.desktop.windowControl('state'))) === expected,
      'maximize/restore',
    );
    await until(
      async () =>
        (await maximize.getAttribute('title')).startsWith(expected ? 'Восстановить' : 'Развернуть'),
      'window event',
    );
  }
  console.log('Window maximize, restore, authenticated IPC and state events passed');
  await page.evaluate(async (ids) => {
    const { MusicPlayer } = await import('/ym-player-engine.js');
    const { createYaMusicPlayerUI } = await import('/ym-player-ui.js');
    const player = new MusicPlayer({ volume: 0, crossfade: 2 });
    const tracks = ids.map((id, i) => ({
      id,
      title: 'Signal ' + i,
      artist: 'Listener',
      duration_sec: 8,
      // Exercise HTTP streaming for the first track, local file playback for the next.
      ...(i === 0 ? { stream_url: '/api/stream/' + id } : { source: 'local', job_id: id }),
    }));
    const barEl = document.querySelector('#ym-player-bar');
    const dialogEl = document.querySelector('#ym-full-player');
    const ui = createYaMusicPlayerUI({ barEl, dialogEl, engine: player });
    window.checkPlayer = player;
    window.checkUI = ui;
    window.changes = [];
    player.addEventListener('trackchange', () =>
      window.changes.push({
        id: player.current.id,
        time: player.time,
        native: player.nativeActive,
        layers: document.querySelectorAll('.mix-outgoing').length,
      }),
    );
    player.play(tracks[0], tracks);
  }, ids);
  await page.waitForFunction(
    () => checkPlayer.nativeActive && checkPlayer.time > 0 && checkPlayer.nativeBuffered >= 7.99,
  );
  console.log(
    'Full buffer',
    await page.evaluate(() => [checkPlayer.nativeBuffered, checkPlayer.duration]),
  );
  await page.evaluate(() => {
    checkUI.openFullPlayer(false);
    checkPlayer.seek(5);
  });
  await page.waitForFunction(() => window.changes.length >= 2);
  const changes = await page.evaluate(() => window.changes);
  console.log('Track changes', changes);
  assert.equal(changes[1].id, ids[1]);
  assert.equal(changes[1].native, true);
  assert.ok(changes[1].time < 0.1);
  assert.equal(changes[1].layers, 4);
  await page.waitForFunction(
    () => !document.querySelector('.mix-outgoing') && checkPlayer.time > 2.1,
  );
  assert.equal(await page.evaluate(() => window.changes.length), 2);
  await page.evaluate(() => {
    checkPlayer.stop();
    checkPlayer.nativeAvailable = false;
    checkPlayer.nativeReady = undefined;
    checkPlayer.nativeAudio = null;
    checkPlayer.play(checkPlayer.queue[0], checkPlayer.queue);
  });
  await page.waitForFunction(() => checkPlayer.fullBlob?.size && checkPlayer.playing);
  await page.evaluate(() => checkPlayer.seek(5));
  await page.waitForFunction(
    () => checkPlayer.audio.src.startsWith('blob:') && checkPlayer.time >= 5,
  );
  await page.waitForFunction(() => window.changes.length >= 4);
  const fallback = await page.evaluate(() => window.changes[3]);
  assert.equal(fallback.id, ids[1]);
  assert.equal(fallback.native, false);
  assert.ok(fallback.time < 0.3);
  assert.equal(fallback.layers, 4);
  console.log('HTML fallback blob, seek and early promotion passed');
  await page.evaluate(() => {
    checkPlayer.stop();
    checkUI.destroy();
  });
  const hwnd = execFileSync(
    'powershell.exe',
    [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      `(Get-Process -Id ${child.pid}).MainWindowHandle.ToInt64()`,
    ],
    { windowsHide: true, encoding: 'utf8' },
  ).trim();
  assert.match(hwnd, /^[1-9]\d*$/);
  const minimized = page.waitForResponse(
    (response) =>
      response.url().endsWith('/api/desktop/invoke') &&
      response.request().postDataJSON().args?.action === 'minimize',
  );
  await page
    .locator('.titlebar [data-window-action="minimize"]')
    .evaluate((button) => button.click());
  assert.equal((await minimized).status(), 200);
  // WebView2 can keep the document visible to CDP when the HWND is iconic.
  const result = execFileSync(
    'powershell.exe',
    [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      `
    Add-Type -Namespace ListenerTest -Name Window -MemberDefinition '
      [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool IsIconic(System.IntPtr hwnd);
      [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool ShowWindowAsync(System.IntPtr hwnd, int cmd);
    '
    $hwnd = [IntPtr]${hwnd}
    if ([ListenerTest.Window]::IsIconic($hwnd)) {
      [void][ListenerTest.Window]::ShowWindowAsync($hwnd, 9)
      'minimized'
    } else {
      Get-Process -Id ${child.pid} | Format-List MainWindowTitle,MainWindowHandle
    }
  `,
    ],
    { windowsHide: true, encoding: 'utf8' },
  );
  assert.equal(result.trim(), 'minimized');
  console.log('Minimized and restored');
  await page.locator('.titlebar [data-window-action="close"]').evaluate((button) => button.click());
  await until(() => child.exitCode === 0, 'clean exit', 10000);
  console.log('Clean exit');
} catch (error) {
  if (page && !page.isClosed()) {
    console.error(
      await page
        .evaluate(() => ({
          mode: document.body?.dataset.mode,
          desktop: !!window.desktop,
          native: window.checkPlayer?.nativeActive,
          time: window.checkPlayer?.time,
          buffered: window.checkPlayer?.nativeBuffered,
          changes: window.changes,
        }))
        .catch(() => ({})),
    );
  }
  throw error;
} finally {
  await browser?.close().catch(() => {});
  if (child.exitCode === null) child.kill();
}
