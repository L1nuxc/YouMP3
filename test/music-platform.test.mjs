import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createMusicDb } from '../src/music-db.mjs';
import {
  normalizeDeezerTrack,
  getHomeFeed,
  getCatalogPlaylist,
  getArtistMix,
} from '../src/catalog.mjs';
import {
  scoreCandidate,
  createAudioResolver,
  buildYouTubeFallbackUrl,
} from '../src/fast-resolver.mjs';
import {
  parseAudioPlaylist,
  soundCloudAudio,
  loadSoundCloudStart,
  streamSoundCloudStart,
} from '../src/audio-stream.mjs';
import { getLyrics, updateLyricsOffset } from '../src/lyrics.mjs';
import { createMusicRouter } from '../src/music-routes.mjs';

test('createMusicDb handles tracks, favorites, playlists, artists, albums, history, mappings, cache, and lyrics', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'yoump3-musicdb-'));
  const db = createMusicDb(dir);
  try {
    const t1 = db.upsertTrack({
      id: 'dz:101',
      source: 'deezer',
      deezer_id: 101,
      title: 'Midnight City',
      artist: 'M83',
      artist_id: 55,
      contributors: [
        { id: 55, name: 'M83' },
        { id: 56, name: 'Guest' },
      ],
      album: 'Hurry Up',
      album_id: 77,
      duration_sec: 243,
      cover_url: 'https://e-cdns-images.dzcdn.net/images/cover/abc/1000x1000.jpg',
      isrc: 'FR123456',
      is_explicit: true,
      source_url: 'https://www.deezer.com/track/101',
    });
    assert.equal(t1.id, 'dz:101');
    assert.equal(t1.title, 'Midnight City');
    assert.equal(t1.is_explicit, true);
    assert.equal(t1.contributors.length, 2);
    assert.equal(t1.is_favorite, false);

    db.setFavorite('dz:101', true);
    db.setTrackJobId('dz:101', 'job-uuid-1');

    // Re-upserting catalog metadata should preserve favorite and job_id
    const reupserted = db.upsertTrack({
      id: 'dz:101',
      title: 'Midnight City',
      artist: 'M83',
    });
    assert.equal(reupserted.is_favorite, true);
    assert.equal(reupserted.job_id, 'job-uuid-1');

    const batch = db.upsertTracks([
      { id: 'dz:102', title: 'Outro', artist: 'M83', duration_sec: 247 },
      { id: 'dz:103', title: 'Wait', artist: 'M83', duration_sec: 343 },
    ]);
    assert.equal(batch.length, 2);

    const favs = db.getFavorites();
    assert.equal(favs.length, 1);
    assert.equal(favs[0].id, 'dz:101');

    // Playlists CRUD + ordering
    const pl = db.createPlaylist({
      title: 'Night Drive',
      description: 'Synthwave favorites',
      trackIds: ['dz:102', 'dz:101'],
    });
    assert.equal(pl.title, 'Night Drive');
    assert.deepEqual(
      pl.tracks.map((t) => t.id),
      ['dz:102', 'dz:101'],
    );

    const plUpdated = db.updatePlaylist(pl.id, { title: 'Late Night Drive' });
    assert.equal(plUpdated.title, 'Late Night Drive');

    const plWithThird = db.addTrackToPlaylist(pl.id, 'dz:103');
    assert.deepEqual(
      plWithThird.tracks.map((t) => t.id),
      ['dz:102', 'dz:101', 'dz:103'],
    );

    assert.deepEqual(
      db.movePlaylistTrack(pl.id, 'dz:103', 'dz:102').tracks.map((t) => t.id),
      ['dz:103', 'dz:102', 'dz:101'],
    );
    assert.equal(db.movePlaylistTrack(pl.id, 'dz:103', 'dz:missing'), null);
    assert.deepEqual(
      db.getPlaylist(pl.id).tracks.map((t) => t.id),
      ['dz:103', 'dz:102', 'dz:101'],
    );
    db.movePlaylistTrack(pl.id, 'dz:103', 'dz:101');
    const plRemoved = db.removeTrackFromPlaylist(pl.id, 'dz:101');
    assert.deepEqual(
      plRemoved.tracks.map((t) => t.id),
      ['dz:102', 'dz:103'],
    );

    const allPlaylists = db.getPlaylists();
    assert.equal(allPlaylists.length, 1);
    assert.equal(allPlaylists[0].tracks.length, 2);

    assert.equal(db.deletePlaylist(pl.id), true);
    assert.equal(db.getPlaylists().length, 0);

    // Followed artists
    db.followArtist({ id: 55, name: 'M83', picture_url: 'https://e-cdns-images.dzcdn.net/a.jpg' });
    assert.equal(db.getFollowedArtists().length, 1);
    assert.equal(db.unfollowArtist(55), true);
    assert.equal(db.getFollowedArtists().length, 0);

    // Saved albums
    db.saveAlbum({
      id: 77,
      title: 'Hurry Up',
      artist: 'M83',
      artist_id: 55,
      release_date: '2011-10-18',
    });
    assert.equal(db.getSavedAlbums().length, 1);
    assert.equal(db.unsaveAlbum(77), true);
    assert.equal(db.getSavedAlbums().length, 0);

    // Play history
    const played = db.recordPlay('dz:101');
    assert.equal(played.play_count, 1);
    assert.ok(played.last_played_at > 0);
    db.recordPlay('dz:102');
    const history = db.getHistory(10);
    assert.equal(history.length, 2);
    assert.equal(history[0].id, 'dz:102');
    db.clearHistory();
    assert.equal(db.getTrack('dz:101').last_played_at, null);
    assert.equal(db.getTrack('dz:102').play_count, 0);
    assert.equal(db.getHistory().length, 0);

    // Search history
    db.recordSearch('M83');
    db.recordSearch('Daft Punk');
    assert.equal(db.getSearchHistory(10).length, 2);
    assert.equal(db.removeSearchHistory('M83'), true);
    assert.equal(db.getSearchHistory(10).length, 1);
    db.clearSearchHistory();
    assert.equal(db.getSearchHistory().length, 0);

    // Source mappings
    const savedMap = db.saveMapping({
      track_id: 'dz:101',
      provider: 'youtube',
      video_id: 'dX3k_QDnzHE',
      page_url: 'https://www.youtube.com/watch?v=dX3k_QDnzHE',
      stream_url: 'https://example.com/audio.webm?expire=9999999999',
      content_type: 'audio/webm',
      byte_len: 3500000,
      duration_sec: 243,
      score: 120,
      pinned: true,
      expires_at: 9999999999,
    });
    assert.equal(savedMap.pinned, true);
    assert.equal(db.getMapping('dz:101').video_id, 'dX3k_QDnzHE');
    assert.equal(db.deleteMapping('dz:101'), true);
    assert.equal(db.getMapping('dz:101'), null);

    // Audio cache LRU
    db.saveAudioCache({
      track_id: 'dz:101',
      file_name: 'a.webm',
      content_type: 'audio/webm',
      byte_len: 1000,
      duration_sec: 243,
      last_accessed_at: 100,
      pinned: false,
    });
    db.saveAudioCache({
      track_id: 'dz:102',
      file_name: 'b.webm',
      content_type: 'audio/webm',
      byte_len: 2000,
      duration_sec: 247,
      last_accessed_at: 200,
      pinned: false,
    });
    db.saveAudioCache({
      track_id: 'dz:103',
      file_name: 'c.webm',
      content_type: 'audio/webm',
      byte_len: 500,
      duration_sec: 343,
      last_accessed_at: 50,
      pinned: true,
    });

    assert.deepEqual(db.audioCacheStats(), { count: 3, bytes: 3500 });
    assert.deepEqual(db.getCachedTrackIds().sort(), ['dz:101', 'dz:102', 'dz:103']);
    // dz:103 is pinned so excluded from LRU; dz:101 (100) comes before dz:102 (200)
    assert.deepEqual(
      db.listAudioCacheLRU().map((r) => r.track_id),
      ['dz:101', 'dz:102'],
    );
    db.touchAudioCache('dz:101');
    assert.deepEqual(
      db.listAudioCacheLRU().map((r) => r.track_id),
      ['dz:102', 'dz:101'],
    );
    assert.equal(db.getTrack('dz:101').cached, true);
    assert.equal(db.deleteAudioCache('dz:101'), true);

    // Lyrics cache + offset
    const lyr = db.saveLyrics({
      track_id: 'dz:101',
      synced_lrc: '[00:10.00]Waiting in a car',
      plain_lyrics: 'Waiting in a car',
      instrumental: false,
      status: 'synced',
      offset_ms: 0,
      source: 'lrclib',
    });
    assert.equal(lyr.status, 'synced');
    const cachedLyr = await getLyrics(db, { id: 'dz:101', title: 'Midnight City', artist: 'M83' });
    assert.equal(cachedLyr.synced_lrc, '[00:10.00]Waiting in a car');

    const offsetUpdated = updateLyricsOffset(db, 'dz:101', -350);
    assert.equal(offsetUpdated.offset_ms, -350);
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test('normalizeDeezerTrack handles full and minimal payloads', () => {
  const full = normalizeDeezerTrack({
    id: 3135556,
    title: 'Harder, Better, Faster, Stronger',
    duration: 224,
    isrc: 'GBDUW0000059',
    explicit_lyrics: false,
    link: 'https://www.deezer.com/track/3135556',
    artist: { id: 27, name: 'Daft Punk' },
    contributors: [
      { id: 27, name: 'Daft Punk' },
      { id: 99, name: 'Collab' },
    ],
    album: {
      id: 302127,
      title: 'Discovery',
      cover_xl: 'https://e-cdns-images.dzcdn.net/xl.jpg',
      cover_big: 'https://e-cdns-images.dzcdn.net/big.jpg',
    },
  });
  assert.deepEqual(full, {
    id: 'dz:3135556',
    source: 'deezer',
    deezer_id: 3135556,
    title: 'Harder, Better, Faster, Stronger',
    artist: 'Daft Punk',
    artist_id: 27,
    contributors: [
      { id: 27, name: 'Daft Punk' },
      { id: 99, name: 'Collab' },
    ],
    album: 'Discovery',
    album_id: 302127,
    duration_sec: 224,
    cover_url: 'https://e-cdns-images.dzcdn.net/xl.jpg',
    isrc: 'GBDUW0000059',
    is_explicit: false,
    source_url: 'https://www.deezer.com/track/3135556',
    job_id: null,
    cached: false,
  });

  const minimal = normalizeDeezerTrack({
    id: '42',
    title: 'Untitled',
    artist: { id: '7', name: 'Solo' },
    album: { cover_medium: 'https://e-cdns-images.dzcdn.net/med.jpg' },
  });
  assert.deepEqual(minimal, {
    id: 'dz:42',
    source: 'deezer',
    deezer_id: 42,
    title: 'Untitled',
    artist: 'Solo',
    artist_id: 7,
    contributors: [{ id: 7, name: 'Solo' }],
    album: '',
    album_id: 0,
    duration_sec: 0,
    cover_url: 'https://e-cdns-images.dzcdn.net/med.jpg',
    isrc: '',
    is_explicit: false,
    source_url: 'https://www.deezer.com/track/42',
    job_id: null,
    cached: false,
  });
});

test('scoreCandidate prefers clean studio track and matching duration over live/remix/slowed/cover', () => {
  const track = {
    title: 'Midnight City',
    artist: 'M83',
    duration_sec: 243,
  };

  const studio = scoreCandidate(
    { title: 'Midnight City', artist: 'M83 - Topic', duration_sec: 243 },
    track,
  );
  const live = scoreCandidate(
    { title: 'Midnight City (Live at Glastonbury)', artist: 'M83', duration_sec: 295 },
    track,
  );
  const remix = scoreCandidate(
    { title: 'Midnight City (Eric Prydz Remix)', artist: 'M83', duration_sec: 350 },
    track,
  );
  const slowed = scoreCandidate(
    { title: 'Midnight City (Slowed + Reverb)', artist: 'Random', duration_sec: 280 },
    track,
  );
  const cover = scoreCandidate(
    { title: 'Midnight City (Acoustic Cover)', artist: 'Cover Band', duration_sec: 242 },
    track,
  );

  assert.ok(studio > live, `studio (${studio}) should beat live (${live})`);
  assert.ok(studio > remix, `studio (${studio}) should beat remix (${remix})`);
  assert.ok(studio > slowed, `studio (${studio}) should beat slowed (${slowed})`);
  assert.ok(studio > cover, `studio (${studio}) should beat cover (${cover})`);

  // If the requested track itself is a Remix, do not penalize remix candidates
  const remixTrack = {
    title: 'Summertime Sadness (Cedric Gervais Remix)',
    artist: 'Lana Del Rey',
    duration_sec: 214,
  };
  const matchingRemix = scoreCandidate(
    {
      title: 'Summertime Sadness (Cedric Gervais Remix)',
      artist: 'Lana Del Rey',
      duration_sec: 214,
    },
    remixTrack,
  );
  const wrongDuration = scoreCandidate(
    {
      title: 'Summertime Sadness (Cedric Gervais Remix)',
      artist: 'Lana Del Rey',
      duration_sec: 310,
    },
    remixTrack,
  );
  assert.ok(matchingRemix > wrongDuration);
});

test('failed source substitution leaves the offline copy intact', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'yoump3-override-'));
  const db = createMusicDb(dir);
  const resolver = createAudioResolver({ db, cacheDir: dir });
  try {
    const track = { id: 'dz:991', title: 'Original', artist: 'Singer' };
    db.upsertTrack(track);
    db.saveAudioCache({
      track_id: track.id,
      file_name: 'original.webm',
      content_type: 'audio/webm',
      byte_len: 1024,
      duration_sec: 123,
    });
    await assert.rejects(
      resolver.setOverride(track, {
        provider: 'soundcloud',
        page_url: 'https://soundcloud.com/test/fixture',
      }),
      /not configured/,
    );
    assert.equal(db.getAudioCache(track.id)?.file_name, 'original.webm');
  } finally {
    resolver.close();
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test('createMusicRouter handles library endpoint and blocks disallowed cover-proxy URLs', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'yoump3-router-'));
  const db = createMusicDb(dir);
  const resolver = createAudioResolver({ db, cacheDir: path.join(dir, 'cache') });
  try {
    const handle = createMusicRouter({
      db,
      catalog: {},
      resolver,
      lyrics: { getLyrics, updateLyricsOffset },
    });

    function runMockReq(method, urlStr) {
      return new Promise((resolve, reject) => {
        let status = 200;
        let headers = {};
        const chunks = [];
        const req = { method, headers: {}, on() {}, off() {} };
        const res = {
          destroyed: false,
          writeHead(s, h = {}) {
            status = s;
            headers = h;
          },
          end(chunk) {
            if (chunk) chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
            resolve({ status, headers, body: Buffer.concat(chunks).toString('utf8') });
          },
        };
        handle(req, res, new URL(urlStr, 'http://localhost')).then((handled) => {
          if (!handled) resolve({ handled: false });
        }, reject);
      });
    }

    const libRes = await runMockReq('GET', '/api/music/library');
    assert.equal(libRes.status, 200);
    const libJson = JSON.parse(libRes.body);
    assert.deepEqual(libJson.favorites, []);
    assert.deepEqual(libJson.cachedIds, []);

    const badCover = await runMockReq(
      'GET',
      '/api/music/cover-proxy?url=' + encodeURIComponent('https://evil.example.com/img.jpg'),
    );
    assert.equal(badCover.status, 400);
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});

