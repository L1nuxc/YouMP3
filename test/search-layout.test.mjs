import test from 'node:test';
import { searchCatalog } from '../src/catalog.mjs';
import assert from 'node:assert/strict';
import {
  alternateLayout,
  editDistance,
  libraryMatcher,
  resolveAlias,
  searchTerms,
} from '../public/artist-search.js';

test('layout correction preserves original input and recognizes either keyboard direction', () => {
  assert.equal(alternateLayout('rbyj'), 'кино');
  assert.equal(alternateLayout('ЬФВЛШВ'), 'madkid');
  assert.equal(alternateLayout('2024'), '');
  assert.equal(alternateLayout('кино remix'), '');
  assert.equal(alternateLayout('Я'), '');
  assert.ok(libraryMatcher('rbyj')('Группа Кино'));
  assert.ok(libraryMatcher('ьфвлшв')('madk1d'));
  assert.ok(libraryMatcher('мэдкид')('Песня', 'Madk1d'));
  assert.ok(libraryMatcher('биг бейби тейп')('Gimme The Loot', 'Big Baby Tape'));
  assert.ok(libraryMatcher('елка')('Ёлка'));
  assert.ok(libraryMatcher('lo-fi')('Lo Fi'));
  assert.ok(!libraryMatcher('!!!')('Песня'));
  assert.ok(libraryMatcher('!!!')('Песня!!!'));
  assert.ok(!libraryMatcher('rbyj')('Кипелов'));
  assert.equal(resolveAlias('биг бейби тейп'), 'Big Baby Tape');
  assert.equal(resolveAlias('фараон'), 'PHARAOH');
  assert.equal(resolveAlias('киш'), 'Король и Шут');
  assert.ok(searchTerms('биг бейби тейп').includes('Big Baby Tape'));
  assert.equal(editDistance('скриптонит', 'скриптонкт', 2), 1);
});

test('smart Russian search ranks official tracks above karaoke/noise and resolves Russian aliases', async (t) => {
  t.mock.method(globalThis, 'fetch', async (url) => {
    const u = new URL(url);
    const q = u.searchParams.get('q') || '';
    if (u.pathname === '/search/artist') {
      if (/pharaoh/i.test(q)) {
        return Response.json({
          data: [
            { id: 66981722, name: 'Pharaoh', nb_fan: 27 },
            { id: 10216612, name: 'Pharaoh', nb_fan: 90256 },
          ],
        });
      }
      return Response.json({ data: [] });
    }
    if (u.pathname === '/search/track') {
      return Response.json({
        data: [
          {
            id: 10,
            title: 'Дико, например (Karaoke Version)',
            artist: { id: 999, name: 'Karaoke Band' },
            rank: 50000,
          },
          {
            id: 11,
            title: 'Дико, например',
            artist: { id: 10216612, name: 'Pharaoh' },
            rank: 450000,
          },
        ],
      });
    }
    return Response.json({ data: [] });
  });

  const res = await searchCatalog('фараон');
  assert.equal(res.topResult?.kind, 'artist');
  assert.equal(res.topResult?.item?.id, 10216612);
  assert.equal(res.tracks[0]?.id, 'dz:11');
});

test('catalogue switches layouts only with a corroborated result and no direct match', async (t) => {
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (url) => {
    const term = new URL(url).searchParams.get('q');
    requests.push(term);
    const names = {
      кино: 'Кино',
      madk1d: 'madk1d',
      radiohead: 'Radiohead',
      ghostterm: 'Other',
      rbyj: 'Wrong',
    };
    return Response.json({
      data: names[term] ? [{ id: requests.length, name: names[term], nb_fan: 50 }] : [],
    });
  });
  const result = await searchCatalog('rbyj', 'artists');
  assert.equal(result.query, 'rbyj');
  assert.equal(result.correctedQuery, 'кино');
  assert.equal(result.artists[0].name, 'Кино');
  const ru = await searchCatalog('ьфвлшв', 'artists');
  assert.equal(ru.artists[0].name, 'madk1d');
  assert.equal(ru.correctedQuery, 'madkid');
  const literal = await searchCatalog('radiohead', 'artists');
  assert.equal(literal.correctedQuery, undefined);
  assert.ok(!requests.includes(alternateLayout('radiohead')));
  const weak = await searchCatalog('ghostterm', 'artists');
  assert.equal(weak.correctedQuery, undefined);
  assert.equal(weak.artists[0].name, 'Other');
});
