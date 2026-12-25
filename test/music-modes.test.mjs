import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { artistKey, searchTerms } from '../public/artist-search.js';
import { getArtist, searchCatalog } from '../src/catalog.mjs';
import { createMusicDb } from '../src/music-db.mjs';

test('Cyrillic and stylized artist queries retain the original and rank real matches', async (t) => {
  const star = { id: 101, name: 'madk1d', nb_fan: 6700 };
  const other = { id: 102, name: 'Madkid', nb_fan: 200 };
  t.mock.method(globalThis, 'fetch', async (url) => {
    const u = new URL(url);
    const artist = u.searchParams.get('q') === 'madk1d' ? star : other;
    return Response.json({
      data: u.pathname === '/search/artist' ? [artist] : [{ id: artist.id, title: 'Song', artist }],
    });
  });
  for (const q of ['мэдкид', 'медкид', 'Мадкид', 'Madkid', 'madk1d']) {
    assert.equal(artistKey(q), 'madkid');
    assert.equal(searchTerms(q)[0], q);
    const result = await searchCatalog(q);
    assert.equal(result.topResult.item.id, star.id);
    assert.equal(result.tracks[0].artist_id, star.id);
    assert.equal(new Set(result.tracks.map((t) => t.id)).size, result.tracks.length);
  }
  assert.equal(artistKey('2024'), '2024');
  assert.equal(artistKey('Мумий Тролль'), 'mumiytroll');
});

test('artist tracks include verified guest credits, exclude unrelated matches and deduplicate releases', async (t) => {
  const artist = { id: 907, name: 'Singer' },
    other = { id: 100, name: 'Other' };
  const track = { id: 202, title: 'Original', artist, isrc: 'A' };
  const shared = { id: 203, title: 'Duet', artist: other };
  const unrelated = { id: 204, title: 'Singer', artist: other };
  t.mock.method(globalThis, 'fetch', async (url) => {
    const p = new URL(url).pathname;
    const routes = {
      '/artist/907': artist,
      '/artist/907/top': { data: [track] },
      '/artist/907/albums': { data: [] },
      '/search/track': { data: [track, { ...track, id: 205 }, shared, unrelated] },
      '/track/203': { ...shared, contributors: [other, artist] },
      '/track/204': unrelated,
    };
    return Response.json(routes[p] || { data: [] });
  });
  const result = await getArtist(907);
  assert.deepEqual(
    result.topTracks.map((t) => t.id),
    ['dz:202', 'dz:203'],
  );
  assert.deepEqual(result.topTracks[1].contributors, [other, artist]);
});

test('separate libraries retain legacy files, saved tracks, playlists, favorites and history', async (t) => {
  const dir = await mkdtemp(path.join(tmpdir(), 'yoump3-mode-'));
  const prev = { ...process.env };
  let server;
  t.after(async () => {
    server?.stopWorkers();
    server?.server.close();
    for (const key of ['PORT', 'YOUMP3_DOWNLOADS', 'YOUMP3_SEARCH_PLUGINS']) {
      if (prev[key] === undefined) delete process.env[key];
      else process.env[key] = prev[key];
    }
    await rm(dir, { recursive: true, force: true });
  });
  const legacy = createMusicDb(dir);
  const a = {
    id: 'dz:42',
    title: 'Song',
    artist: 'A',
    contributors: [
      { id: 1, name: 'A' },
      { id: 2, name: 'B' },
    ],
  };
  legacy.upsertTrack(a);
  legacy.createPlaylist({ title: 'Before update', tracks: [a] });
  legacy.setTrackJobId(a.id, '11111111-1111-4111-8111-111111111111');
  legacy.close();
  const jobs = [1, 2, 3].map((n) => ({
    id: '11111111-1111-4111-8111-11111111111' + n,
    title: 'File ' + n,
    status: 'done',
    file: 'audio.mp3',
    format: 'mp3',
    ...(n === 3 ? { libraryMode: 'listener' } : {}),
    url: 'https://soundcloud.com/test/dupe-check',
    quality: n === 1 ? '128' : '320',
  }));
  await writeFile(path.join(dir, 'library.json'), JSON.stringify(jobs));
  process.env.PORT = '0';
  process.env.YOUMP3_DOWNLOADS = dir;
  delete process.env.YOUMP3_SEARCH_PLUGINS;
  server = await import('../server.mjs?mode-test');
  const port = await server.listening;
  async function request(mode, url = '/api/music/library', body, method = body ? 'POST' : 'GET') {
    const response = await fetch('http://127.0.0.1:' + port + url, {
      method,
      headers: { 'X-YouMP3-Mode': mode, 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    assert(response.ok, url + ' ' + response.status);
    return response.json();
  }
  assert.equal((await request('listener')).playlists[0].title, 'Before update');
  assert.equal((await request('studio')).playlists.length, 0);
  for (const mode of ['listener', 'studio', 'listener']) {
    const files = await request(mode, '/api/jobs?compact=1');
    assert.deepEqual(
      files.map((j) => j.title),
      mode === 'listener' ? ['File 1', 'File 3'] : ['File 2'],
    );
  }
  for (const [mode, quality, index] of [
    ['listener', '128', 0],
    ['studio', '320', 1],
    ['listener', '320', 2],
  ]) {
    const duplicate = await request(mode, '/api/music/download/sc:dupe', {
      track: { id: 'sc:dupe', source: 'soundcloud', title: 'Repeat', source_url: jobs[index].url },
      format: 'mp3',
      quality,
    });
    assert.equal(duplicate.duplicate, true);
    assert.equal(duplicate.id, jobs[index].id);
  }
  for (const route of ['favorites/dz:42', 'saved/dz:42', 'history'])
    await request('listener', '/api/music/' + route, { track: a });
  await request('studio', '/api/music/playlists', { title: 'Production' });
  const studio = await request('studio'),
    listener = await request('listener');
  for (const key of ['favorites', 'savedTracks', 'history']) {
    assert.equal(studio[key].length, 0);
    assert.equal(listener[key][0].id, a.id);
  }
  assert.equal(studio.playlists[0].title, 'Production');
  assert.equal(listener.playlists.length, 1);
  await request('listener', '/api/music/saved/dz:42', undefined, 'DELETE');
  const after = await request('listener');
  assert.equal(after.savedTracks.length, 0);
  assert.equal(after.history.length, 1);
  assert.equal(after.favorites.length, 1);
});