const playlistUrl = 'https://playback.media-streaming.soundcloud.cloud/test/playlist.m3u8';
const playlist = [
  '#EXTM3U',
  '#EXT-X-MAP:URI="init.mp4"',
  '#EXTINF:10,',
  '1.m4s',
  '#EXTINF:10,',
  '2.m4s',
  '#EXTINF:10,',
  '3.m4s',
  '#EXT-X-ENDLIST',
].join('\n');

test('audio fallback rejects unrelated songs, incomplete playlists, previews and untrusted segments', () => {
  const song = { title: 'Midnight City', artist: 'M83', duration_sec: 243 };
  assert.equal(scoreCandidate({ ...song, title: 'Outro' }, song), 0);
  assert.equal(parseAudioPlaylist(playlist, playlistUrl, 30).length, 4);
  assert.throws(() => parseAudioPlaylist(playlist, playlistUrl, 150));
  for (const invalid of [
    playlist.replace('#EXT-X-ENDLIST', ''),
    playlist.replace('#EXT-X-MAP:URI="init.mp4"', ''),
    playlist.replace('1.m4s', 'https://soundcloud.com.example.org/test.m4s'),
    playlist.replace('2.m4s', 'http://localhost/segment'),
    playlist.replace('2.m4s', '#EXT-X-KEY:METHOD=AES-128\n2.m4s'),
  ])
    assert.throws(() => parseAudioPlaylist(invalid, playlistUrl, 30));
});

