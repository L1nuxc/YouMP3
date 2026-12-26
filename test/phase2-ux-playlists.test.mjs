import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { Readable } from 'node:stream';
import { createMusicDb } from '../src/music-db.mjs';
import { createMusicRouter } from '../src/music-routes.mjs';

function mockReq(method, body = null) {
  const raw = body ? [Buffer.from(JSON.stringify(body))] : [];
  const req = Readable.from(raw);
  req.method = method;
  return req;
}

function mockRes() {
  return {
    status: 0,
    headers: {},
    body: Buffer.alloc(0),
    writeHead(s, h = {}) {
      this.status = s;
      this.headers = h;
    },
    end(data) {
      this.body = data ? Buffer.from(data) : Buffer.alloc(0);
    },
    json() {
      return JSON.parse(this.body.toString('utf8'));
    },
  };
}

test('Phase 2.4: playlist reorder, duplicate, playlist_added_at and cover upload/serve/delete', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-p2-pl-'));
  const db = createMusicDb(dir, 'listener');
  const router = createMusicRouter({
    db,
    catalog: {},
    resolver: {},
    lyrics: {},
    jobs: new Map(),
    downloads: dir,
    settings: {},
  });

  try {
    const t1 = { id: 'dz:10', source: 'deezer', deezer_id: 10, title: 'Alpha', artist: 'A' };
    const t2 = { id: 'dz:20', source: 'deezer', deezer_id: 20, title: 'Beta', artist: 'B' };
    const t3 = { id: 'dz:30', source: 'deezer', deezer_id: 30, title: 'Gamma', artist: 'C' };

    const pl = db.createPlaylist({
      title: 'Night Drive',
      description: 'Late synth',
      tracks: [t1, t2, t3],
    });
    assert.equal(pl.tracks.length, 3);
    assert.ok(pl.tracks[0].playlist_added_at > 0);

    // Reorder via PUT /api/music/playlists/:id/tracks/order
    const resOrder = mockRes();
    await router(
      mockReq('PUT', { trackIds: ['dz:30', 'dz:10', 'dz:20'] }),
      resOrder,
      new URL(`http://127.0.0.1/api/music/playlists/${pl.id}/tracks/order`),
    );
    assert.equal(resOrder.status, 200);
    assert.deepEqual(
      resOrder.json().tracks.map((t) => t.id),
      ['dz:30', 'dz:10', 'dz:20'],
    );

    // Duplicate via POST /api/music/playlists/:id/duplicate
    const resDup = mockRes();
    await router(
      mockReq('POST'),
      resDup,
      new URL(`http://127.0.0.1/api/music/playlists/${pl.id}/duplicate`),
    );
    assert.equal(resDup.status, 201);
    const dup = resDup.json();
    assert.equal(dup.title, 'Night Drive (копия)');
    assert.equal(dup.description, 'Late synth');
    assert.deepEqual(
      dup.tracks.map((t) => t.id),
      ['dz:30', 'dz:10', 'dz:20'],
    );

    // Upload tiny 1x1 PNG cover
    const tinyPng =
      'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
    const resCover = mockRes();
    await router(
      mockReq('POST', { dataUrl: tinyPng }),
      resCover,
      new URL(`http://127.0.0.1/api/music/playlists/${pl.id}/cover`),
    );
    assert.equal(resCover.status, 200);
    const coverUrl = resCover.json().cover_url;
    assert.match(coverUrl, /^\/api\/music\/playlist-cover\/[a-zA-Z0-9_-]+\.png\?v=\d+$/);

    // Serve the uploaded cover
    const resServe = mockRes();
    await router(mockReq('GET'), resServe, new URL(`http://127.0.0.1${coverUrl}`));
    assert.equal(resServe.status, 200);
    assert.equal(resServe.headers['Content-Type'], 'image/png');
    assert.ok(resServe.body.length > 0);

    // Reject path traversal
    const resBad = mockRes();
    await router(
      mockReq('GET'),
      resBad,
      new URL('http://127.0.0.1/api/music/playlist-cover/..%2Fsecret.png'),
    );
    assert.equal(resBad.status, 404);

    // Reject invalid MIME
    const resBadMime = mockRes();
    await router(
      mockReq('POST', { dataUrl: 'data:text/html;base64,PHNjcmlwdD4=' }),
      resBadMime,
      new URL(`http://127.0.0.1/api/music/playlists/${pl.id}/cover`),
    );
    assert.equal(resBadMime.status, 400);

    // Delete cover
    const resDelCover = mockRes();
    await router(
      mockReq('DELETE'),
      resDelCover,
      new URL(`http://127.0.0.1/api/music/playlists/${pl.id}/cover`),
    );
    assert.equal(resDelCover.status, 200);
    assert.equal(resDelCover.json().cover_url, '');
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});
