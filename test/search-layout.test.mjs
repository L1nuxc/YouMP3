import test from 'node:test';
import { searchCatalog } from '../src/catalog.mjs';
import assert from 'node:assert/strict';
import { alternateLayout, libraryMatcher } from '../public/artist-search.js';

test('layout correction preserves original input and recognizes either keyboard direction', () => {
  assert.equal(alternateLayout('rbyj'), 'кино');
  assert.equal(alternateLayout('ЬФВЛШВ'), 'madkid');
  assert.equal(alternateLayout('2024'), '');
  assert.equal(alternateLayout('кино remix'), '');
  assert.equal(alternateLayout('Я'), '');
  assert.ok(libraryMatcher('rbyj')('Группа Кино'));
  assert.ok(libraryMatcher('ьфвлшв')('madk1d'));
  assert.ok(libraryMatcher('мэдкид')('Песня', 'Madk1d'));
  assert.ok(libraryMatcher('lo-fi')('Lo Fi'));
  assert.ok(!libraryMatcher('!!!')('Песня'));
  assert.ok(libraryMatcher('!!!')('Песня!!!'));
  assert.ok(!libraryMatcher('rbyj')('Кипелов'));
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