test('audio fallback sends the MP4 initialization once and preserves segment order', async (t) => {
  t.mock.method(globalThis, 'fetch', async (url) => {
    if (url === playlistUrl)
      return new Response(playlist, {
        headers: { 'content-type': 'application/vnd.apple.mpegurl' },
      });
    if (url.endsWith('init.mp4')) return new Response('....ftyp');
    if (url.endsWith('2.m4s')) await new Promise((resolve) => setTimeout(resolve, 10));
    return new Response(url.split('/').pop());
  });
  const result = await soundCloudAudio(
    { stream_url: playlistUrl, duration_sec: 30 },
    new AbortController().signal,
  );
  assert.equal(result.headers.get('content-type'), 'audio/mp4');
  assert.equal(await result.text(), '....ftyp1.m4s2.m4s3.m4s');
});

test('prepared audio reads only the introduction and plays while the first segment is still arriving', async (t) => {
  const requests = [];
  let finish;
  t.mock.method(globalThis, 'fetch', async (url) => {
    requests.push(url);
    if (url === playlistUrl)
      return new Response(playlist, {
        headers: { 'content-type': 'application/vnd.apple.mpegurl' },
      });
    if (url.endsWith('init.mp4')) return new Response('....ftyp');
    if (url.endsWith('1.m4s'))
      return new Response(
        new ReadableStream({
          start(controller) {
            controller.enqueue(Buffer.from('head'));
            finish = () => {
              controller.enqueue(Buffer.from('tail'));
              controller.close();
            };
          },
        }),
      );
    return new Response(url.split('/').pop());
  });
  const signal = new AbortController().signal;
  const intro = await loadSoundCloudStart({ stream_url: playlistUrl, duration_sec: 30 }, signal);
  assert.equal(requests.length, 3);
  const reader = streamSoundCloudStart(intro, signal).body.getReader();
  assert.equal(Buffer.from((await reader.read()).value).toString(), '....ftyp');
  assert.equal(Buffer.from((await reader.read()).value).toString(), 'head');
  assert.equal(requests.length, 3);
  finish();
  let rest = '';
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    rest += Buffer.from(value).toString();
  }
  assert.equal(rest, 'tail2.m4s3.m4s');
  assert.equal(requests.length, 5);
});

