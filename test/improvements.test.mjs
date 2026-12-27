import test from 'node:test';
import assert from 'node:assert/strict';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { mkdtemp, rm } from 'node:fs/promises';
import { createMusicDb } from '../src/music-db.mjs';
import * as lyrics from '../src/lyrics.mjs';
import { createMusicRouter } from '../src/music-routes.mjs';

test('Genius parser preserves all verses with nested Contributors header and strips junk', () => {
  const html = `
    <div data-lyrics-container="true">
      <div data-exclude-from-selection="true" class="LyricsHeader__Container-sc-abc">
        <div>182 Contributors</div>
        <div>TranslationsEnglish</div>
      </div>
      [Куплет 1: 5opka]<br/>
      <a href="/111/song/line1"><span>Первая строка</span></a><br/>
      Вторая строка
    </div>
    <div data-lyrics-container="true">
      [БРИДЖ]<br/>
      <a href="/222/song/bridge">Строка бриджа</a><br/>
      You might also like
    </div>
  `;
  const lines = lyrics.parseGeniusLyricsHtml(html);
  const texts = lines.map((l) => l.text);
  assert.ok(texts.includes('[Куплет 1: 5opka]'));
  assert.ok(texts.includes('Первая строка'));
  assert.ok(texts.includes('Вторая строка'));
  assert.ok(texts.includes('[БРИДЖ]'));
  assert.ok(texts.includes('Строка бриджа'));
  assert.ok(!texts.some((t) => /Contributors|Translations|You might also like/i.test(t)));
  assert.equal(lines.find((l) => l.text === 'Первая строка')?.referent_id, '111');
});

test('Genius DOM converter renders photos and formatting while blocking javascript URLs', () => {
  const dom = {
    tag: 'root',
    children: [
      {
        tag: 'p',
        children: [
          'История строчки ',
          { tag: 'em', children: ['курсивом'] },
          { tag: 'a', attributes: { href: 'javascript:evil()' }, children: ['bad'] },
          { tag: 'a', attributes: { href: 'https://genius.com/x' }, children: ['good'] },
        ],
      },
      {
        tag: 'img',
        attributes: { src: 'https://images.genius.com/pic.png', alt: 'Обложка' },
      },
    ],
  };
  const { body_html, images } = lyrics.geniusDomToSafeHtml(dom);
  assert.deepEqual(images, ['https://images.genius.com/pic.png']);
  assert.ok(body_html.includes('<em>курсивом</em>'));
  assert.ok(body_html.includes('<img src="https://images.genius.com/pic.png"'));
  assert.ok(!body_html.includes('javascript:'));
  assert.ok(body_html.includes('data-action="open-genius-url"'));
});

test('Followed artists and taste artists stay bi-directionally synchronized', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-artist-sync-'));
  try {
    const db = createMusicDb(dir);

    // Following an artist adds them to both followedArtists and tasteArtists
    db.followArtist({ id: 101, name: 'Artist One', picture_url: 'https://example.com/1.jpg' });
    assert.deepEqual(
      db.getFollowedArtists().map((a) => a.artist_id),
      [101],
    );
    assert.deepEqual(
      db.getTasteArtists().map((a) => a.id ?? a.artist_id),
      [101],
    );

    // Updating taste artists updates followedArtists to match
    db.setTasteArtists([
      { id: 101, name: 'Artist One' },
      { id: 202, name: 'Artist Two', picture_url: 'https://example.com/2.jpg' },
    ]);
    assert.deepEqual(
      db
        .getFollowedArtists()
        .map((a) => a.artist_id)
        .sort((a, b) => a - b),
      [101, 202],
    );

    // Unfollowing removes from both lists
    db.unfollowArtist(101);
    assert.deepEqual(
      db.getFollowedArtists().map((a) => a.artist_id),
      [202],
    );
    assert.deepEqual(
      db.getTasteArtists().map((a) => a.id ?? a.artist_id),
      [202],
    );

    db.close();
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }).catch(() => {});
  }
});

test('POST /api/music/import-external/parse converts raw list/M3U/CSV into clean TXT and tracks', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-ext-import-'));
  let server;
  try {
    const db = createMusicDb(dir);
    const router = createMusicRouter({
      db,
      catalog: {},
      resolver: {},
      lyrics,
      jobs: new Map(),
      downloads: dir,
      enqueueDownload: () => {},
      settings: {},
    });

    server = http.createServer(async (req, res) => {
      const u = new URL(req.url, 'http://127.0.0.1');
      const handled = await router(req, res, u);
      if (!handled) {
        res.writeHead(404);
        res.end();
      }
    });
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = server.address().port;

    const rawText = [
      '#EXTM3U',
      '#EXTINF:180,Daft Punk - Instant Crush',
      '1. Король и Шут — Лесник',
      'Kanye West - Flashing Lights',
      'Daft Punk - Instant Crush', // duplicate should be deduped
    ].join('\n');

    const res = await fetch(`http://127.0.0.1:${port}/api/music/import-external/parse`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ text: rawText }),
    });
    assert.equal(res.status, 200);
    const data = await res.json();
    assert.equal(data.source, 'text');
    assert.equal(data.tracks.length, 3);
    assert.equal(data.tracks[0].artist, 'Daft Punk');
    assert.equal(data.tracks[0].title, 'Instant Crush');
    assert.equal(data.tracks[1].artist, 'Король и Шут');
    assert.equal(data.tracks[1].title, 'Лесник');
    assert.ok(data.txt.includes('Daft Punk - Instant Crush'));
    assert.ok(data.txt.includes('Король и Шут - Лесник'));

    db.close();
  } finally {
    if (server) await new Promise((resolve) => server.close(resolve));
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }).catch(() => {});
  }
});
