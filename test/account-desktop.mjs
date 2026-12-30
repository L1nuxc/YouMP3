// Windows smoke test with disposable local sessions, never the installed account.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const require = createRequire(import.meta.url);
const { chromium } = require(
  require.resolve('playwright-core', {
    paths: [process.cwd(), path.join(process.env.APPDATA, 'npm/node_modules/@playwright/cli')],
  }),
);
const exe = path.resolve(process.argv[2] || 'src-tauri/target/release/yoump3.exe');
const root = await mkdtemp(path.resolve('src-tauri/target/account-check-'));
const json = (file, value) => writeFile(path.join(root, file), JSON.stringify(value));
await json('settings.json', { proxy: 'http://127.0.0.1:1' });
await json('preferences.json', {
  'seek-step': '17',
  'playback-listener': JSON.stringify({
    version: 1,
    tracks: [{ id: 'ym:101', title: 'Private queue', artist: 'Fixture', duration_sec: 90 }],
    index: 0,
    position: 15,
  }),
});

async function open(uid, check) {
  // The initial fixture intentionally has no projectId, like a 1.1.2 session.
  await json('firebase-session.json', {
    uid,
    displayName: uid,
    idToken: 'fixture',
    refreshToken: 'fixture',
    expiresAt: Date.now() + 3600000,
  });
  const profile = await mkdtemp(path.resolve('src-tauri/target/account-webview-'));
  const child = spawn(exe, [], {
    windowsHide: true,
    stdio: 'inherit',
    env: {
      ...process.env,
      YOUMP3_DOWNLOADS: root,
      YOUMP3_FIREBASE_CONFIG: JSON.stringify({
        apiKey: 'fixture',
        projectId: 'test-local-only',
        authDomain: 'test.invalid',
      }),
      WEBVIEW2_USER_DATA_FOLDER: profile,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
        '--remote-debugging-port=0 --remote-debugging-address=127.0.0.1',
    },
  });
  let browser;
  const errors = [];
  async function until(fn) {
    const deadline = Date.now() + 60000;
    do {
      const value = await fn();
      if (value) return value;
      assert.equal(child.exitCode, null, 'Close other instances before this smoke test');
      await delay(120);
    } while (Date.now() < deadline);
    throw Error('WebView startup timeout');
  }
  try {
    const port = await until(async () =>
      Number(
        (
          await readFile(path.join(profile, 'EBWebView', 'DevToolsActivePort'), 'utf8').catch(
            () => '',
          )
        ).split('\n')[0],
      ),
    );
    browser = await chromium.connectOverCDP('http://127.0.0.1:' + port);
    const page = await until(() =>
      browser
        .contexts()
        .flatMap((c) => c.pages())
        .find((p) => p.url().startsWith('http://127.0.0.1:')),
    );
    page.on('pageerror', (e) => errors.push(e.message));
    await page.waitForFunction(
      (name) => document.querySelector('.account-widget-pill')?.title.startsWith(name),
      uid,
    );
    const base = new URL(page.url()).origin;
    const call = async (endpoint, data) => {
      const response = await fetch(
        base + '/api/' + endpoint,
        data
          ? {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify(data),
            }
          : {},
      );
      assert.ok(response.ok, endpoint + ' ' + response.status);
      return response.json();
    };
    const seed = async (name) => {
      const track = { id: 'ym:' + name, source: 'yandex', title: name, artist: 'Fixture' };
      await call('music/favorites/' + track.id, { track });
      await call('music/playlists', { title: name, tracks: [track] });
    };
    const verify = async (names) => {
      const lib = await call('music/library');
      assert.deepEqual(
        lib.favorites.map((t) => t.title),
        names,
      );
      assert.deepEqual(
        lib.playlists.map((p) => p.title),
        names,
      );
      assert.deepEqual(
        lib.playlists.flatMap((p) => p.tracks.map((t) => t.title)),
        names,
      );
    };
    await check({ page, base, call, seed, verify });
    assert.deepEqual(errors, []);
  } finally {
    await browser?.close().catch(() => {});
    if (child.exitCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
  }
}

await open('Alice', async ({ page, base, call, seed, verify }) => {
  const old = (await fetch(base + '/api/preferences')).headers.get('x-yoump3-profile');
  assert.ok(old);
  assert.equal(await page.evaluate(() => localStorage.getItem('seek-step')), '17');
  await page.waitForFunction(() =>
    document.querySelector('#ym-player-bar')?.textContent.includes('Private queue'),
  );
  const prefs = await call('preferences');
  await call('preferences', { ...prefs, 'history-paused-listener': 'true' });
  await call('music/history', {track:{id:'ym:777',title:'Hidden',source:'yandex'},runId:'paused',context:'wave'});
  assert.equal((await call('music/library')).history.length, 0);
  await call('preferences', { ...prefs, 'history-paused-listener': 'false' });
  const shared = await call('auth/queue', {
    version: 1, index: 0, position: 15,
    tracks: [{ id: 'ym:101', title: 'Private queue', job_id: 'device-only', source_url: 'file:///local' }],
  });
  assert.equal(shared.tracks[0].job_id, undefined);
  assert.equal(shared.tracks[0].source_url, undefined);
  await seed('101');
  await verify(['101']);
  await page.locator('.account-widget-pill').click();
  await page.locator('.account-widget-popover [data-aw-login]').waitFor();
  assert.ok((await call('auth/state')).pending > 0);
  page.once('dialog', (dialog) => void dialog.accept());
  await page.locator('.account-widget-popover [data-aw-logout]').click();
  await page.waitForFunction(() =>
    document.querySelector('.account-widget-pill')?.textContent.includes('Войти'),
  );
  assert.equal((await call('auth/state')).signedIn, false);
  assert.equal((await call('auth/state')).pending, 0);
  await verify([]);
  assert.equal(await page.evaluate(() => localStorage.getItem('playback-listener')), null);
  assert.equal(await page.locator('#ym-player-bar').getByText('Private queue').count(), 0);
  assert.notEqual(await page.evaluate(() => localStorage.getItem('seek-step')), '17');
  const stale = await fetch(base + '/api/preferences', {
    method: 'POST',
    headers: { 'X-YouMP3-Profile': old, 'Content-Type': 'application/json' },
    body: '{"seek-step":"17"}',
  });
  assert.equal(stale.status, 409);
  await seed('202');
  await verify(['202']);
  console.log('Alice → guest: isolated likes, playlists, preferences and delayed writes');
});
await open('Bob', async ({ seed, verify, call }) => {
  await verify([]);
  assert.equal((await call('auth/state')).pending, 0);
  await seed('303');
  await verify(['303']);
  console.log('Bob: separate library');
});
await open('Alice', async ({ verify, page }) => {
  await verify(['101']);
  assert.equal(await page.evaluate(() => localStorage.getItem('seek-step')), '17');
  console.log('Alice: original library restored');
});