test('buildYouTubeFallbackUrl derives official mn/fvip CDN failover host safely', () => {
  const url =
    'https://rr3---sn-c5niuxaxjvh-045l.googlevideo.com/videoplayback?itag=251&mn=sn-c5niuxaxjvh-045l,sn-gvnuxaxjvh-bvwz&fvip=7';
  const fb = buildYouTubeFallbackUrl(url);
  assert.ok(fb);
  const parsed = new URL(fb);
  assert.equal(parsed.hostname, 'rr7---sn-gvnuxaxjvh-bvwz.googlevideo.com');
  assert.equal(parsed.searchParams.get('fallback_count'), '1');

  assert.equal(buildYouTubeFallbackUrl('https://example.com/audio.mp3?mn=a,b&fvip=2'), null);
  assert.equal(
    buildYouTubeFallbackUrl('https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a&fvip=1'),
    null,
  );
  assert.equal(
    buildYouTubeFallbackUrl(
      'https://rr1---sn-a.googlevideo.com/videoplayback?mn=sn-a,evil.host&fvip=1',
    ),
    null,
  );
});

test('getHomeFeed, getCatalogPlaylist, and getArtistMix return populated discovery data', async (t) => {
  const sampleTrack = {
    id: 501,
    title: 'Neon Sky',
    duration: 210,
    artist: { id: 10, name: 'Nova' },
    album: {
      id: 20,
      title: 'Horizon',
      cover_big: 'https://cdn-images.dzcdn.net/images/cover/a/500x500-000000-80-0-0.jpg',
    },
  };
  t.mock.method(globalThis, 'fetch', async (url) => {
    const p = new URL(url).pathname;
    if (p === '/chart/132/tracks') return Response.json({ data: [sampleTrack] });
    if (p === '/chart/132/playlists')
      return Response.json({
        data: [{ id: 777, title: 'Pop Hits', nb_tracks: 40, user: { name: 'Deezer' } }],
      });
    if (p === '/chart/132/artists')
      return Response.json({ data: [{ id: 10, name: 'Nova', nb_fan: 5000 }] });
    if (p === '/editorial/132/selection') return Response.json({ data: [] });
    if (p === '/playlist/777')
      return Response.json({
        id: 777,
        title: 'Pop Hits',
        nb_tracks: 1,
        creator: { name: 'Deezer' },
        tracks: { data: [sampleTrack] },
      });
    if (p === '/artist/10/related')
      return Response.json({ data: [{ id: 11, name: 'Echo', nb_fan: 3000 }] });
    if (p === '/artist/11/top')
      return Response.json({
        data: [{ ...sampleTrack, id: 502, title: 'Starlight', artist: { id: 11, name: 'Echo' } }],
      });
    return Response.json({ data: [] });
  });

  const home = await getHomeFeed(132);
  assert.equal(home.genreId, 132);
  assert.equal(home.tracks.length, 1);
  assert.equal(home.playlists[0].title, 'Pop Hits');
  assert.equal(home.albums.length, 1);
  assert.equal(home.albums[0].title, 'Horizon');
  assert.equal(home.artists[0].name, 'Nova');

  const pl = await getCatalogPlaylist(777);
  assert.equal(pl.playlist.title, 'Pop Hits');
  assert.equal(pl.tracks[0].id, 'dz:501');

  const mix = await getArtistMix([10]);
  assert.equal(mix.artists[0].name, 'Echo');
  assert.equal(mix.tracks[0].id, 'dz:502');
});

