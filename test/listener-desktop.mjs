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
const extended = process.argv.includes('--extended');
const verifyUpdate = process.argv.includes('--verify-update');
const ids = Array.from({ length: extended ? 8 : 2 }, () => randomUUID());
for (const id of ids) {
  const size = (extended && id === ids.at(-1) ? 120 : 8) * 48000 * 2;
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
    120000,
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
  let updater = await page.evaluate(() => window.desktop.updateState());
  const expectedVersion = JSON.parse(await readFile('package.json', 'utf8')).version;
  if (verifyUpdate) {
    // Test an older installed build end to end. Tauri checks the signature on
    // download. Keep the installation itself entirely under the user's control.
    assert.notEqual(updater.version, expectedVersion);
    await page.evaluate(() => window.desktop.checkUpdate());
    await page.waitForFunction(async () =>
      ['available', 'downloading', 'ready'].includes((await window.desktop.updateState()).status));
    updater = await page.evaluate(() => window.desktop.updateState());
    assert.equal(updater.next, expectedVersion);
    if (updater.status === 'available') await page.evaluate(() => window.desktop.downloadUpdate());
    await page.waitForFunction(async () => (await window.desktop.updateState()).status === 'ready',
      undefined, {timeout: 180000});
    console.log('Verified signed update', await page.evaluate(() => window.desktop.updateState()));
  } else {
    assert.equal(updater.version, expectedVersion);
    assert.equal(await page.locator('.version-badge').first().textContent(), 'v' + expectedVersion);
  }
  console.log('Updater', updater.status, updater.version);
  if (process.argv.includes('--catalog')) {
    for (const id of [41075, 218099, 359577, 161243, 41191, 3749834, 36825, 12048, 37027, 611169]) {
      const expected = 10_000_000_000_000 + id;
      const result = await page.evaluate(async (id) => {
        const response = await fetch('/api/catalog/artist/' + id);
        const profile = await response.json();
        return {
          id: profile.artist?.id, name: profile.artist?.name, status: response.status,
          tracks: profile.topTracks?.length, albums: profile.albums?.length,
          monthly: profile.artist?.monthly_listeners,
        };
      }, expected);
      console.log('Catalog', JSON.stringify(result));
      assert.equal(result.status, 200);
      assert.equal(result.id, expected);
      assert.ok(result.tracks > 0 && result.albums > 0);
      assert.ok(result.monthly === undefined || Number.isSafeInteger(result.monthly) && result.monthly > 0);
    }
  }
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
  }, ids.slice(0, 2));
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
  if (extended) {
    await page.evaluate((ids) => {
      checkPlayer.stop();
      checkPlayer.setCrossfade(0);
      window.fixtureTracks = ids.map((id, i) => ({
        id, title: 'PCM ' + i, artist: 'Listener', duration_sec: i === 7 ? 120 : 8,
        stream_url: '/api/stream/' + id,
      }));
      checkPlayer.play(fixtureTracks[7], [fixtureTracks[7], fixtureTracks[0]]);
    }, ids);
    await page.waitForFunction(() => checkPlayer.nativeActive && checkPlayer.time > 0.1);
    await page.evaluate(() => checkPlayer.seek(97));
    await page.waitForFunction(() => checkPlayer.nativeSeekTarget === undefined &&
      checkPlayer.nativeTime >= 97 && checkPlayer.nativeTime < 101);
    await page.evaluate(() => checkPlayer.seek(0));
    await page.waitForFunction(() => checkPlayer.nativeTime > 0 && checkPlayer.nativeTime < 3);
    let previous = 0;
    let maxBuffered = 0;
    const deadline = Date.now() + 155000;
    while (Date.now() < deadline) {
      const state = await page.evaluate(() => ({
        id: checkPlayer.current?.id, time: checkPlayer.nativeTime,
        buffer: checkPlayer.nativeBuffered, native: checkPlayer.nativeActive,
      }));
      if (state.id === ids[0]) break;
      assert.equal(state.id, ids[7]);
      assert.ok(state.native && state.time >= previous - 0.2, JSON.stringify(state));
      if (previous < 40 && state.time >= 40) console.log('Passed 0:40', state);
      previous = state.time;
      maxBuffered = Math.max(maxBuffered, state.buffer);
      await delay(250);
    }
    assert.ok(previous > 118 && maxBuffered >= 119.99, JSON.stringify({previous, maxBuffered}));
    assert.equal(await page.evaluate(() => checkPlayer.current.id), ids[0]);
    console.log('120s PCM, forward/back seek, natural end and 100% buffer', previous, maxBuffered);
    for (const fade of [0, 2]) {
      for (const mode of ['wave', 'playlist', 'album', 'favorites']) {
        await page.evaluate(({mode, fade}) => {
          checkPlayer.setCrossfade(fade);
          const queue = fixtureTracks.slice(0, 6);
          checkPlayer.play(queue[0], queue, mode === 'wave' ? 'wave' : undefined);
          if (mode === 'playlist') checkPlayer.toggleShuffle();
          if (mode === 'album') checkPlayer.enqueueTrack(fixtureTracks[6], true);
        }, {mode, fade});
        for (let i = 0; i < 5; i++) {
          await delay(1200);
          const expected = await page.evaluate(() => {
            const id = checkPlayer.queue[checkPlayer.index + 1].id;
            checkPlayer.next();
            return id;
          });
          await page.waitForFunction((id) => checkPlayer.nativeActive &&
            !checkPlayer.nativePendingStart && checkPlayer.current.id === id &&
            checkPlayer.nativeTime > 0 && checkPlayer.nativeTime < 2, expected);
        }
        console.log('Five transitions passed', mode, fade);
        await page.evaluate(() => { if (checkPlayer.shuffle) checkPlayer.toggleShuffle(); });
      }
    }
    await page.evaluate(() => {
      checkPlayer.stop();
      checkPlayer.setCrossfade(2);
      checkPlayer.queue = fixtureTracks.slice(0, 2);
      window.changes = window.changes.slice(0, 2);
    });
  }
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
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while (-not [ListenerTest.Window]::IsIconic($hwnd) -and [DateTime]::UtcNow -lt $deadline) {
      Start-Sleep -Milliseconds 100
    }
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
  if (!page && browser) {
    console.error('WebView targets', browser.contexts().flatMap(c => c.pages())
      .map(p => p.url().split('?')[0].slice(0, 90)));
  }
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
