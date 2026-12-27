import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createMusicDb } from '../src/music-db.mjs';
import {
  createFirebaseSync,
  parseFirebaseConfig,
  toFirestoreValue,
  fromFirestoreValue,
  toFirestoreDoc,
  fromFirestoreDoc,
} from '../src/firebase-sync.mjs';

test('Phase 4.1: parseFirebaseConfig accepts raw JSON and pasted JS snippet, rejects invalid configs', () => {
  const fromJson = parseFirebaseConfig(
    JSON.stringify({
      apiKey: 'AIzaTest123',
      authDomain: 'demo.firebaseapp.com',
      projectId: 'demo-proj',
      appId: '1:123:web:abc',
    }),
  );
  assert.equal(fromJson.projectId, 'demo-proj');
  assert.equal(fromJson.apiKey, 'AIzaTest123');

  const snippet = `
    // Paste directly from Firebase Console
    const firebaseConfig = {
      apiKey: "AIzaSnippetKey",
      authDomain: "my-app.firebaseapp.com",
      projectId: "my-app-id",
      storageBucket: "my-app.appspot.com",
      messagingSenderId: "99887766",
      appId: "1:9988:web:xyz"
    };
  `;
  const fromSnippet = parseFirebaseConfig(snippet);
  assert.equal(fromSnippet.apiKey, 'AIzaSnippetKey');
  assert.equal(fromSnippet.authDomain, 'my-app.firebaseapp.com');
  assert.equal(fromSnippet.projectId, 'my-app-id');

  assert.throws(() => parseFirebaseConfig('{}'), /apiKey/);
  assert.throws(() => parseFirebaseConfig('not a config'), /firebaseConfig/);
});

test('Phase 4.2: Firestore value serializer round-trips nested tracks, arrays, ints, bools, nulls', () => {
  const payload = {
    id: 'pl-1',
    title: 'My List',
    trackIds: ['dz:1', 'dz:2'],
    tracks: [{ id: 'dz:1', durationSec: 185.5, artistId: 42 }],
    isFavorite: true,
    deletedAt: null,
  };
  const doc = toFirestoreDoc(payload);
  const back = fromFirestoreDoc({ name: 'projects/p/documents/users/u/playlists/pl-1', ...doc });
  assert.equal(back._docId, 'pl-1');
  assert.equal(back.id, 'pl-1');
  assert.equal(back.isFavorite, true);
  assert.equal(back.deletedAt, null);
  assert.deepEqual(back.trackIds, ['dz:1', 'dz:2']);
  assert.equal(back.tracks[0].artistId, 42);
  assert.equal(back.tracks[0].durationSec, 185.5);
  assert.deepEqual(fromFirestoreValue(toFirestoreValue([1, 'two', false])), [1, 'two', false]);
});

