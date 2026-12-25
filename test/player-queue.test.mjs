import test from 'node:test';
import assert from 'node:assert/strict';
import { MusicPlayer } from '../public/ym-player-engine.js';

const song = (id) => ({ id, title: id, duration_sec: 100 });
const ids = (engine) => engine.queue.map((track) => track.id).join('');
function player() {
  const audioEl = Object.assign(new EventTarget(), { currentTime: 19, paused: true });
  const engine = new MusicPlayer({ audioEl });
  engine.queue = [...'ABCDE'].map(song);
  engine.originalOrder = [...engine.queue];
  engine.index = 1;
  return engine;
}

test('manual queue edits preserve the audible track, its time and playback history', () => {
  const engine = player();
  const current = engine.current;
  assert.equal(engine.enqueueTrack(song('D'), true), true);
  assert.equal(engine.enqueueTrack(song('D')), false);
  assert.equal(engine.enqueueTrack(song('B'), true), false);
  assert.equal(engine.enqueueTrack(song('F')), true);
  assert.equal(ids(engine), 'ABDCEF');
  assert.equal(engine.moveQueued(2, 5), true);
  assert.equal(ids(engine), 'ABCEFD');
  assert.equal(engine.removeQueued(3), true);
  assert.equal(ids(engine), 'ABCFD');
  assert.equal(engine.clearUpcoming(), true);
  assert.equal(ids(engine), 'AB');
  assert.equal(engine.undoQueueEdit(), true);
  assert.equal(ids(engine), 'ABCFD');
  assert.equal(engine.undoQueueEdit(), false);
  assert.equal(engine.audio.currentTime, 19);
  assert.equal(engine.current, current);
  assert.equal(engine.index, 1);
});

test('queue edits cannot modify the current track, history or a remote session', () => {
  const engine = player();
  for (const bad of [0, 1, -1, 5, NaN, 2.5]) {
    assert.equal(engine.moveQueued(3, bad), false);
    assert.equal(engine.moveQueued(bad, 3), false);
    assert.equal(engine.removeQueued(bad), false);
  }
  engine.remote = {};
  assert.equal(engine.clearUpcoming(), false);
  assert.equal(engine.enqueueTrack(song('Z')), false);
  assert.equal(ids(engine), 'ABCDE');
});

test('turning shuffle off keeps added tracks and never resurrects removals', () => {
  const engine = player();
  engine.toggleShuffle();
  engine.enqueueTrack(song('F'), true);
  engine.enqueueTrack(song('A'));
  engine.removeQueued(engine.queue.findIndex((t) => t.id === 'C'));
  engine.toggleShuffle();
  assert.equal(ids(engine), 'ABFDEA');
  assert.equal(engine.queueUndo, null);
  engine.toggleShuffle();
  engine.clearUpcoming();
  engine.toggleShuffle();
  assert.equal(ids(engine), 'AB');
});

test('only editing the prepared successor discards its audio, including while paused', () => {
  const engine = player();
  let discarded = 0;
  engine.prepared = { trackId: 'C' };
  engine.cancelCrossfade = () => {
    engine.prepared = undefined;
    discarded++;
  };
  engine.moveQueued(3, 4);
  assert.equal(discarded, 0);
  engine.removeQueued(2);
  assert.equal(discarded, 1);
  assert.equal(engine.current.id, 'B');
});
