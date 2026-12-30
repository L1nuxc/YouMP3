import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { releaseNotes } from '../public/release-notes.js';
import { notesFor } from '../scripts/release-notes.mjs';

const { version } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));

test('the current update and installed history show the same short release notes', () => {
  const notes = notesFor(version);
  assert.ok(notes.length > 0 && notes.length <= 1200);
  assert.deepEqual(
    notes.split('\n').map((line) => line.slice(2)),
    releaseNotes[version],
  );
});

test('a new release cannot reuse the previous version’s description by accident', () => {
  assert.throws(() => notesFor('999.999.999'), /release-notes\.js/);
  assert.throws(() => notesFor(Object.keys(releaseNotes)[1]), /release-notes\.js/);
});
