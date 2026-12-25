import test from 'node:test';
import assert from 'node:assert/strict';
import { artworkSize } from '../public/ym-player-engine.js';

test('catalogue thumbnails use the CDN image variants without rewriting other URLs', () => {
  const base = 'https://cdn-images.dzcdn.net/images/cover/3fa37637f6647c7350441b08ceeef78c/';
  const full = base + '1000x1000-000000-80-0-0.jpg';
  assert.equal(artworkSize(full, 56), base + '56x56-000000-80-0-0.jpg');
  assert.equal(
    artworkSize(full.replace('/cover/', '/artist/')),
    base.replace('/cover/', '/artist/') + '250x250-000000-80-0-0.jpg',
  );
  for (const src of [
    full + '?signature=x',
    full.replace('dzcdn.net', 'another.com'),
    '/api/cover/x',
    '',
    null,
  ])
    assert.equal(artworkSize(src, 56), src);
  assert.equal(artworkSize(full, 400), full);
});
