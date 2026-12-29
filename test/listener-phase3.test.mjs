import test from 'node:test';
import { readFile } from 'node:fs/promises';
import { runInNewContext } from 'node:vm';
import assert from 'node:assert/strict';
import { MusicPlayer } from '../public/ym-player-engine.js';

test('desktop drag uses native IPC, falls back with the session header, and skips controls', async () => {
  const origin = 'http://127.0.0.1:12345';
  const script = (
    await readFile(new URL('../src-tauri/src/desktop/bridge.js', import.meta.url), 'utf8')
  )
    .replace('__DESKTOP_ORIGIN__', origin)
    .replace('__DESKTOP_TOKEN__', 'fixture');
  const posts = [];
  const handlers = {};
  const document = {
    addEventListener: (type, cb) => {
      handlers[type] = cb;
    },
  };
  class Element {
    constructor(name) {
      this.name = name;
    }
    closest(selectors) {
      return selectors.split(', ').includes(this.name) ? this : null;
    }
  }
  const window = {
    getComputedStyle: () => ({ getPropertyValue: () => '' }),
    addEventListener() {},
    fetch: async (url, opts) => {
      if (url.endsWith('events')) return new Promise(() => {});
      posts.push([url, opts.headers['X-YouMP3-Desktop-Token'], JSON.parse(opts.body).cmd]);
      return { ok: true, json: async () => null };
    },
  };
  window.top = window;
  const run = (origin) =>
    runInNewContext(script, { window, location: { origin }, document, Element });
  run('https://example.invalid');
  assert.equal(window.desktop, undefined);
  run(origin);
  const ipc = [];
  window.__TAURI_INTERNALS__ = {
    invoke: async (cmd) => {
      ipc.push(cmd);
    },
  };
  const press = (name, button = 0) =>
    handlers.mousedown({ target: new Element(name), button, detail: 1 });
  press('button');
  press('.window-controls');
  press('.titlebar', 2);
  press('.titlebar');
  assert.deepEqual(ipc, ['window_start_dragging']);
  assert.equal(posts.length, 0);
  window.__TAURI_INTERNALS__.invoke = async () => {
    throw Error('IPC denied');
  };
  press('.expanded-header');
  await new Promise(setImmediate);
  assert.deepEqual(posts, [['/api/desktop/invoke', 'fixture', 'window_start_dragging']]);
});

class AudioStub extends EventTarget {
  paused = true;
  currentTime = 0;
  duration = 20;
  readyState = 4;
  play() {
    this.paused = false;
    return Promise.resolve();
  }
  pause() {
    this.paused = true;
  }
  removeAttribute() {}
  load() {}
}

function fixture(t) {
  globalThis.document = {
    body: { dataset: { mode: 'listener' } },
    documentElement: { style: { setProperty() {} } },
  };
  globalThis.Audio = AudioStub;
  t.after(() => {
    delete globalThis.Audio;
    delete globalThis.document;
  });
  const player = new MusicPlayer({ crossfade: 3 });
  player.queue = ['A', 'B', 'C'].map((id) => ({ id, title: id, duration_sec: 20 }));
  player.index = 0;
  player.playing = true;
  player.listening.seconds = 12;
  const events = [];
  for (const type of ['ended', 'trackchange', 'reaction']) {
    player.addEventListener(type, ({ detail }) =>
      events.push([type, detail.id || detail.track_id]),
    );
  }
  return { player, events };
}

test('listener HTML audio promotes on successful play and releases the tail once', async (t) => {
  const { player, events } = fixture(t);
  const old = player.audio;
  old.paused = false;
  old.currentTime = 17;
  player.updateCrossfade();
  assert.equal(player.current.id, 'A');
  await Promise.resolve();
  assert.equal(player.current.id, 'B');
  assert.equal(player.time, 0);
  assert.equal(player.lastTransition.durationMs, 3000);
  assert.equal(old.paused, false);
  assert.equal(player.audio.volume, 0);
  player.audio.currentTime = 1.5;
  player.updateCrossfade();
  assert.equal(old.volume, player.audio.volume);
  old.dispatchEvent(new Event('ended'));
  player.audio.currentTime = 3;
  player.updateCrossfade();
  assert.equal(old.paused, true);
  assert.equal(player.audio.volume, player.volume);
  assert.deepEqual(events, [
    ['reaction', 'A'],
    ['ended', 'A'],
    ['trackchange', 'B'],
  ]);
});

