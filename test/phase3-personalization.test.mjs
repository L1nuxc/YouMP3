import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { Readable } from 'node:stream';
import { createMusicDb } from '../src/music-db.mjs';
import { createMusicRouter } from '../src/music-routes.mjs';
import * as catalog from '../src/catalog.mjs';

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
    body: '',
    writeHead(s, h = {}) {
      this.status = s;
      this.headers = h;
    },
    end(d) {
      this.body = String(d || '');
    },
    json() {
      return JSON.parse(this.body);
    },
  };
}

test('Phase 3.1: behavioral profile penalizes early skips, rewards completions, and excludes dislikes', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-p3-prof-'));
  const db = createMusicDb(dir, 'listener');
  let capturedProfile = null;
  const router = createMusicRouter({
    db,
    catalog: {
      getPersonalWave: async (profile, opts) => {
        capturedProfile = profile;
        return { mood: opts.mood, tracks: [] };
      },
    },
    resolver: {},
    lyrics: {},
    jobs: new Map(),
    downloads: dir,
    settings: {},
  });

  try {
    // Follow Artist A (+7)
    db.followArtist({ id: 1001, name: 'Followed Artist' });

    // Early-skip Artist B three times (-3 * 3 = -9 -> excluded from seedArtists!)
    for (let i = 1; i <= 3; i++) {
      db.recordPlay(
        {
          id: `dz:b${i}`,
          source: 'deezer',
          deezer_id: 200 + i,
          title: `Skip Track ${i}`,
          artist: 'Skipped Artist',
          artist_id: 2002,
          duration_sec: 180,
        },
        { durationPlayedSec: 3, trackDurationSec: 180, outcome: 'early_skip' },
      );
    }

    // Complete Artist C track twice (2 + 3 = +5)
    const cTrack = {
      id: 'dz:c1',
      source: 'deezer',
      deezer_id: 301,
      title: 'Loved Track',
      artist: 'Completed Artist',
      artist_id: 3003,
      duration_sec: 200,
    };
    db.recordPlay(cTrack, { durationPlayedSec: 195, trackDurationSec: 200, outcome: 'completed' });
    db.recordPlay(cTrack, { durationPlayedSec: 199, trackDurationSec: 200, outcome: 'completed' });

    // Dislike a track and an artist via HTTP API
    const r1 = mockRes();
    await router(
      mockReq('POST', { kind: 'track', track: { id: 'dz:bad1', title: 'Bad Song', artist: 'X' } }),
      r1,
      new URL('http://127.0.0.1/api/music/dislikes'),
    );
    assert.equal(r1.status, 200);

    const r2 = mockRes();
    await router(
      mockReq('POST', { kind: 'artist', artist: { id: 4004, name: 'Blocked Artist' } }),
      r2,
      new URL('http://127.0.0.1/api/music/dislikes'),
    );
    assert.equal(r2.status, 200);

    // Query wave endpoint so router builds profile
    const rWave = mockRes();
    await router(
      mockReq('GET'),
      rWave,
      new URL('http://127.0.0.1/api/catalog/wave?mood=mix&exclude=dz:skip'),
    );
    assert.equal(rWave.status, 200);
    assert.ok(capturedProfile);

    const seedIds = capturedProfile.seedArtists.map((a) => a.id);
    assert.ok(seedIds.includes(1001), 'followed artist must be seeded');
    assert.ok(seedIds.includes(3003), 'completed artist must be seeded');
    assert.equal(seedIds.includes(2002), false, 'repeatedly early-skipped artist must be excluded');
    assert.equal(
      capturedProfile.seedArtists[0].id,
      1001,
      'followed artist (+7) outranks completed (+5)',
    );
    assert.deepEqual(capturedProfile.dislikedTrackIds, ['dz:bad1']);
    assert.deepEqual(capturedProfile.dislikedArtistIds, [4004]);

    // Outcome update on started play updates latest row in-place instead of duplicating
    const histBefore = db.getHistory(50).length;
    db.recordPlay({
      id: 'dz:u1',
      source: 'deezer',
      title: 'Updating',
      artist: 'U',
      artist_id: 5005,
    });
    assert.equal(db.getHistory(50).length, histBefore + 1);
    db.recordPlayOutcome('dz:u1', {
      durationPlayedSec: 170,
      trackDurationSec: 180,
      outcome: 'completed',
    });
    assert.equal(db.getHistory(50).length, histBefore + 1);
    assert.equal(db.getHistory(1)[0].outcome, 'completed');

    // Remove dislike via DELETE
    const rDel = mockRes();
    await router(
      mockReq('DELETE'),
      rDel,
      new URL('http://127.0.0.1/api/music/dislikes/' + encodeURIComponent('track:dz:bad1')),
    );
    assert.equal(rDel.status, 200);
    assert.equal(db.getDislikes().length, 1);
    assert.ok(db.getTombstones().some((t) => t.collection === 'dislikes'));
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test('Phase 3.2: getPersonalWave excludes disliked tracks, disliked artists, and anti-repeat window', async () => {
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (url) => {
    const u = String(url);
    if (u.includes('/related')) {
      return new Response(JSON.stringify({ data: [] }), { status: 200 });
    }
    const idMatch = u.match(/\/artist\/(\d+)\/top/);
    const aid = idMatch ? Number(idMatch[1]) : 99;
    return new Response(
      JSON.stringify({
        data: [
          {
            id: aid * 10 + 1,
            title: `Track A of ${aid}`,
            duration: 180,
            artist: { id: aid, name: `Artist ${aid}` },
            album: { id: aid, title: 'Alb' },
          },
          {
            id: aid * 10 + 2,
            title: `Track B of ${aid}`,
            duration: 180,
            artist: { id: aid, name: `Artist ${aid}` },
            album: { id: aid, title: 'Alb' },
          },
        ],
      }),
      { status: 200, headers: { 'Content-Type': 'application/json' } },
    );
  };

  try {
    const res = await catalog.getPersonalWave(
      {
        seedArtists: [
          { id: 100, name: 'Good', weight: 7 },
          { id: 200, name: 'Blocked', weight: 7 },
        ],
        dislikedTrackIds: ['dz:1001'],
        dislikedArtistIds: [200],
        recentTrackIds: [],
        likedTrackIds: [],
      },
      { excludeIds: ['dz:1002'], mood: 'familiar' },
    );
    assert.equal(res.mood, 'familiar');
    assert.equal(
      res.tracks.some((t) => t.artist_id === 200),
      false,
    );
    assert.equal(
      res.tracks.some((t) => t.id === 'dz:1001'),
      false,
    );
    assert.equal(
      res.tracks.some((t) => t.id === 'dz:1002'),
      false,
    );
  } finally {
    globalThis.fetch = origFetch;
  }
});
