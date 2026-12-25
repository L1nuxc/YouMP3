import test from 'node:test';
import assert from 'node:assert/strict';
import { serializePlayback, parsePlayback } from '../public/playback-session.js';

const remote = (id) => ({
  id: 'dz:' + id,
  title: 'Песня ' + id,
  artist: 'Артист',
  duration_sec: 180,
  stream_url: 'temporary',
  job_id: 'other-profile',
});
const local = (id) => ({ id, source: 'local', _localJob: { file: 'private' }, duration_sec: 40 });
function snapshot(queue, index, originalOrder = queue) {
  return serializePlayback({
    queue,
    index,
    current: queue[index],
    originalOrder,
    time: 19.2,
    shuffle: true,
    repeat: 'all',
  });
}

test('replay occurrence and original shuffle order survive a restart', () => {
  const a = remote(1),
    b = remote(2),
    replay = remote(1);
  const raw = snapshot([a, b, replay], 2, [b, a, replay]);
  assert.ok(!raw.includes('temporary'));
  const session = parsePlayback(raw, [], local);
  assert.equal(session.index, 2);
  assert.equal(session.position, 19.2);
  assert.equal(session.queue[2].job_id, null);
  assert.equal(session.originalOrder[0], session.queue[1]);
  assert.equal(session.originalOrder[2], session.queue[2]);
  assert.equal(session.shuffle, true);
  assert.equal(session.repeat, 'all');
});

test('missing files, trash and tracks from another profile cannot be restored', () => {
  const raw = snapshot([local('x'), local('y'), local('z'), remote(3)], 1);
  assert.ok(!raw.includes('private'));
  const jobs = [
    { id: 'x', status: 'done' },
    { id: 'y', status: 'done', missing: true },
    { id: 'z', status: 'done', deletedAt: 1 },
  ];
  const session = parsePlayback(raw, jobs, (j) => local(j.id));
  assert.deepEqual(
    session.queue.map((t) => t.id),
    ['x', 'dz:3'],
  );
  assert.equal(session.index, 1);
  assert.equal(session.position, 0);
  assert.equal(parsePlayback(snapshot([local('x')], 0), [], local), null);
});

test('corrupt sessions are ignored and very large queues keep the current track', () => {
  for (const raw of ['{', 'null', '{}', '{"version":1,"index":0,"tracks":[{}]}'])
    assert.equal(parsePlayback(raw, [], local), null);
  const large = Array.from({ length: 5000 }, (_, i) => remote(i + 1));
  const raw = snapshot(large, 3000);
  const session = parsePlayback(raw, [], local);
  assert.ok(Buffer.byteLength(raw) < 170 * 1024);
  assert.equal(session.queue[session.index].id, 'dz:3001');
  assert.equal(session.queue[session.index + 1].id, 'dz:3002');
});
