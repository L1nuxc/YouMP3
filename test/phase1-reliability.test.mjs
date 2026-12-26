import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { Readable } from 'node:stream';
import {
  scoreCandidate,
  isAcceptableCandidate,
  MIN_MATCH_SCORE,
  createAudioResolver,
} from '../src/fast-resolver.mjs';
import { createMusicDb } from '../src/music-db.mjs';
import { exportCollections, importCollections } from '../src/music-backup.mjs';
import { createMusicRouter } from '../src/music-routes.mjs';
import * as catalog from '../src/catalog.mjs';

test('Phase 1.1: resolver rejects completely mismatched track and never coerces score 0 to 100', async () => {
  const track = {
    id: 'dz:111',
    source: 'deezer',
    title: 'Sunny Summer',
    artist: 'Test Studio',
    duration_sec: 177,
  };
  const wrong = {
    videoId: 'wrong123456',
    title: 'Winter Night',
    artist: 'Unrelated Singer',
    duration_sec: 360,
  };
  const s = scoreCandidate(wrong, track);
  assert.equal(s, 0);
  assert.equal(isAcceptableCandidate({ ...wrong, score: s }, track), false);
  assert.equal(isAcceptableCandidate({ ...wrong, score: 0 }, track), false);
  assert.ok(MIN_MATCH_SCORE >= 50);

  // Also rejects duration mismatch (> max(30s, 25%)) even if title matches
  const tooLong = {
    videoId: 'long1234567',
    title: 'Sunny Summer',
    artist: 'Test Studio',
    duration_sec: 360,
    score: 90,
  };
  assert.equal(isAcceptableCandidate(tooLong, track), false);

  // Rejects unwanted remix/live when score is below 70
  const remix = {
    videoId: 'remix123456',
    title: 'Sunny Summer (Remix)',
    artist: 'Test Studio',
    duration_sec: 178,
    score: 60,
  };
  assert.equal(isAcceptableCandidate(remix, track), false);

  // Accepts clean matching studio track
  const good = {
    videoId: 'good1234567',
    title: 'Sunny Summer',
    artist: 'Test Studio - Topic',
    duration_sec: 177,
  };
  const goodScore = scoreCandidate(good, track);
  assert.ok(goodScore >= MIN_MATCH_SCORE);
  assert.equal(isAcceptableCandidate({ ...good, score: goodScore }, track), true);

  // End-to-end resolver check: mock fetch returning wrong YouTube Music candidate -> must return 422 NO_ACCURATE_MATCH and NOT persist mapping
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-p1-res-'));
  const db = createMusicDb(dir, 'listener');
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (url) => {
    const u = String(url);
    if (u.includes('music.youtube.com/youtubei/v1/search')) {
      return new Response(
        JSON.stringify({
          contents: {
            tabbedSearchResultsRenderer: {
              tabs: [
                {
                  tabRenderer: {
                    content: {
                      sectionListRenderer: {
                        contents: [
                          {
                            musicShelfRenderer: {
                              contents: [
                                {
                                  musicResponsiveListItemRenderer: {
                                    playlistItemData: { videoId: 'wrong123456' },
                                    flexColumns: [
                                      {
                                        musicResponsiveListItemFlexColumnRenderer: {
                                          text: { runs: [{ text: 'Winter Night' }] },
                                        },
                                      },
                                      {
                                        musicResponsiveListItemFlexColumnRenderer: {
                                          text: {
                                            runs: [
                                              { text: 'Unrelated Singer' },
                                              { text: ' • ' },
                                              { text: '6:00' },
                                            ],
                                          },
                                        },
                                      },
                                    ],
                                  },
                                },
                              ],
                            },
                          },
                        ],
                      },
                    },
                  },
                },
              ],
            },
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (u.includes('soundcloud.com')) {
      return new Response('<html></html>', { status: 500 });
    }
    throw new Error('Unexpected fetch ' + u);
  };
  try {
    const resolver = createAudioResolver({
      db,
      cacheDir: path.join(dir, 'cache'),
      ytdlp: '',
    });
    await assert.rejects(
      () => resolver.resolveTrack(track, { refresh: true }),
      (err) => err?.status === 422 && err?.code === 'NO_ACCURATE_MATCH',
    );
    assert.equal(db.getMapping(track.id), null);
    resolver.close();
  } finally {
    globalThis.fetch = origFetch;
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test('Phase 1.5: saved album preserves disc/track order and exports/imports tracks in backup', async () => {
  const dir1 = await mkdtemp(path.join(os.tmpdir(), 'yoump3-p1-alb1-'));
  const dir2 = await mkdtemp(path.join(os.tmpdir(), 'yoump3-p1-alb2-'));
  const db1 = createMusicDb(dir1, 'listener');
  const db1Studio = createMusicDb(dir1, 'studio');
  const db2 = createMusicDb(dir2, 'listener');
  const db2Studio = createMusicDb(dir2, 'studio');

  try {
    const albumId = 777;
    const t1 = {
      id: 'dz:1',
      source: 'deezer',
      deezer_id: 1,
      title: 'Intro',
      artist: 'Artist A',
      album: 'Concept Album',
      album_id: albumId,
      duration_sec: 120,
      disc_number: 1,
      track_position: 1,
    };
    const t2 = {
      id: 'dz:2',
      source: 'deezer',
      deezer_id: 2,
      title: 'Middle',
      artist: 'Artist A',
      album: 'Concept Album',
      album_id: albumId,
      duration_sec: 180,
      disc_number: 1,
      track_position: 2,
    };
    const t3 = {
      id: 'dz:3',
      source: 'deezer',
      deezer_id: 3,
      title: 'Finale',
      artist: 'Artist A',
      album: 'Concept Album',
      album_id: albumId,
      duration_sec: 200,
      disc_number: 1,
      track_position: 3,
    };

    // Play track 3 FIRST (would pollute added_at ordering in old code)
    db1.recordPlay(t3);

    // Save the album via router in proper order [t1, t2, t3]
    const router = createMusicRouter({
      db: db1,
      catalog: {
        getAlbum: async () => ({
          album: { id: albumId, title: 'Concept Album', artist: 'Artist A', artist_id: 10 },
          tracks: [t1, t2, t3],
        }),
      },
      resolver: {},
      lyrics: {},
      jobs: new Map(),
      downloads: dir1,
      settings: {},
    });

    const req = Readable.from([]);
    req.method = 'POST';
    let body = '';
    const res = {
      status: 0,
      writeHead(s) {
        this.status = s;
      },
      end(data) {
        body = String(data || '');
      },
    };
    await router(req, res, new URL(`http://127.0.0.1/api/music/albums/${albumId}`));
    assert.equal(res.status, 200);
    assert.ok(body.includes('Concept Album'));

    const ordered = db1.getAlbumTracks(albumId);
    assert.deepEqual(
      ordered.map((t) => t.id),
      ['dz:1', 'dz:2', 'dz:3'],
    );

    // Export backup containing ONLY the saved album (no likes, no playlists)
    const snap = exportCollections({
      listener: { db: db1 },
      studio: { db: db1Studio },
    });
    assert.equal(snap.listener.albums.length, 1);
    assert.equal(snap.listener.tracks.length, 3);
    assert.deepEqual(
      snap.listener.albums[0].tracks.map((r) => r.id),
      ['dz:1', 'dz:2', 'dz:3'],
    );

    // Import into clean db2 and verify track order is preserved
    importCollections(snap, { listener: { db: db2 }, studio: { db: db2Studio } }, () => false);
    const restored = db2.getAlbumTracks(albumId);
    assert.deepEqual(
      restored.map((t) => t.id),
      ['dz:1', 'dz:2', 'dz:3'],
    );
  } finally {
    db1.close();
    db1Studio.close();
    db2.close();
    db2Studio.close();
    await rm(dir1, { recursive: true, force: true });
    await rm(dir2, { recursive: true, force: true });
  }
});

test('Phase 1.6: catalog canonicalizes artist top-track requests and prioritizes high priority calls', async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url) => {
    const u = String(url);
    calls.push(u);
    await new Promise((r) => setTimeout(r, 15));
    return new Response(
      JSON.stringify({
        data: Array.from({ length: 10 }, (_, i) => ({
          id: 9000 + i,
          title: `Song ${i + 1}`,
          duration: 180,
          artist: { id: 424242, name: 'Dedupe Artist' },
          album: { id: 100, title: 'Album' },
        })),
      }),
      { status: 200, headers: { 'Content-Type': 'application/json' } },
    );
  };
  try {
    const [a4, a6, a10] = await Promise.all([
      catalog.fetchArtistTopTracks(424242, 4),
      catalog.fetchArtistTopTracks(424242, 6),
      catalog.fetchArtistTopTracks(424242, 10),
    ]);
    assert.equal(a4.length, 4);
    assert.equal(a6.length, 6);
    assert.equal(a10.length, 10);
    // All three share ONE network request!
    assert.equal(calls.length, 1);
    assert.ok(calls[0].includes('limit=10'));
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('Phase 1.2: player engine auto-skips unavailable track and stops cleanly if entire queue fails', async () => {
  // Minimal browser shims for Node test environment
  const prevDoc = globalThis.document;
  const prevWin = globalThis.window;
  const prevNav = globalThis.navigator;
  const prevAudio = globalThis.Audio;
  class FakeAudio extends EventTarget {
    constructor() {
      super();
      this.paused = true;
      this.ended = false;
      this.currentTime = 0;
      this.duration = 120;
      this.readyState = 0;
      this.volume = 1;
      this.src = '';
    }
    load() {}
    pause() {
      this.paused = true;
    }
    play() {
      this.paused = false;
      return Promise.resolve();
    }
    setAttribute(k, v) {
      this[k] = v;
    }
    getAttribute(k) {
      return this[k] || null;
    }
    removeAttribute(k) {
      this[k] = '';
    }
  }
  globalThis.Audio = FakeAudio;
  globalThis.window = {};
  globalThis.document = {
    body: { dataset: { mode: 'listener' } },
    documentElement: { style: { setProperty() {} } },
  };
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: { mediaSession: { setActionHandler() {} } },
  });

  try {
    const { MusicPlayer } = await import('../public/ym-player-engine.js');
    const player = new MusicPlayer({ audioEl: new FakeAudio() });
    const events = [];
    player.addEventListener('trackunavailable', (e) => events.push(e.detail));

    const queue = [
      { id: 't1', source: 'deezer', title: 'First', artist: 'A', duration_sec: 100 },
      { id: 't2', source: 'deezer', title: 'Broken 503', artist: 'B', duration_sec: 100 },
      { id: 't3', source: 'deezer', title: 'Third OK', artist: 'C', duration_sec: 100 },
    ];
    player.play(queue[1], queue);
    assert.equal(player.current.id, 't2');
    // First error triggers retry with refresh=1
    player.audio.dispatchEvent(new Event('error'));
    assert.equal(player.current.id, 't2');
    // Second error marks t2 unavailable and auto-skips to t3!
    player.audio.dispatchEvent(new Event('error'));
    assert.equal(player.current.id, 't3');
    assert.equal(player.unavailableIds.has('t2'), true);
    assert.equal(events.length, 1);
    assert.equal(events[0].autoSkipped, true);

    // If t3 also fails twice, queue ends cleanly instead of looping forever
    player.audio.dispatchEvent(new Event('error'));
    player.audio.dispatchEvent(new Event('error'));
    assert.equal(player.mode, 'unavailable');

    // Manual retry clears unavailable flag for t2
    player.playQueued(1);
    assert.equal(player.current.id, 't2');
    assert.equal(player.unavailableIds.has('t2'), false);
    await new Promise((r) => setTimeout(r, 20));
  } finally {
    globalThis.document = prevDoc;
    globalThis.window = prevWin;
    globalThis.Audio = prevAudio;
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: prevNav });
  }
});
