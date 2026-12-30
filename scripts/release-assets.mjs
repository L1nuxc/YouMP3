import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { notesFor } from './release-notes.mjs';

const read = (file) => readFileSync(file, 'utf8').trim();
const { version } = JSON.parse(read('package.json'));
const notes = notesFor(version);
const config = JSON.parse(read('src-tauri/tauri.conf.json'));
if (
  !/^\d+\.\d+\.\d+$/.test(version) ||
  config.version !== version ||
  !read('src-tauri/Cargo.toml').includes('\nversion = "' + version + '"')
) {
  throw new Error('Synchronize package.json, Cargo.toml and tauri.conf.json before publishing.');
}

const dir = 'release/v' + version;
const source = 'src-tauri/target/release/bundle/nsis/YouMP3_' + version + '_x64-setup.exe';
const name = 'YouMP3-' + version + '-windows-x64-setup.exe';
const signature = read(source + '.sig');
const decode = (str) => Buffer.from(str, 'base64');
const packet = (str) => decode(decode(str).toString().split(/\r?\n/)[1]);
const key = packet(config.plugins.updater.pubkey);
const sig = packet(signature);
if (key.length !== 42 || sig.length !== 74 || !sig.subarray(2, 10).equals(key.subarray(2, 10))) {
  throw new Error('Unexpected updater signing key.');
}
mkdirSync(dir, { recursive: true });
copyFileSync(source, dir + '/' + name);
copyFileSync(source + '.sig', dir + '/' + name + '.sig');
const bytes = readFileSync(source);
const sha512 = createHash('sha512').update(bytes).digest('base64');
const when = new Date().toISOString();
const manifest = {
  version,
  notes,
  pub_date: when,
  platforms: {
    'windows-x86_64': {
      signature,
      url: 'https://github.com/L1nuxc/YouMP3/releases/download/v' + version + '/' + name,
    },
  },
};
writeFileSync(dir + '/latest.json', JSON.stringify(manifest, null, 2) + '\n');

// Electron 1.9.0 rejects lower versions. Only the legacy channels use the bridge number.
const legacy = [
  'version: 1.9.1',
  'files:',
  '  - url: ' + name,
  '    sha512: ' + sha512,
  '    size: ' + bytes.length,
  'path: ' + name,
  'sha512: ' + sha512,
  "releaseDate: '" + when + "'",
  'releaseName: YouMP3 ' + version,
  'releaseNotes: ' + JSON.stringify(notes),
  '',
].join('\n');
for (const channel of ['yoump3-v1', 'latest']) {
  writeFileSync(dir + '/' + channel + '.yml', legacy);
}
execFileSync('git', ['archive', '--format=zip', '--output=' + dir + '/YouMP3-source.zip', 'HEAD']);