test('personalized Russian home feed orders user preferred genres first and serves Russian curated playlists', async (t) => {
  const bbtTrack = {
    id: 8001,
    title: 'Gimme The Loot',
    duration: 185,
    artist: { id: 14277587, name: 'Big Baby Tape' },
    album: {
      id: 9001,
      title: 'Dragonborn',
      cover_big: 'https://cdn-images.dzcdn.net/images/cover/b/500x500-000000-80-0-0.jpg',
    },
  };
  const kizaruTrack = {
    id: 8002,
    title: 'Дежавю',
    duration: 190,
    artist: { id: 8687202, name: 'Kizaru' },
    album: {
      id: 9002,
      title: 'Karmageddon',
      cover_big: 'https://cdn-images.dzcdn.net/images/cover/c/500x500-000000-80-0-0.jpg',
    },
  };
  t.mock.method(globalThis, 'fetch', async (url) => {
    const p = new URL(url).pathname;
    if (p === '/artist/14277587/top') return Response.json({ data: [bbtTrack] });
    if (p === '/artist/8687202/top') return Response.json({ data: [kizaruTrack] });
    if (p === '/artist/14277587/related')
      return Response.json({ data: [{ id: 8687202, name: 'Kizaru', nb_fan: 120000 }] });
    if (p === '/artist/14277587/albums')
      return Response.json({
        data: [{ id: 9001, title: 'Dragonborn', release_date: '2018-11-16', record_type: 'album' }],
      });
    return Response.json({ data: [] });
  });

  const home = await getHomeFeed(0, {
    userProfile: {
      seedArtists: [{ id: 14277587, name: 'Big Baby Tape', weight: 5 }],
      seedAlbumIds: [],
      likedTrackIds: ['dz:8001'],
    },
  });
  assert.equal(home.genres[0].id, 0);
  assert.equal(home.genres[1].id, 116);
  assert.equal(home.genres[1].preferred, true);
  assert.ok(home.playlists.some((p) => p.title === 'Микс дня'));
  assert.ok(home.playlists.some((p) => p.title === 'В стиле Big Baby Tape'));
  assert.equal(home.albums[0].artist, 'Big Baby Tape');

  const wave = await getCatalogPlaylist('ru:artist-wave:14277587');
  assert.equal(wave.playlist.title, 'В стиле Big Baby Tape');
  assert.ok(wave.tracks.length >= 1);
});

