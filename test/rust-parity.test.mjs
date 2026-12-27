import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn, execFileSync } from 'node:child_process';
import { mkdtemp, rm, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createMusicDb } from '../src/music-db.mjs';

const rustServerBin = path.resolve('src-tauri/target/debug/yoump3-server.exe');
const ffmpeg = path.resolve('tools/ffmpeg.exe');

async function startRustServer(downloadsDir) {
  const child = spawn(rustServerBin, [], {
    env: {
      ...process.env,
      PORT: '0',
      YOUMP3_DOWNLOADS: downloadsDir,
      FFMPEG_PATH: ffmpeg,
      YTDLP_PATH: path.resolve('tools/yt-dlp.exe'),
    },
    windowsHide: true,
  });
  let stderr = '';
  child.stderr.on('data', (b) => {
    stderr += b.toString();
  });
  const baseUrl = await new Promise((resolve, reject) => {
    let out = '';
    const timer = setTimeout(() => {
      child.kill();
      reject(new Error('Rust server start timeout. stderr: ' + stderr));
    }, 10000);
    child.stdout.on('data', (b) => {
      out += b.toString();
      const m = out.match(/http:\/\/127\.0\.0\.1:\d+/);
      if (m) {
        clearTimeout(timer);
        resolve(m[0]);
      }
    });
    child.once('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`Rust server exited early (${code}). stderr: ${stderr}`));
    });
  });
  return {
    baseUrl,
    stop: async () => {
      if (child.exitCode === null) {
        child.kill();
        await new Promise((r) => child.once('close', r));
      }
    },
  };
}

