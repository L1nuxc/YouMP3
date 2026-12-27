// Run against a built Rust server, with Playwright Core and Chrome installed.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import path from 'node:path';

const require = createRequire(import.meta.url);
const { chromium } = require(
  require.resolve('playwright-core', {
    paths: [
      process.cwd(),
      path.join(process.env.APPDATA || '', 'npm/node_modules/@playwright/cli'),
    ],
  }),
);
const root = await mkdtemp(path.resolve('src-tauri/target/library-check-'));
const server = spawn(
  path.resolve(process.argv[2] || 'src-tauri/target/debug/yoump3-server.exe'),
  [],
  {
    windowsHide: true,
    env: { ...process.env, PORT: '0', YOUMP3_DOWNLOADS: root },
  },
);
server.stderr.pipe(process.stderr);
let browser;
try {
  const origin = await new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(Error('Server startup timeout')), 30000);
    let output = '';
    server.once('error', reject);
    server.once('exit', () => reject(Error('Server exited during startup')));
    server.stdout.on('data', (chunk) => {
      output += chunk;
      const match = output.match(/http:\/\/127\.0\.0\.1:\d+/);
      if (match) {
        clearTimeout(timeout);
        resolve(match[0]);
      }
    });
    timeout.unref();
  });
  browser = await chromium.launch({ channel: 'chrome', args: ['--mute-audio'] });
  const page = await browser.newPage({
    viewport: { width: 760, height: 640 },
    reducedMotion: 'reduce',
  });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('response', (r) => {
    if (r.status() >= 400 && ['script', 'stylesheet'].includes(r.request().resourceType()))
      errors.push(r.url());
  });
  const tracks = Array.from({ length: 1200 }, (_, i) => ({
    id: 'qa' + i,
    title: 'Тестовая запись номер ' + i,
    artist: 'Исполнитель ' + i,
    source: 'local',
    duration_sec: 180,
  }));
  const playlists = ['qa-a', 'qa-b'].map((id) => ({ id, title: id, tracks: tracks.slice(0, 180) }));
  await page.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    if (
      route.request().method() === 'PATCH' &&
      url.pathname === '/api/music/playlists/qa-a/tracks'
    ) {
      const { trackId, targetId } = route.request().postDataJSON();
      const list = playlists[0].tracks;
      const from = list.findIndex((t) => t.id === trackId);
      const to = list.findIndex((t) => t.id === targetId);
      list.splice(to, 0, list.splice(from, 1)[0]);
      return route.fulfill({ json: { ok: true } });
    }
    if (
      route.request().method() === 'DELETE' &&
      url.pathname.startsWith('/api/music/playlists/qa-a/tracks/')
    ) {
      if (url.pathname.endsWith('/qa1'))
        return route.fulfill({ status: 503, json: { error: 'fixture' } });
      playlists[0].tracks = playlists[0].tracks.filter((t) => !url.pathname.endsWith('/' + t.id));
      return route.fulfill({ json: { ok: true } });
    }
    if (url.pathname === '/api/music/library')
      return route.fulfill({
        json: {
          favorites: tracks,
          savedTracks: tracks,
          history: tracks.slice(0, 100),
          playlists,
          savedAlbums: [],
          followedArtists: [],
          cachedIds: [],
        },
      });
    if (/^\/api\/.*(home|recommend|charts|trending)/.test(url.pathname))
      return route.fulfill({ json: { tracks: [], items: [] } });
    return route.continue();
  });
  await page.goto(origin);
  const nav = (name) => page.locator('.sidebar button[data-page="' + name + '"]').click();
  const fav = page.locator('#favorites-tracks-body');
  const saved = page.locator('.lib-saved-list');
  const rows = (root) => root.locator('.music-track-row');
  const more = (root) => root.locator('[data-library-more]');
  const refresh = async (name) => {
    const response = page.waitForResponse(
      (r) => new URL(r.url()).pathname === '/api/music/library',
    );
    await nav(name);
    await (await response).finished();
    await page.evaluate(
      () =>
        new Promise((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    );
  };
  await rows(fav).first().waitFor({ state: 'attached' });
  await refresh('favorites');
  assert.equal(await rows(fav).count(), 60);
  await more(fav).evaluate((button) => {
    button.focus({ preventScroll: true });
    button.click();
  });
  assert.equal(await rows(fav).count(), 120);
  assert.equal(await page.evaluate(() => document.activeElement.dataset.playTrack), 'qa60');
  const search = page.locator('#favorites-search-input');
  await search.fill('1199');
  assert.equal(await rows(fav).count(), 1);
  assert.equal(await rows(fav).first().getAttribute('data-track-id'), 'qa1199');
  await page.locator('#favorites-offline-toggle').click();
  assert.equal(await rows(fav).count(), 0);
  await page.locator('#favorites-offline-toggle').click();
  await search.fill('');
  assert.equal(await rows(fav).count(), 60);
  await refresh('library');
  assert.equal(await rows(saved).count(), 12);
  await more(saved).evaluate((button) => button.click());
  assert.equal(await rows(saved).count(), 72);
  await page.locator('#lib-history-more').click();
  assert.equal(await rows(saved).count(), 72);
  const history = page.locator('.lib-history-list');
  assert.equal(await rows(history).count(), 60);
  await more(history).evaluate((button) => button.click());
  assert.equal(await rows(history).count(), 100);
  await page.locator('#lib-history-more').click();
  assert.equal(await rows(history).count(), 8);
  console.log('Library batches, history, keyboard focus, filtering and offline mode passed');
  await page.locator('.lib-playlist-card[data-open-playlist="qa-a"] strong').click();
  const box = page.locator('#playlist-tracks-box');
  const assertAligned = async () => {
    const rects = await rows(box)
      .first()
      .evaluate((row) =>
        [...row.children]
          .filter((e) => e.clientWidth)
          .map((e) => {
            const r = e.getBoundingClientRect();
            return Math.round(r.y + r.height / 2);
          }),
      );
    assert.ok(
      Math.max(...rects) - Math.min(...rects) < 3,
      'Playlist controls wrapped to a second line: ' + rects,
    );
  };
  await assertAligned();
  assert.equal(await rows(box).count(), 60);
  await more(box).evaluate((b) => b.click());
  assert.equal(await rows(box).count(), 120);
  await page.locator('[data-pl-move-down="61"]').evaluate((b) => b.click());
  await page.waitForFunction(
    () =>
      document.querySelectorAll('#playlist-tracks-box .music-track-row')[62]?.dataset.trackId ===
      'qa61',
  );
  await page.locator('#playlist-tracks-box [data-play-track="qa61"]').first().press('Alt+ArrowUp');
  await page.waitForFunction(
    () =>
      document.querySelectorAll('#playlist-tracks-box .music-track-row')[61]?.dataset.trackId ===
      'qa61',
  );
  await page.locator('#playlist-filter-input').fill('119');
  assert.equal(await rows(box).count(), 1);
  await page.locator('#playlist-filter-input').fill('');
  assert.equal(await rows(box).count(), 60);
  await page.locator('#playlist-select-toggle').click();
  await assertAligned();
  const cb = page.locator('[data-pl-check="qa0"]');
  await cb.check();
  assert.equal(await page.evaluate(() => document.activeElement.dataset.plCheck), 'qa0');
  assert.equal(await page.locator('#ym-player-bar.has-track').count(), 0);
  assert.equal(await page.locator('.playlist-batch-bar strong').textContent(), '1');
  await page.locator('[data-pl-check="qa1"]').check();
  await page.locator('#pl-batch-remove').click();
  await page.waitForFunction(
    () =>
      document.querySelector('.playlist-batch-bar strong')?.textContent === '1' &&
      !document.querySelector('[data-pl-check="qa0"]'),
  );
  assert.ok(await page.locator('[data-pl-check="qa1"]').isChecked());
  await page.locator('#pl-batch-clear').click();
  assert.equal(await page.locator('[data-pl-check]:checked').count(), 0);
  await page.locator('[data-pl-check="qa2"]').check();
  await nav('library');
  await page.locator('.lib-playlist-card[data-open-playlist="qa-b"] strong').click();
  assert.equal(await page.locator('[data-pl-check]').count(), 0);
  console.log('Playlist layout, selection, partial failure and isolation passed');

  await nav('home');
  await page.locator('#wave-tune-toggle').click();
  await page.waitForFunction(() => {
    const panel = document.querySelector('#wave-tuner-panel').getBoundingClientRect();
    const workspace = document.querySelector('#workspace').getBoundingClientRect();
    return panel.top >= workspace.top - 1 && panel.bottom <= workspace.bottom + 1;
  });
  await page.keyboard.press('Escape');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'wave-tune-toggle');
  await page.keyboard.press('Control+k');
  await page.locator('#quick-search-input').waitFor();
  await page.keyboard.press('Escape');
  await nav('settings');
  await page.locator('#mode-toggle-pill').click();
  await page.locator('[data-pick-mode="studio"]').click();
  await page.waitForSelector('body[data-mode="studio"]');
  for (const name of ['download', 'discover', 'library', 'settings']) {
    await nav(name);
    await page.waitForSelector('body[data-page="' + name + '"]');
    assert.deepEqual(
      await page.evaluate(() =>
        [...document.querySelectorAll('button,#workspace')]
          .filter(
            (e) =>
              e.clientWidth > 0 &&
              e.scrollWidth - e.clientWidth > 3 &&
              getComputedStyle(e).overflowX === 'visible',
          )
          .map((e) => e.id || e.className),
      ),
      [],
    );
  }
  const stats = await page.evaluate(async () => {
    const { MusicPlayer } = await import('/ym-player-engine.js');
    const { createYaMusicPlayerUI } = await import('/ym-player-ui.js');
    const player = new MusicPlayer({ volume: 0 });
    const barEl = document.createElement('section');
    const dialogEl = document.createElement('dialog');
    document.body.append(barEl, dialogEl);
    const track = { id: 'qa-clock', title: 'Synthetic', artist: 'QA', duration_sec: 100 };
    player.queue = [track];
    player.index = 0;
    player.restoredPosition = 15;
    let end = 30;
    Object.defineProperty(player, 'bufferedRanges', {
      get: () => ({ length: 2, start: (i) => (i ? 20 : 0), end: (i) => (i ? end : 10) }),
    });
    const ui = createYaMusicPlayerUI({
      barEl,
      dialogEl,
      engine: player,
      callbacks: {
        fetchLyrics: async () =>
          Array.from(
            { length: 60 },
            (_, i) => '[00:' + String(i).padStart(2, '0') + '.00]Line ' + i,
          ).join('\n'),
      },
    });
    try {
      const seek = () => barEl.querySelector('[data-seek]');
      const background = () => seek().style.getPropertyValue('--range-buffer-background');
      const first = background();
      end = 40;
      player.dispatchEvent(new Event('bufferprogress'));
      const moved = first !== background() && background().includes('40%');
      ui.renderPlayer();
      const elapsed = barEl.querySelector('[data-elapsed]').textContent;
      const bufferRestored = background().includes('40%');
      ui.openFullPlayer(true);
      await new Promise((resolve) => requestAnimationFrame(() => resolve()));
      const current = () => dialogEl.querySelector('[aria-current=true][data-line]')?.dataset.line;
      const sequence = [current()];
      for (const position of [16, 17, 16, 42, 0]) {
        player.seek(position);
        sequence.push(current());
      }
      const observer = new MutationObserver(() => {});
      observer.observe(dialogEl, { subtree: true, attributes: true, childList: true });
      for (let i = 0; i < 100; i++) player.dispatchEvent(new Event('timeupdate'));
      const writes = observer.takeRecords().length;
      observer.disconnect();
      return { moved, elapsed, bufferRestored, sequence, writes };
    } finally {
      ui.destroy();
      barEl.remove();
      dialogEl.remove();
    }
  });
  console.log('Player controls', stats);
  assert.equal(stats.moved, true);
  assert.equal(stats.bufferRestored, true);
  assert.equal(stats.elapsed, '0:15');
  assert.deepEqual(stats.sequence, ['15', '16', '17', '16', '42', '0']);
  assert.equal(stats.writes, 0);

  const cadence = await page.evaluate(async () => {
    const { WaveVisualizer } = await import('/ym-wave.js');
    const canvas = document.createElement('canvas');
    let playing = true;
    let reads = 0;
    const wave = new WaveVisualizer(canvas, {
      isPlaying: () => playing,
      getAudio: () => {
        reads++;
        return {};
      },
    });
    const frames = [];
    let now = 0;
    wave.draw = () => frames.push(now);
    try {
      for (let i = 0; i < 120; i++) {
        now = Math.round((1000 + (i * 1000) / 60) * 10) / 10;
        wave.animate(now);
        cancelAnimationFrame(wave.frame);
      }
      const active = frames.length;
      playing = false;
      for (let i = 0; i < 120; i++) {
        now = Math.round((3000 + (i * 1000) / 60) * 10) / 10;
        wave.animate(now);
        cancelAnimationFrame(wave.frame);
      }
      return { active, idle: frames.length - active, reads };
    } finally {
      wave.destroy();
    }
  });
  assert.deepEqual(cadence, { active: 60, idle: 32, reads: 60 });
  console.log('Wave frame pacing at simulated 60 Hz passed', cadence);

  assert.deepEqual(errors, []);
  console.log('Small window, Wave settings, quick search and Studio navigation passed');
} finally {
  await browser?.close();
  if (server.pid && server.exitCode === null && server.signalCode === null) {
    await new Promise((resolve) => {
      server.once('exit', resolve);
      server.kill();
    });
  }
  await rm(root, { recursive: true, force: true, maxRetries: 3 });
}
