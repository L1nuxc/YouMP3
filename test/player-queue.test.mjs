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

test('batch enqueue ignores duplicate selections and a no-op keeps Wave active', () => {
  const engine = player();
  engine.context = 'wave';
  const original = engine.queue;
  assert.equal(engine.enqueueTracks([song('B'), null, {}]), 0);
  assert.equal(engine.context, 'wave');
  assert.equal(engine.queue, original);
  assert.equal(engine.enqueueTracks([song('E'), song('F'), song('E'), song('B')], true), 2);
  assert.equal(engine.context, 'wave');
  assert.equal(engine.queue[2].manualQueueEntry, true);
  assert.equal(ids(engine), 'ABEFCD');
  assert.equal(engine.undoQueueEdit(), true);
  assert.equal(ids(engine), 'ABCDE');
});

test('filter changes keep manual picks, current audio and the wave session', () => {
  const engine = player();
  engine.context = 'wave';
  const current = engine.current;
  assert.ok(engine.enqueueTrack(song('F'), true));
  engine.resetWaveRecommendations();
  assert.equal(ids(engine), 'ABF');
  assert.equal(engine.current, current);
  assert.equal(engine.audio.currentTime, 19);
  assert.equal(engine.context, 'wave');
  assert.equal(engine.appendWaveTracks([song('F'), song('G')]), 1);
  assert.equal(ids(engine), 'ABFG');
});

test('batch enqueue under shuffle keeps the history and current track in original order', () => {
  const engine = player();
  const [history, current] = engine.queue;
  engine.toggleShuffle();
  engine.enqueueTracks([song('A'), song('B'), song('C')], true);
  assert.ok(engine.originalOrder.includes(history));
  assert.ok(engine.originalOrder.includes(current));
  assert.equal(engine.originalOrder.length, engine.queue.length);
  assert.equal(engine.current, current);
  engine.toggleShuffle();
  assert.equal(ids(engine), 'ABACDE');
});

test('shuffle publishes a new queue snapshot for the open queue panel', () => {
  const engine = player();
  const before = engine.queue;
  engine.toggleShuffle();
  assert.notEqual(engine.queue, before);
  assert.equal(before.map((t) => t.id).join(''), 'ABCDE');
  assert.equal(engine.current, before[1]);
});

test('invalid seek cannot poison a restored position or reach a remote player', () => {
  const engine = player();
  engine.restoredPosition = 12;
  for (const bad of [NaN, Infinity, -Infinity, undefined]) engine.seek(bad);
  assert.equal(engine.restoredPosition, 12);
  engine.remote = {};
  engine.remoteControl = () => assert.fail('invalid seek was forwarded');
  engine.seek(NaN);
});

test('native seek lock is released before accepting the next track clock', () => {
  const engine = player();
  engine.nativeActive = true;
  engine.seek(76);
  assert.equal(engine.nativeSeekTarget, 76);
  engine.clearSeek();
  engine.index++;
  engine.handleNativeState({ trackId: 'C', time: 0.4, duration: 100, playing: false });
  assert.equal(engine.nativeTime, 0.4);
});

test('repeated volume at the same level causes no native or UI traffic', () => {
  const engine = player();
  let changes = 0;
  let writes = 0;
  engine.nativeAvailable = true;
  engine.nativeAudio = { setVolume: async () => ++writes };
  engine.addEventListener('change', () => ++changes);
  engine.setVolume(0.37);
  for (let i = 0; i < 100; i++) engine.setVolume(0.37);
  assert.equal(changes, 1);
  assert.equal(writes, 1);
});