test('saving an album caches its tracks for offline opening', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'yoump3-album-offline-'));
  const db = createMusicDb(dir);
  const resolver = createAudioResolver({ db, cacheDir: path.join(dir, 'cache') });
  try {
    const handle = createMusicRouter({
      db,
      catalog: {
        async getAlbum() {
          throw new Error('Offline');
        },
      },
      resolver,
      lyrics: { getLyrics, updateLyricsOffset },
    });

    function runMockReq(method, urlStr, bodyObj) {
      return new Promise((resolve, reject) => {
        let status = 200;
        const chunks = [];
        const raw = bodyObj ? Buffer.from(JSON.stringify(bodyObj)) : null;
        const req = {
          method,
          headers: {},
          async *[Symbol.asyncIterator]() {
            if (raw) yield raw;
          },
        };
        const res = {
          destroyed: false,
          writeHead(s) {
            status = s;
          },
          end(chunk) {
            if (chunk) chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
            resolve({ status, body: Buffer.concat(chunks).toString('utf8') });
          },
        };
        handle(req, res, new URL(urlStr, 'http://localhost')).then((handled) => {
          if (!handled) resolve({ handled: false });
        }, reject);
      });
    }

    const saveRes = await runMockReq('POST', '/api/music/albums/9001', {
      album: { id: 9001, title: 'Dragonborn', artist: 'Big Baby Tape', artist_id: 14277587 },
      tracks: [
        { id: 'dz:8001', title: 'Gimme The Loot', artist: 'Big Baby Tape', artist_id: 14277587 },
      ],
    });
    assert.equal(saveRes.status, 200);

    const openRes = await runMockReq('GET', '/api/catalog/album/9001');
    assert.equal(openRes.status, 200);
    const opened = JSON.parse(openRes.body);
    assert.equal(opened.offline, true);
    assert.equal(opened.album.title, 'Dragonborn');
    assert.equal(opened.tracks[0].id, 'dz:8001');
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});