test('native auto-fade between ticks promotes only the prepared successor once', (t) => {
  const { player, events } = fixture(t);
  player.nativeActive = player.nativeWantedPlay = true;
  player.nativePreloadedId = 'B';
  const snap = { trackId: 'B', autoCrossfadedId: 'B', time: 0.04, duration: 20, playing: true };
  player.handleNativeState({ ...snap, trackId: 'C', autoCrossfadedId: 'C' });
  assert.equal(player.current.id, 'A');
  player.handleNativeState(snap);
  player.handleNativeState(snap);
  assert.equal(player.current.id, 'B');
  assert.equal(player.time, 0.04);
  assert.equal(events.filter(([name]) => name === 'trackchange').length, 1);
});

test('native promotion handles not-ready, early telemetry, late ACK and stale snapshots', async (t) => {
  const { player, events } = fixture(t);
  let ack;
  let attempts = 0;
  player.nativeActive = player.nativeWantedPlay = true;
  player.nativeDuration = 20;
  player.nativeTime = 17;
  player.nativeAudio = {
    preload: async () => ({ ok: true }),
    crossfade: async () => {
      if (++attempts === 1) return false;
      return new Promise((resolve) => {
        ack = resolve;
      });
    },
  };
  player.updateNativeCrossfade();
  await new Promise(setImmediate);
  assert.equal(player.current.id, 'A');
  player.updateNativeCrossfade();
  player.handleNativeState({ trackId: 'B', time: 0.02, playing: true, buffered: 20, duration: 20 });
  ack(true);
  await new Promise(setImmediate);
  player.handleNativeState({ trackId: 'A', ended: true });
  assert.equal(player.time, 0.02);
  assert.equal(player.current.id, 'B');
  assert.equal(player.bufferedRanges.end(0), 20);
  assert.equal(player.lastTransition.from.id, 'A');
  assert.deepEqual(events, [
    ['reaction', 'A'],
    ['ended', 'A'],
    ['trackchange', 'B'],
  ]);
});

test('native zero-fade preload follows queue edits and rejects stale replies', async (t) => {
  const { player } = fixture(t);
  player.nativeActive = player.nativeWantedPlay = true;
  player.fadeSeconds = 0;
  player.nativeDuration = 200;
  const requests = [];
  let release;
  player.nativeAudio = {
    preload: async (req) => {
      requests.push(req);
      if (req.trackId === 'B') await new Promise((resolve) => { release = resolve; });
      return { ok: true };
    },
  };
  player.updateNativeCrossfade();
  player.queue.splice(1, 1);
  player.queueChanged();
  release();
  await new Promise(setImmediate);
  assert.deepEqual(requests.map((r) => r.trackId), ['B', '', 'C']);
  assert.notEqual(requests[0].queueToken, requests[2].queueToken);
  assert.equal(player.nativePreloadedId, 'C');
  assert.equal(player.current.id, 'A');
});

test('interruption retries from a backwards seek and ignores stale errors', async (t) => {
  const { player, events } = fixture(t);
  player.nativeAvailable = player.nativeActive = player.nativeWantedPlay = true;
  player.nativeDuration = 180;
  const requests = [];
  player.nativeAudio = {
    seek: async () => {},
    play: async (req) => { requests.push(req); return { ok: true }; },
  };
  player.handleNativeState({ trackId: 'A', time: 40, playing: true, duration: 180 });
  player.seek(12);
  const failure = { trackId: 'A', error: 'STREAM_INTERRUPTED', ended: true };
  player.handleNativeState(failure);
  player.handleNativeState(failure);
  await new Promise(setImmediate);
  assert.deepEqual(requests.map((r) => r.startSec), [12]);
  player.handleNativeState(failure);
  assert.equal(player.mode, 'unavailable');
  assert.equal(player.time, 12);
  assert.equal(player.current.id, 'A');
  assert.deepEqual(events, []);
});

test('only actual listening completes a run and a seek to the end is neutral', (t) => {
  const { player } = fixture(t);
  const reactions = [];
  player.addEventListener('reaction', ({ detail }) => reactions.push(detail));
  player.runId = 'one';
  player.listening.seconds = 2;
  player.audio.currentTime = 20;
  player.finish(true);
  assert.deepEqual(reactions, []);
  player.runId = 'two';
  player.finished = false;
  player.listening.seconds = 17;
  player.tick();
  assert.equal(reactions.length, 0);
  player.finish(true);
  player.finish(true);
  assert.deepEqual(reactions.map((r) => [r.run_id, r.action]), [['two', 'completed']]);
});