test('Phase 4.3: Google auth state nonce validation & bidirectional LWW/tombstone sync merge', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-p4-sync-'));
  const db = createMusicDb(dir, 'listener');

  // In-memory mock Firestore store keyed by full URL path
  const remoteStore = new Map();
  let refreshedToken = false;
  let tokenExpiredOnce = false;

  const mockFetch = async (url, options = {}) => {
    const u = new URL(String(url));
    if (u.hostname === 'securetoken.googleapis.com') {
      refreshedToken = true;
      return new Response(
        JSON.stringify({
          id_token: 'fresh-id-token',
          refresh_token: 'ref-1',
          expires_in: '3600',
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (u.hostname === 'firestore.googleapis.com') {
      if (!tokenExpiredOnce) {
        tokenExpiredOnce = true;
        return new Response('Unauthorized', { status: 401 });
      }
      const method = options.method || 'GET';
      const relPath = u.pathname;
      if (method === 'PATCH') {
        const body = JSON.parse(options.body);
        remoteStore.set(relPath, { name: relPath, fields: body.fields });
        return new Response(JSON.stringify({ name: relPath, fields: body.fields }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (method === 'GET') {
        const prefix = relPath + '/';
        const docs = [];
        for (const [k, v] of remoteStore) {
          if (k.startsWith(prefix) && !k.slice(prefix.length).includes('/')) {
            docs.push(v);
          }
        }
        return new Response(JSON.stringify({ documents: docs }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
    }
    throw new Error('Unexpected URL: ' + url);
  };

  try {
    const sync = createFirebaseSync({ downloadsDir: dir, db, fetchImpl: mockFetch });
    sync.saveConfig({
      apiKey: 'AIzaMock',
      authDomain: 'mock.firebaseapp.com',
      projectId: 'mock-proj',
    });

    // Seed local favorite and local playlist
    const localTrack = {
      id: 'dz:local1',
      source: 'deezer',
      deezer_id: 1,
      title: 'Local Fav',
      artist: 'Artist L',
    };
    db.upsertTrack(localTrack);
    db.setFavorite('dz:local1', true);

    // Seed remote favorite (from "Android")
    const base = '/v1/projects/mock-proj/databases/(default)/documents/users/uid-123';
    const remoteFavDoc = toFirestoreDoc({
      trackId: 'dz:android1',
      title: 'Android Fav',
      artist: 'Artist A',
      artistId: 77,
      album: 'Mobile Alb',
      albumId: 88,
      durationSec: 210,
      coverUrl: '',
      source: 'deezer',
      sourceUrl: '',
      isFavorite: true,
      addedAt: Date.now(),
      updatedAt: Date.now(),
      deletedAt: null,
    });
    remoteStore.set(`${base}/favorites/dz_android1`, {
      name: `${base}/favorites/dz_android1`,
      fields: remoteFavDoc.fields,
    });

    // Seed remote playlist with explicit ID (from "Android")
    const remotePlDoc = toFirestoreDoc({
      id: 'android-pl-1',
      title: 'From Android',
      description: 'Roadtrip',
      coverUrl: '',
      trackIds: ['dz:android1'],
      tracks: [
        {
          id: 'dz:android1',
          title: 'Android Fav',
          artist: 'Artist A',
          artistId: 77,
          album: 'Mobile Alb',
          albumId: 88,
          durationSec: 210,
          coverUrl: '',
          source: 'deezer',
          sourceUrl: '',
        },
      ],
      createdAt: Date.now(),
      updatedAt: Date.now(),
      deletedAt: null,
    });
    remoteStore.set(`${base}/playlists/android-pl-1`, {
      name: `${base}/playlists/android-pl-1`,
      fields: remotePlDoc.fields,
    });

    // Seed local lyrics offset and remote lyrics offset (from "Android")
    db.setLyricsOffset('dz:local1', 1500, Date.now());
    const remoteOffsetDoc = toFirestoreDoc({
      trackId: 'dz:android1',
      offsetMs: -1000,
      updatedAt: Date.now(),
    });
    remoteStore.set(`${base}/lyricsOffsets/dz_android1`, {
      name: `${base}/lyricsOffsets/dz_android1`,
      fields: remoteOffsetDoc.fields,
    });

    // Reject invalid nonce
    await assert.rejects(
      () =>
        sync.completeGoogleLogin({
          state: 'bad-nonce',
          uid: 'uid-123',
          idToken: 'tok',
          refreshToken: 'ref-1',
        }),
      (err) => err.status === 403,
    );

    // Valid login triggers initial merge sync (and tests 401 -> token refresh retry!)
    const nonce = sync.createAuthState();
    const state = await sync.completeGoogleLogin({
      state: nonce,
      uid: 'uid-123',
      email: 'user@example.com',
      displayName: 'Test User',
      photoURL: '',
      idToken: 'old-tok',
      refreshToken: 'ref-1',
      expiresIn: 3600,
    });
    assert.equal(state.signedIn, true);
    assert.equal(state.status, 'synced');
    assert.equal(refreshedToken, true, 'must refresh token after 401');

    // Reusing consumed nonce must fail
    await assert.rejects(
      () =>
        sync.completeGoogleLogin({
          state: nonce,
          uid: 'uid-123',
          idToken: 'tok',
          refreshToken: 'ref-1',
        }),
      (err) => err.status === 403,
    );

    // Both local & remote favorites merged
    const favIds = db.getFavorites().map((t) => t.id);
    assert.ok(favIds.includes('dz:local1'), 'kept local fav');
    assert.ok(favIds.includes('dz:android1'), 'pulled remote fav');
    assert.ok(remoteStore.has(`${base}/favorites/dz_local1`), 'pushed local fav to remote');

    // Remote playlist kept its exact ID across devices
    assert.ok(db.getPlaylist('android-pl-1'), 'remote playlist ID preserved locally');

    // Lyrics sync offsets merged bidirectionally (PC <-> Android)
    assert.equal(
      db.getLyricsOffset('dz:android1')?.offset_ms,
      -1000,
      'pulled remote lyrics offset',
    );
    const pushedOffset = fromFirestoreDoc(remoteStore.get(`${base}/lyricsOffsets/dz_local1`));
    assert.equal(pushedOffset?.offsetMs, 1500, 'pushed local lyrics offset to Firestore');

    // Delete local favorite -> tombstone propagates to remote on next sync
    db.setFavorite('dz:local1', false);
    await sync.syncNow();
    const pushedDel = fromFirestoreDoc(remoteStore.get(`${base}/favorites/dz_local1`));
    assert.ok(pushedDel.deletedAt > 0, 'tombstone propagated to Firestore');
    assert.equal(pushedDel.isFavorite, false);
    assert.equal(
      db.getFavorites().some((t) => t.id === 'dz:local1'),
      false,
      'deleted favorite must not resurrect',
    );

    // Delete playlist -> tombstone propagates to remote on next sync
    db.deletePlaylist('android-pl-1');
    await sync.syncNow();
    const pushedPlDel = fromFirestoreDoc(remoteStore.get(`${base}/playlists/android-pl-1`));
    assert.ok(pushedPlDel.deletedAt > 0, 'playlist tombstone propagated');
    assert.equal(db.getPlaylist('android-pl-1'), null);

    sync.stopTimers();
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});
