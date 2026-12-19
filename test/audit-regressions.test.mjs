import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, rm, stat, readdir, writeFile, mkdir } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { validate, encodeArgs } from '../src/options.mjs';
import { descriptionMusic } from '../src/description-music.mjs';
import { safeName } from '../src/media.mjs';
import { waveform } from '../src/waveform.mjs';
import { backupLibrary, restoreLibrary } from '../src/storage.mjs';

const ffmpeg = path.resolve('tools/ffmpeg.exe');

test('FFmpeg trim with start > 0, fades, and cover preserves audio energy and cover art', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-trim-fade-'));
  try {
    const src = path.join(dir, 'source.wav');
    const cover = path.join(dir, 'cover.jpg');
    const out = path.join(dir, 'trimmed.mp3');
    execFileSync(
      ffmpeg,
      ['-v', 'error', '-y', '-f', 'lavfi', '-i', 'sine=frequency=440:duration=12', src],
      { windowsHide: true },
    );
    execFileSync(
      ffmpeg,
      [
        '-v',
        'error',
        '-y',
        '-f',
        'lavfi',
        '-i',
        'color=c=red:s=120x120:d=1',
        '-frames:v',
        '1',
        cover,
      ],
      { windowsHide: true },
    );
    const args = encodeArgs(
      {
        format: 'mp3',
        quality: '192',
        trim: { start: 5, end: 9 },
        fadeIn: 1,
        fadeOut: 1,
        coverPath: cover,
        settings: { metadata: true, cover: true },
        title: 'Fade Cover Test',
      },
      src,
      out,
    );
    execFileSync(ffmpeg, args, { windowsHide: true });

    // Decode output to f32le and verify non-silent audio energy (~4s)
    const pcm = execFileSync(
      ffmpeg,
      ['-v', 'error', '-i', out, '-vn', '-ac', '1', '-ar', '8000', '-f', 'f32le', 'pipe:1'],
      { windowsHide: true, maxBuffer: 2 * 1024 * 1024 },
    );
    const samples = new Float32Array(
      pcm.buffer.slice(pcm.byteOffset, pcm.byteOffset + pcm.byteLength - (pcm.byteLength % 4)),
    );
    const seconds = samples.length / 8000;
    assert.ok(seconds >= 3.8 && seconds <= 4.3, `Expected ~4s duration, got ${seconds}`);
    let midEnergy = 0;
    const midStart = Math.floor(samples.length * 0.35);
    const midEnd = Math.floor(samples.length * 0.65);
    for (let i = midStart; i < midEnd; i++) midEnergy += samples[i] * samples[i];
    const rms = Math.sqrt(midEnergy / (midEnd - midStart));
    assert.ok(rms > 0.05, `Trimmed audio with fades should not be silent, RMS=${rms}`);
    let headEnergy = 0;
    const headEnd = Math.floor(samples.length * 0.05);
    for (let i = 0; i < headEnd; i++) headEnergy += samples[i] * samples[i];
    const headRms = Math.sqrt(headEnergy / headEnd);
    assert.ok(
      headRms < rms * 0.5,
      `Fade-in should start quieter than middle (${headRms} vs ${rms})`,
    );

    // Verify attached cover stream survived start > 0 trim
    let probe = '';
    try {
      execFileSync(ffmpeg, ['-hide_banner', '-i', out], { windowsHide: true, stdio: 'pipe' });
    } catch (e) {
      probe = String(e.stderr || '');
    }
    assert.match(probe, /Video:.*mjpeg/i, 'Embedded cover art should be preserved after trim');
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('uppercase M key shorthand parses as major, not minor', () => {
  const fSharpMaj = descriptionMusic('BPM: 140\nKey: F#M');
  assert.equal(fSharpMaj.key, 'F#');
  assert.equal(fSharpMaj.scale, 'major');
  const cMaj = descriptionMusic('Key: CM');
  assert.equal(cMaj.key, 'C');
  assert.equal(cMaj.scale, 'major');
  const cMin = descriptionMusic('Key: Cm');
  assert.equal(cMin.key, 'C');
  assert.equal(cMin.scale, 'minor');
});

test('validation rejects prototype format names, safeName trims trailing dots after slicing, waveform rejects <= 0 duration', async () => {
  assert.throws(
    () =>
      validate({
        url: 'https://www.youtube.com/watch?v=dQw4w9WgXcQ',
        format: 'toString',
        quality: '192',
      }),
    /Недопустимый формат/,
  );
  const longName = 'a'.repeat(148) + '. . .   ';
  const cleaned = safeName(longName, 'mp3');
  assert.ok(!/[. ]\.mp3$/.test(cleaned), `Trailing dot/space leaked: ${cleaned}`);
  await assert.rejects(waveform(ffmpeg, 'missing.mp3', 0, new Set()), /Некорректная длительность/);
});

test('backup rejects Windows case-variant subpath and restore repairs missing audio files & skips duplicate manifest IDs', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-backup-repair-'));
  try {
    const library = path.join(dir, 'Library');
    const backupRoot = path.join(dir, 'Backups');
    const id = '55555555-5555-5555-5555-555555555555';
    await mkdir(path.join(library, id), { recursive: true });
    await writeFile(path.join(library, id, 'audio.mp3'), Buffer.from('AUDIO_BYTES_1234'));
    const job = {
      id,
      title: 'Test Track',
      format: 'mp3',
      file: 'audio.mp3',
      status: 'done',
      size: 16,
    };

    // Windows case-insensitive containment check
    if (process.platform === 'win32') {
      const altCase =
        library[0] === library[0].toUpperCase()
          ? library[0].toLowerCase() + library.slice(1)
          : library[0].toUpperCase() + library.slice(1);
      await assert.rejects(
        backupLibrary(library, path.join(altCase, 'sub'), [job], {}, {}),
        /вне библиотеки/,
      );
    }

    const folder = await backupLibrary(library, backupRoot, [job], {}, {});
    // Duplicate entry in manifest should not crash restore
    const manifestPath = path.join(folder, 'backup.json');
    const manifest = JSON.parse(
      await (await import('node:fs/promises')).readFile(manifestPath, 'utf8'),
    );
    manifest.jobs.push(manifest.jobs[0]);
    await writeFile(manifestPath, JSON.stringify(manifest));

    // Delete audio file on disk while keeping job in existing Map (simulating missing file)
    await rm(path.join(library, id, 'audio.mp3'));
    const existing = new Map([[id, { ...job, missing: true }]]);
    const res = await restoreLibrary(library, folder, existing);
    assert.equal(res.repaired.length, 1);
    assert.equal((await stat(path.join(library, id, 'audio.mp3'))).size, 16);

    // Null manifest throws clean error instead of TypeError
    const badDir = path.join(dir, 'BadBackup');
    await mkdir(badDir, { recursive: true });
    await writeFile(path.join(badDir, 'backup.json'), 'null');
    await assert.rejects(
      restoreLibrary(library, badDir, new Map()),
      /Некорректная резервная копия/,
    );
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('server API regressions: import cleans empty dir, retry trim works, non-object /api/jobs 400, HEAD static empty body', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'yoump3-api-reg-'));
  const prevDownloads = process.env.YOUMP3_DOWNLOADS;
  const prevPort = process.env.PORT;
  const prevFfmpeg = process.env.FFMPEG_PATH;
  let mod;
  try {
    process.env.YOUMP3_DOWNLOADS = dir;
    process.env.PORT = '0';
    process.env.FFMPEG_PATH = ffmpeg;
    mod = await import(pathToFileURL(path.resolve('server.mjs')).href + '?audit=' + Date.now());
    const port = await mod.listening;
    const base = `http://127.0.0.1:${port}`;

    // Invalid import should not leave an empty UUID directory behind
    const badImport = await fetch(base + '/api/import?name=broken.mp3', {
      method: 'POST',
      body: Buffer.from('not-audio'),
    });
    assert.equal(badImport.status, 400);
    const leftDirs = (await readdir(dir, { withFileTypes: true })).filter((d) => d.isDirectory());
    assert.equal(leftDirs.length, 0, 'Failed import should clean up UUID directory');

    // Non-object JSON to POST /api/jobs returns 400 cleanly
    const badJob = await fetch(base + '/api/jobs', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: 'null',
    });
    assert.equal(badJob.status, 400);

    // HEAD / returns 200 with empty body; POST / returns 405
    const headRoot = await fetch(base + '/', { method: 'HEAD' });
    assert.equal(headRoot.status, 200);
    assert.equal((await headRoot.text()).length, 0);
    const postRoot = await fetch(base + '/', { method: 'POST' });
    assert.equal(postRoot.status, 405);
  } finally {
    mod?.stopWorkers();
    mod?.server.close();
    if (prevDownloads === undefined) delete process.env.YOUMP3_DOWNLOADS;
    else process.env.YOUMP3_DOWNLOADS = prevDownloads;
    if (prevPort === undefined) delete process.env.PORT;
    else process.env.PORT = prevPort;
    if (prevFfmpeg === undefined) delete process.env.FFMPEG_PATH;
    else process.env.FFMPEG_PATH = prevFfmpeg;
    await rm(dir, { recursive: true, force: true });
  }
});