test('Rust backend opens existing Node SQLite databases and preserves listener/studio isolation', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'yoump3-rust-compat-'));
  try {
    // Seed both SQLite databases using the original Node.js music-db.mjs
    const listenerDb = createMusicDb(dir, 'listener');
    listenerDb.upsertTrack({
      id: 'dz:1001',
      source: 'deezer',
      deezer_id: 1001,
      title: 'Группа крови',
      artist: 'Кино',
      artist_id: 4505880,
      album: 'Группа крови',
      album_id: 9001,
      duration_sec: 285,
    });
    listenerDb.setFavorite('dz:1001', true);
    listenerDb.createPlaylist({ title: 'Легенды', trackIds: ['dz:1001'] });
    listenerDb.followArtist({ artist_id: 4505880, name: 'Кино' });
    listenerDb.saveAlbum({
      album_id: 9001,
      title: 'Группа крови',
      artist: 'Кино',
      artist_id: 4505880,
    });
    listenerDb.setAlbumTracks(9001, [{ id: 'dz:1001', title: 'Группа крови', artist: 'Кино' }]);
    listenerDb.dislikeTrack({ id: 'dz:9999', title: 'Skip Me', artist: 'Nope' });
    listenerDb.close();

    const studioDb = createMusicDb(dir, 'studio');
    studioDb.upsertTrack({
      id: 'dz:2002',
      source: 'deezer',
      deezer_id: 2002,
      title: 'Studio Reference',
      artist: 'Producer',
      duration_sec: 180,
    });
    studioDb.setFavorite('dz:2002', true);
    studioDb.close();

    const srv = await startRustServer(dir);
    try {
      const libListener = await (await fetch(`${srv.baseUrl}/api/music/library`)).json();
      assert.equal(libListener.favorites.length, 1);
      assert.equal(libListener.favorites[0].id, 'dz:1001');
      assert.equal(libListener.playlists.length, 1);
      assert.equal(libListener.playlists[0].title, 'Легенды');
      assert.equal(libListener.playlists[0].tracks.length, 1);
      assert.equal(libListener.followedArtists[0].artist_id, 4505880);
      assert.equal(libListener.savedAlbums[0].album_id, 9001);
      assert.equal(libListener.dislikes[0].item_key, 'track:dz:9999');

      const libStudio = await (
        await fetch(`${srv.baseUrl}/api/music/library`, {
          headers: { 'x-yoump3-mode': 'studio' },
        })
      ).json();
      assert.equal(libStudio.favorites.length, 1);
      assert.equal(libStudio.favorites[0].id, 'dz:2002');
      assert.equal(libStudio.playlists.length, 0);
    } finally {
      await srv.stop();
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('Rust backend full API contract parity: static assets, music library, auth, studio import/wave/DSP analyze/trim/range', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'yoump3-rust-api-'));
  const wavPath = path.join(dir, 'sample.wav');
  execFileSync(ffmpeg, [
    '-v',
    'error',
    '-f',
    'lavfi',
    '-i',
    'sine=frequency=440:duration=6',
    '-ar',
    '44100',
    '-ac',
    '1',
    wavPath,
  ]);
  const wavBytes = await readFile(wavPath);

  const srv = await startRustServer(dir);
  try {
    // 1. Static asset + ETag + CSP + Origin security
    const indexRes = await fetch(`${srv.baseUrl}/`);
    assert.equal(indexRes.status, 200);
    const csp = indexRes.headers.get('content-security-policy') || '';
    assert.ok(csp.includes("default-src 'self'"));
    assert.ok(csp.includes('http://ipc.localhost'));
    assert.ok(csp.includes('blob:'));
    assert.equal(indexRes.headers.get('x-content-type-options'), 'nosniff');
    const etag = indexRes.headers.get('etag');
    assert.ok(etag);
    const cachedIndex = await fetch(`${srv.baseUrl}/`, {
      headers: { 'If-None-Match': etag },
    });
    assert.equal(cachedIndex.status, 304);

    const badOrigin = await fetch(`${srv.baseUrl}/api/health`, {
      headers: { Origin: 'https://evil.example' },
    });
    assert.equal(badOrigin.status, 403);

    // 2. Health, Settings, Preferences
    const health = await (await fetch(`${srv.baseUrl}/api/health`)).json();
    assert.equal(typeof health.ready, 'boolean');
    assert.equal(health.ffmpeg, true);

    const prefSet = await fetch(`${srv.baseUrl}/api/preferences`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ 'app-mode': 'listener', theme: 'dark' }),
    });
    assert.equal(prefSet.status, 200);
    const prefs = await (await fetch(`${srv.baseUrl}/api/preferences`)).json();
    assert.equal(prefs['app-mode'], 'listener');

    // 3. Music library CRUD (playlists, reorder, duplicate, cover upload, favorites, history, dislikes)
    const plCreate = await fetch(`${srv.baseUrl}/api/music/playlists`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        title: 'Roadtrip',
        tracks: [
          { id: 'dz:1', title: 'Track A', artist: 'Artist A', duration_sec: 120 },
          { id: 'dz:2', title: 'Track B', artist: 'Artist B', duration_sec: 140 },
        ],
      }),
    });
    assert.equal(plCreate.status, 201);
    const pl = await plCreate.json();
    assert.equal(pl.tracks.length, 2);

    const reordered = await (
      await fetch(`${srv.baseUrl}/api/music/playlists/${pl.id}/tracks/order`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ trackIds: ['dz:2', 'dz:1'] }),
      })
    ).json();
    assert.deepEqual(
      reordered.tracks.map((t) => t.id),
      ['dz:2', 'dz:1'],
    );

    const dup = await fetch(`${srv.baseUrl}/api/music/playlists/${pl.id}/duplicate`, {
      method: 'POST',
    });
    assert.equal(dup.status, 201);
    const dupPl = await dup.json();
    assert.ok(dupPl.title.includes('(копия)'));

    // Tiny 1x1 PNG cover upload + serve + delete
    const pngBase64 =
      'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
    const covUp = await fetch(`${srv.baseUrl}/api/music/playlists/${pl.id}/cover`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ dataUrl: `data:image/png;base64,${pngBase64}` }),
    });
    assert.equal(covUp.status, 200);
    const covPl = await covUp.json();
    assert.ok(covPl.cover_url.startsWith('/api/music/playlist-cover/'));
    const covGet = await fetch(`${srv.baseUrl}${covPl.cover_url}`);
    assert.equal(covGet.status, 200);
    assert.equal(covGet.headers.get('content-type'), 'image/png');
    const covEtag = covGet.headers.get('etag');
    assert.ok(covEtag);
    const cov304 = await fetch(`${srv.baseUrl}${covPl.cover_url}`, {
      headers: { 'If-None-Match': covEtag },
    });
    assert.equal(cov304.status, 304);

    // Prewarm RAM ring buffer stats exposed in /api/music/cache
    const cacheStats = await (await fetch(`${srv.baseUrl}/api/music/cache`)).json();
    assert.equal(typeof cacheStats.prewarmCount, 'number');
    assert.equal(typeof cacheStats.prewarmBytes, 'number');

    // History + outcome update
    const hist1 = await fetch(`${srv.baseUrl}/api/music/history`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        track: { id: 'dz:1', title: 'Track A', artist: 'Artist A', duration_sec: 120 },
        outcome: 'started',
      }),
    });
    assert.equal(hist1.status, 200);
    const hist2 = await fetch(`${srv.baseUrl}/api/music/history`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        trackId: 'dz:1',
        updateOutcome: true,
        durationPlayedSec: 115,
        trackDurationSec: 120,
        outcome: 'completed',
      }),
    });
    assert.equal(hist2.status, 200);

    // 4. Auth endpoints
    const authState = await (await fetch(`${srv.baseUrl}/api/auth/state`)).json();
    assert.equal(authState.configured, true);
    assert.equal(authState.signedIn, false);
    const authStart = await (
      await fetch(`${srv.baseUrl}/api/auth/google/start`, { method: 'POST' })
    ).json();
    assert.ok(authStart.authUrl.includes('/auth-google.html?state='));

    // 5. Studio import + Range streaming + File download + Waveform + Native Rust DSP Analyze + Correct + Trim + Trash/Restore
    const imp = await fetch(`${srv.baseUrl}/api/import?name=tone-test.wav`, {
      method: 'POST',
      body: wavBytes,
    });
    assert.equal(imp.status, 201);
    const { id: jobId } = await imp.json();
    assert.ok(jobId);

    const jobsRes = await fetch(`${srv.baseUrl}/api/jobs?compact`);
    assert.equal(jobsRes.status, 200);
    const jobsTag = jobsRes.headers.get('etag');
    const jobsList = await jobsRes.json();
    assert.equal(jobsList.length, 1);
    assert.equal(jobsList[0].id, jobId);
    const jobs304 = await fetch(`${srv.baseUrl}/api/jobs?compact`, {
      headers: { 'If-None-Match': jobsTag },
    });
    assert.equal(jobs304.status, 304);

    // Byte-range audio stream
    const rangeRes = await fetch(`${srv.baseUrl}/api/stream/${jobId}`, {
      headers: { Range: 'bytes=0-1023' },
    });
    assert.equal(rangeRes.status, 206);
    assert.equal((await rangeRes.arrayBuffer()).byteLength, 1024);

    // Attachment download
    const dlRes = await fetch(`${srv.baseUrl}/api/files/${jobId}`, { method: 'HEAD' });
    assert.equal(dlRes.status, 200);
    assert.ok(dlRes.headers.get('content-disposition')?.includes('attachment'));

    // Waveform generation
    let waveData;
    for (let i = 0; i < 40; i++) {
      waveData = await (await fetch(`${srv.baseUrl}/api/wave/${jobId}`)).json();
      if (waveData.status === 'done' || waveData.status === 'error') break;
      await new Promise((r) => setTimeout(r, 150));
    }
    assert.equal(waveData.status, 'done');
    assert.equal(waveData.peaks.length, 900);

    // Native Rust DSP analysis (BPM + Key, zero Node/WASM!)
    const anStart = await fetch(`${srv.baseUrl}/api/analyze/${jobId}`, { method: 'POST' });
    assert.equal(anStart.status, 202);
    let analyzedJob;
    for (let i = 0; i < 40; i++) {
      const list = await (await fetch(`${srv.baseUrl}/api/jobs`)).json();
      analyzedJob = list.find((j) => j.id === jobId);
      if (analyzedJob?.analysisStatus === 'done' || analyzedJob?.analysisStatus === 'error') break;
      await new Promise((r) => setTimeout(r, 150));
    }
    assert.equal(analyzedJob.analysisStatus, 'done', `Analyze error: ${analyzedJob.analysisError}`);
    assert.equal(analyzedJob.analysis.algorithm, 'RustDSP');
    assert.ok(analyzedJob.analysis.bpm >= 60 && analyzedJob.analysis.bpm <= 200);
    assert.equal(analyzedJob.analysis.key, 'A'); // 440Hz sine is A4!

    // Manual correction
    const corr = await fetch(`${srv.baseUrl}/api/correct/${jobId}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ bpm: 128, key: 'A', scale: 'minor' }),
    });
    assert.equal(corr.status, 200);

    // Trim fragment job
    const trim = await fetch(`${srv.baseUrl}/api/trim/${jobId}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ start: 1, end: 3, fadeIn: 0.2, fadeOut: 0.2 }),
    });
    assert.equal(trim.status, 202);
    const { id: trimId } = await trim.json();
    let trimmed;
    for (let i = 0; i < 40; i++) {
      const list = await (await fetch(`${srv.baseUrl}/api/jobs`)).json();
      trimmed = list.find((j) => j.id === trimId);
      if (trimmed?.status === 'done' || trimmed?.status === 'error') break;
      await new Promise((r) => setTimeout(r, 150));
    }
    assert.equal(trimmed.status, 'done');

    // Trash + Storage report + Clean purge
    assert.equal(
      (await fetch(`${srv.baseUrl}/api/trash/${trimId}`, { method: 'POST' })).status,
      200,
    );
    const storage = await (await fetch(`${srv.baseUrl}/api/storage`)).json();
    assert.equal(storage.deleted, 1);
    const clean = await fetch(`${srv.baseUrl}/api/storage/clean`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ purge: true }),
    });
    assert.equal(clean.status, 200);
    const afterClean = await (await fetch(`${srv.baseUrl}/api/storage`)).json();
    assert.equal(afterClean.deleted, 0);
  } finally {
    await srv.stop();
    await rm(dir, { recursive: true, force: true });
  }
});
