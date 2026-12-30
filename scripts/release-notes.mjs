import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { releaseNotes } from '../public/release-notes.js';

export function notesFor(version) {
  const items = releaseNotes[version];
  if (
    Object.keys(releaseNotes)[0] !== version ||
    !Array.isArray(items) ||
    items.length < 1 ||
    items.length > 5 ||
    items.some((item) =>
      typeof item !== 'string' || !item.trim() || item.length > 200 || /[\r\n]/.test(item))
  ) {
    throw Error('Добавьте в начало public/release-notes.js от 1 до 5 коротких пунктов для ' + version);
  }
  return items.map((item) => '- ' + item.trim()).join('\n');
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { version } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
  console.log(notesFor(version));
}
