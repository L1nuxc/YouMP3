import test from 'node:test';
import assert from 'node:assert/strict';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { mkdtemp, rm } from 'node:fs/promises';
import {
  DEFAULT_HOTKEYS,
  eventToBinding,
  findHotkeyConflict,
  formatBinding,
  isReservedBinding,
  loadHotkeys,
  matchHotkeyAction,
  normalizeBinding,
  saveHotkeys,
} from '../public/hotkeys.js';
import { createMusicDb } from '../src/music-db.mjs';
import * as lyrics from '../src/lyrics.mjs';
import { createMusicRouter } from '../src/music-routes.mjs';

test('v1.0.4 hotkeys: normalization, formatting, conflict detection, persistence and matching', () => {
  assert.equal(normalizeBinding('ctrl + shift + KeyN'), 'Ctrl+Shift+KeyN');
  assert.equal(normalizeBinding('ControlLeft'), '');
  assert.equal(formatBinding('Space'), 'Пробел');
  assert.equal(formatBinding('Ctrl+KeyK'), 'Ctrl + K');
  assert.equal(formatBinding('ArrowRight'), '→');
  assert.equal(isReservedBinding('Escape'), true);
  assert.equal(isReservedBinding('Alt+ArrowLeft'), true);
  assert.equal(isReservedBinding('KeyF'), false);

  const mem = new Map();
  const storage = {
    getItem: (k) => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => mem.set(k, String(v)),
  };
  const loaded = loadHotkeys(storage);
  assert.equal(loaded.playPause, DEFAULT_HOTKEYS.playPause);
  assert.equal(loaded.quickSearch, 'Ctrl+KeyK');

  const conflict = findHotkeyConflict(loaded, 'nextTrack', 'KeyM');
  assert.ok(conflict && conflict.id === 'mute');
  assert.equal(findHotkeyConflict(loaded, 'nextTrack', 'KeyJ'), null);

  loaded.nextTrack = 'Alt+KeyN';
  saveHotkeys(loaded, storage);
  const reloaded = loadHotkeys(storage);
  assert.equal(reloaded.nextTrack, 'Alt+KeyN');

  const ev = { code: 'KeyN', ctrlKey: false, metaKey: false, altKey: true, shiftKey: false };
  assert.equal(eventToBinding(ev), 'Alt+KeyN');
  assert.equal(matchHotkeyAction(ev, reloaded), 'nextTrack');
});

test('v1.0.4 Genius lyrics HTML parsing and SQLite caching round-trip', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-v104-genius-'));
  try {
    const db = createMusicDb(dir);

    const html = `<div data-lyrics-container="true">[Куплет 1]<br/><a href="/123456/test-song/line-one">Первая строка с разбором</a><br/>Обычная строка</div>`;
    const saved = lyrics.saveGeniusFromWebview(db, 'dz:424242', {
      song_id: 98765,
      title: 'Test Track',
      artist: 'Test Artist',
      url: 'https://genius.com/Test-artist-test-track-lyrics',
      about: 'История создания трека и главная идея.',
      lyrics_html: html,
      annotations: {
        123456: {
          fragment: 'Первая строка с разбором',
          body: 'Подробная аннотация строки.',
          verified: true,
          votes: 12,
        },
      },
    });

    assert.equal(saved.status, 'found');
    assert.equal(saved.about, 'История создания трека и главная идея.');
    assert.equal(saved.lines.length, 3);
    assert.equal(saved.lines[0].is_header, true);
    assert.equal(saved.lines[1].referent_id, '123456');
    assert.equal(saved.annotations['123456'].verified, true);

    // Second lookup must return cached entry immediately without network
    const cached = await lyrics.getGenius(db, {
      id: 'dz:424242',
      title: 'Test Track',
      artist: 'Test Artist',
    });
    assert.equal(cached.status, 'found');
    assert.equal(cached.lines.length, 3);
    assert.equal(cached.annotations['123456'].body, 'Подробная аннотация строки.');

    db.close();
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }).catch(() => {});
  }
});

test('v1.0.4 taste artists limit raised to 500 and wave_radio_cache persists', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-v104-db-'));
  try {
    const db = createMusicDb(dir);
    const artists = Array.from({ length: 120 }, (_, i) => ({
      id: 1000 + i,
      name: `Artist ${i}`,
      picture_url: '',
    }));
    const saved = db.setTasteArtists(artists);
    assert.equal(saved.length, 120);
    assert.equal(db.getTasteArtists().length, 120);

    db.saveWaveRadioCache('yt:1000', 'ytmusic', [{ id: 'dz:1', title: 'Track 1' }]);
    const cached = db.getWaveRadioCache('yt:1000', 60_000);
    assert.ok(Array.isArray(cached) && cached.length === 1 && cached[0].title === 'Track 1');

    db.close();
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }).catch(() => {});
  }
});

test('v1.0.4 cover-proxy caches on disk + memory with immutable Cache-Control and ETag 304', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-v104-cover-'));
  const origFetch = globalThis.fetch;
  let fetchCount = 0;
  try {
    const fakeJpeg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46]);
    globalThis.fetch = async (url) => {
      fetchCount++;
      return new Response(fakeJpeg, {
        status: 200,
        headers: { 'Content-Type': 'image/jpeg', 'Content-Length': String(fakeJpeg.length) },
      });
    };

    const db = createMusicDb(dir);
    const router = createMusicRouter({
      db,
      catalog: {},
      resolver: {},
      lyrics,
      downloads: dir,
    });

    const server = http.createServer(async (req, res) => {
      const u = new URL(req.url, 'http://127.0.0.1');
      if (!(await router(req, res, u))) {
        res.writeHead(404);
        res.end();
      }
    });
    await new Promise((r) => server.listen(0, '127.0.0.1', r));
    const port = server.address().port;

    const target = encodeURIComponent('https://cdn-images.dzcdn.net/images/cover/abc/250x250.jpg');
    const url = `http://127.0.0.1:${port}/api/music/cover-proxy?url=${target}`;

    const r1 = await origFetch(url);
    assert.equal(r1.status, 200);
    assert.match(r1.headers.get('cache-control') || '', /immutable/);
    const etag = r1.headers.get('etag');
    assert.ok(etag);
    const b1 = Buffer.from(await r1.arrayBuffer());
    assert.deepEqual(b1, fakeJpeg);
    assert.equal(fetchCount, 1);

    // Second request hits memory cache (no upstream fetch)
    const r2 = await origFetch(url);
    assert.equal(r2.status, 200);
    assert.equal(fetchCount, 1);

    // Third request with If-None-Match returns 304
    const r3 = await origFetch(url, { headers: { 'If-None-Match': etag } });
    assert.equal(r3.status, 304);
    assert.equal(fetchCount, 1);

    await new Promise((r) => server.close(r));
    db.close();
  } finally {
    globalThis.fetch = origFetch;
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }).catch(() => {});
  }
});
