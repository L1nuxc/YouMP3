const { parentPort, workerData } = require('node:worker_threads');
const { spawn } = require('node:child_process');

const MAX_BYTES = 40 * 1024 * 1024;
let child = null;
let settled = false;

function killChild() {
  if (!child || child.exitCode !== null || child.killed) return;
  try {
    if (process.platform === 'win32' && child.pid) {
      spawn('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], {
        windowsHide: true,
        stdio: 'ignore',
      }).on('error', () => {});
    } else {
      child.kill('SIGKILL');
    }
  } catch {}
}

function fail(message) {
  if (settled) return;
  settled = true;
  killChild();
  parentPort.postMessage({ error: message });
}

parentPort.on('message', (msg) => {
  if (msg === 'cancel' || msg?.type === 'cancel') {
    settled = true;
    killChild();
  }
});

try {
  child = spawn(
    workerData.ffmpeg,
    [
      '-nostdin',
      '-v',
      'error',
      '-protocol_whitelist',
      'file,pipe',
      '-i',
      workerData.file,
      '-t',
      '180',
      '-vn',
      '-ac',
      '1',
      '-ar',
      '44100',
      '-f',
      'f32le',
      'pipe:1',
    ],
    { windowsHide: true, shell: false },
  );
  if (child.pid) parentPort.postMessage({ type: 'pid', pid: child.pid });

  const chunks = [];
  let total = 0;
  const timer = setTimeout(() => {
    fail('Не удалось прочитать аудио за отведённое время.');
  }, 90000);
  timer.unref();

  child.stdout.on('data', (chunk) => {
    if (settled) return;
    total += chunk.length;
    if (total > MAX_BYTES) {
      fail('Файл слишком велик для анализа.');
      return;
    }
    chunks.push(chunk);
  });

  child.stderr.on('data', () => {});

  child.on('error', () => {
    clearTimeout(timer);
    fail('Не удалось прочитать аудио.');
  });

  child.on('close', (code) => {
    clearTimeout(timer);
    if (settled) return;
    if (code !== 0) return fail('Не удалось прочитать аудио.');
    try {
      const b = Buffer.concat(chunks, total);
      const aligned = b.byteLength - (b.byteLength % 4);
      const signal = new Float32Array(b.buffer.slice(b.byteOffset, b.byteOffset + aligned));
      if (signal.length < 44100 * 5) return fail('Для анализа нужно хотя бы 5 секунд аудио.');
      let energy = 0;
      for (const s of signal) energy += s * s;
      if (!Number.isFinite(energy) || energy / signal.length < 1e-9) return fail('В файле тишина.');
      const Essentia = require('essentia.js/dist/essentia.js-core.umd.js'),
        wasm = require('essentia.js/dist/essentia-wasm.umd.js');
      const e = new Essentia(wasm),
        v = e.arrayToVector(signal),
        needs = workerData.needs || { bpm: true, key: true },
        rhythm = needs.bpm ? e.RhythmExtractor2013(v, 208, 'multifeature', 40) : null,
        key = needs.key ? e.KeyExtractor(v) : null;
      settled = true;
      parentPort.postMessage({
        ...(rhythm
          ? { bpm: Math.round(rhythm.bpm * 10) / 10, bpmConfidence: rhythm.confidence }
          : {}),
        ...(key ? { key: key.key, scale: key.scale, strength: key.strength } : {}),
        seconds: Math.round(signal.length / 44100),
        algorithm: 'Essentia',
      });
      v.delete();
    } catch (error) {
      fail(error.message);
    }
  });
} catch (error) {
  fail(error.message);
}
