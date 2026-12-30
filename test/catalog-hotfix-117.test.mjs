import test from 'node:test';
import assert from 'node:assert/strict';
import {
  formatArtistStatsSubtitle,
  normalizeCatalogSource,
  pluralMonthlyListeners,
  shouldShowTrackSourceChip,
  trackDedupeKey,
} from '../public/music-views.js';

test('formatArtistStatsSubtitle shows real monthly listeners and stays empty when absent', () => {
  const ym = formatArtistStatsSubtitle({
    name: 'тёмный принц',
    source: 'yandex',
    source_label: 'Яндекс Музыка',
    monthly_listeners: 4040442,
    monthly_listeners_source: 'Яндекс Музыка',
  });
  assert.match(ym, /4[\s\u00a0]040[\s\u00a0]442 слушателя за месяц · Яндекс Музыка/);

  const ytmWithListeners = formatArtistStatsSubtitle({
    name: 'Artist',
    source: 'ytmusic',
    source_label: 'YouTube Music',
    monthly_listeners: 1200000,
    monthly_listeners_label: '1,2 млн слушателей в месяц',
    monthly_listeners_source: 'YouTube Music',
  });
  assert.equal(ytmWithListeners, '1,2 млн слушателей в месяц · YouTube Music');

  // When listener count is missing, NEVER substitute service name alone!
  assert.equal(
    formatArtistStatsSubtitle({
      name: 'тёмный принц',
      source: 'ytmusic',
      source_label: 'YouTube Music',
      monthly_listeners: null,
      monthly_listeners_label: null,
    }),
    '',
  );
  assert.equal(
    formatArtistStatsSubtitle({
      name: 'Indie SC',
      source: 'soundcloud',
      source_label: 'SoundCloud',
      nb_fan: 50000,
    }),
    '',
  );
});

test('pluralMonthlyListeners formats Russian plurals accurately', () => {
  assert.match(pluralMonthlyListeners(1), /^1 слушатель за месяц$/);
  assert.match(pluralMonthlyListeners(2), /^2 слушателя за месяц$/);
  assert.match(pluralMonthlyListeners(5), /^5 слушателей за месяц$/);
  assert.match(pluralMonthlyListeners(11), /^11 слушателей за месяц$/);
  assert.match(pluralMonthlyListeners(21), /^21 слушатель за месяц$/);
  assert.match(pluralMonthlyListeners(42), /^42 слушателя за месяц$/);
});

test('shouldShowTrackSourceChip suppresses repeated main discography badge but labels supplements and multi-source', () => {
  const ytmTrack = { id: 'yt:abc12345678', source: 'youtube', source_label: 'YouTube Music' };
  const scTrack = { id: 'sc:999', source: 'soundcloud', source_label: 'SoundCloud' };
  const ymTrack = { id: 'ym:111', source: 'yandex', source_label: 'Яндекс Музыка' };
  const multiTrack = {
    ...ymTrack,
    alternate_sources: [
      { id: 'ym:111', source: 'yandex' },
      { id: 'yt:abc12345678', source: 'youtube' },
    ],
  };

  // Inside a YTM artist card or album, do NOT repeat "YT Music" on every single row
  assert.equal(shouldShowTrackSourceChip(ytmTrack, { primarySource: 'ytmusic' }), '');
  // On a Yandex artist card, supplementary SoundCloud track IS labeled
  assert.equal(shouldShowTrackSourceChip(scTrack, { primarySource: 'yandex' }), 'single');
  // Explicit showSourceChip (e.g. supplementary section) ALWAYS labels
  assert.equal(shouldShowTrackSourceChip(ymTrack, { primarySource: 'yandex', showSourceChip: true }), 'single');
  // Multi-source collapsed track ALWAYS shows source switcher chip
  assert.equal(shouldShowTrackSourceChip(multiTrack, { primarySource: 'yandex' }), 'multi');
  // In mixed search results (no primarySource), non-Yandex sources are labeled
  assert.equal(shouldShowTrackSourceChip(ytmTrack), 'single');
  assert.equal(shouldShowTrackSourceChip(ymTrack), '');
  // Unverified uploads are always labeled
  assert.equal(
    shouldShowTrackSourceChip({ ...ytmTrack, release_tier: 'unverified' }, { primarySource: 'ytmusic' }),
    'single',
  );
});

test('normalizeCatalogSource and trackDedupeKey separate distinct versions while folding yo', () => {
  assert.equal(normalizeCatalogSource('youtube'), 'ytmusic');
  assert.equal(normalizeCatalogSource('YT'), 'ytmusic');
  assert.equal(normalizeCatalogSource('apple'), 'itunes');
  assert.equal(normalizeCatalogSource('yandex'), 'yandex');

  assert.equal(
    trackDedupeKey({ title: 'Тёмный путь', duration_sec: 150 }),
    trackDedupeKey({ title: 'темный путь', duration_sec: 151 }),
  );
  assert.notEqual(
    trackDedupeKey({ title: 'Песня', duration_sec: 150 }),
    trackDedupeKey({ title: 'Песня', version_tag: 'Live', duration_sec: 150 }),
  );
});
