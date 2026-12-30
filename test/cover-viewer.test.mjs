import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildCoverFallbackChain,
  resolveHighResCover,
  safeCoverUrl,
} from '../public/cover-viewer.js';

test('resolveHighResCover upgrades all supported music CDNs without cropping or altering local paths', () => {
  assert.equal(
    resolveHighResCover('https://avatars.yandex.net/get-music-content/12345/abc.1/200x200'),
    'https://avatars.yandex.net/get-music-content/12345/abc.1/1000x1000',
  );
  assert.equal(
    resolveHighResCover('https://avatars.yandex.net/get-music-content/12345/abc.1/%%'),
    'https://avatars.yandex.net/get-music-content/12345/abc.1/1000x1000',
  );
  assert.equal(
    resolveHighResCover(
      'https://cdn-images.dzcdn.net/images/cover/3fa37637f6647c7350441b08ceeef78c/56x56-000000-80-0-0.jpg',
    ),
    'https://cdn-images.dzcdn.net/images/cover/3fa37637f6647c7350441b08ceeef78c/1000x1000-000000-80-0-0.jpg',
  );
  assert.equal(
    resolveHighResCover('https://is1-ssl.mzstatic.com/image/thumb/Music/v4/aa/bb/100x100bb.jpg'),
    'https://is1-ssl.mzstatic.com/image/thumb/Music/v4/aa/bb/1200x1200bb.jpg',
  );
  assert.equal(
    resolveHighResCover('https://lh3.googleusercontent.com/abcXYZ=w226-h226-l90-rj'),
    'https://lh3.googleusercontent.com/abcXYZ=s1200',
  );
  assert.equal(
    resolveHighResCover('https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg'),
    'https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg',
  );
  assert.equal(
    resolveHighResCover('https://i1.sndcdn.com/artworks-00012345-abcdef-large.jpg'),
    'https://i1.sndcdn.com/artworks-00012345-abcdef-t500x500.jpg',
  );

  // Local and data URLs pass through intact
  assert.equal(resolveHighResCover('/api/cover/local-track-1'), '/api/cover/local-track-1');
  assert.equal(
    resolveHighResCover('/api/music/playlist-cover/pl-1.webp?v=2'),
    '/api/music/playlist-cover/pl-1.webp?v=2',
  );
  const dataUrl = 'data:image/webp;base64,UklGRh4AAABXRUJQVlA4TBEAAAAvAAAAAAfQ//73v/+BiOh/AAA=';
  assert.equal(resolveHighResCover(dataUrl), dataUrl);
});

test('buildCoverFallbackChain builds ordered fallback candidates and rejects unsafe schemes', () => {
  const ytChain = buildCoverFallbackChain('https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg');
  assert.deepEqual(ytChain, [
    'https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg',
    'https://i.ytimg.com/vi/dQw4w9WgXcQ/sddefault.jpg',
    'https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg',
  ]);

  const ymChain = buildCoverFallbackChain(
    'https://avatars.yandex.net/get-music-content/1/a.1/200x200',
  );
  assert.deepEqual(ymChain, [
    'https://avatars.yandex.net/get-music-content/1/a.1/1000x1000',
    'https://avatars.yandex.net/get-music-content/1/a.1/400x400',
    'https://avatars.yandex.net/get-music-content/1/a.1/200x200',
  ]);

  assert.equal(safeCoverUrl('javascript:alert(1)'), '');
  assert.equal(safeCoverUrl('//evil.example/img.jpg'), '');
  assert.equal(safeCoverUrl(''), '');
  assert.deepEqual(buildCoverFallbackChain('javascript:alert(1)'), []);
});
