import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, rm, readFile } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { tmpdir } from 'node:os';
import { createMusicDb } from '../src/music-db.mjs';
import { exportCollections, importCollections } from '../src/music-backup.mjs';
import { backupLibrary, restoreLibrary } from '../src/storage.mjs';

test('collection backup keeps both modes separate, restores offline links and preserves newer playlists', async (t) => {
  const root = await mkdtemp(path.join(tmpdir(), 'ym-collections-'));
  const src = path.join(root, 'src'),
    dest = path.join(root, 'dest');
  function profiles(dir) {
    return Object.fromEntries(
      ['listener', 'studio'].map((mode) => [mode, { db: createMusicDb(dir, mode) }]),
    );
  }
  const original = profiles(src),
    restored = profiles(dest);
  t.after(async () => {
    for (const entry of [...Object.values(original), ...Object.values(restored)]) entry.db.close();
    await rm(root, { recursive: true, force: true });
  });
  const a = original.listener.db,
    b = original.studio.db;
  const id = randomUUID(),
    file = {
      id,
      libraryMode: 'studio',
      title: 'Beat',
      format: 'mp3',
      file: 'audio.mp3',
      status: 'done',
    };
  await mkdir(path.join(src, id));
  await writeFile(path.join(src, id, file.file), 'audio bytes');
  const first = {
    id: 'dz:42',
    title: 'Song',
    artist: 'Кино',
    contributors: [{ id: 1, name: 'Кино' }],
    job_id: id,
  };
  const second = { id: 'dz:43', title: 'Song 2' };
  a.setFavorite(first, true);
  a.setSavedTrack(second, true);
  const pl = a.createPlaylist({ title: 'Дорога', tracks: [second, first] });
  a.followArtist({ id: 3, name: 'Singer' });
  a.saveAlbum({ id: 7, title: 'Album' });
  a.recordPlay(first.id);
  a.recordSearch('DO-NOT-COPY');
  b.createPlaylist({
    title: 'Миксы',
    tracks: [{ source: 'local', id, title: file.title, job_id: id }],
  });
  const folder = await backupLibrary(src, root, [file], {}, {}, exportCollections(original));
  const manifest = await readFile(path.join(folder, 'backup.json'), 'utf8');
  assert.ok(!manifest.includes('DO-NOT-COPY'));
  assert.doesNotMatch(manifest, /last_played_at|play_count/);
  const result = await restoreLibrary(dest, folder, new Map());
  const available = (key, mode) => result.jobs.some((j) => j.id === key && j.libraryMode === mode);
  assert.equal(importCollections(result.music, restored, available), 6);
  const listener = restored.listener.db,
    studio = restored.studio.db;
  assert.equal(listener.getFavorites()[0].job_id, null);
  assert.equal(listener.getSavedTracks()[0].id, second.id);
  assert.deepEqual(
    listener.getPlaylist(pl.id).tracks.map((t) => t.id),
    [second.id, first.id],
  );
  assert.equal(listener.getFollowedArtists()[0].name, 'Singer');
  assert.equal(listener.getSavedAlbums()[0].title, 'Album');
  assert.equal(studio.getPlaylists()[0].tracks[0].job_id, id);
  assert.equal(studio.getFavorites().length, 0);
  listener.updatePlaylist(pl.id, { title: 'Новая версия' });
  listener.removeTrackFromPlaylist(pl.id, first.id);
  assert.equal(importCollections(result.music, restored, available), 0);
  assert.equal(listener.getPlaylist(pl.id).title, 'Новая версия');
  assert.equal(listener.getPlaylist(pl.id).tracks.length, 1);
  assert.equal(importCollections(undefined, restored, available), 0);
  const bad = JSON.parse(manifest);
  bad.music.studio.playlists[0].ids.push('nonexistent');
  await writeFile(path.join(folder, 'backup.json'), JSON.stringify(bad));
  const empty = path.join(root, 'empty');
  await mkdir(empty);
  await assert.rejects(restoreLibrary(empty, folder, new Map()), /коллекции/);
  await assert.rejects(readFile(path.join(empty, id, file.file)), { code: 'ENOENT' });
});
