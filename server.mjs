import { descriptionMusic } from './src/description-music.mjs';
import { correction } from './src/edits.mjs';
import http from 'node:http';
import { spawn } from 'node:child_process';
import { randomUUID, createHash } from 'node:crypto';
import {
  atomicJSON,
  readJSON,
  validJob,
  warnings,
  backupLibrary,
  restoreLibrary,
  storageReport,
  cleanStorage,
} from './src/storage.mjs';
import { terminateProcess } from './src/process.mjs';
import {
  mkdir,
  readFile,
  stat,
  readdir,
  unlink,
  rm,
  writeFile,
  rename,
  open,
  copyFile,
} from 'node:fs/promises';
import { safeName, rangeHeader } from './src/media.mjs';
import { searchOptions, startSearch } from './src/search.mjs';
import { waveform } from './src/waveform.mjs';
import { Worker } from 'node:worker_threads';
import { createReadStream, existsSync, constants as fsConstants } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { validate, conversionArgs, encodeArgs } from './src/options.mjs';
import { createMusicDb } from './src/music-db.mjs';
import { exportCollections, importCollections } from './src/music-backup.mjs';
import * as catalog from './src/catalog.mjs';
import { createAudioResolver } from './src/fast-resolver.mjs';
import * as lyrics from './src/lyrics.mjs';
import { createMusicRouter } from './src/music-routes.mjs';
import { createFirebaseSync } from './src/firebase-sync.mjs';
const root = path.dirname(fileURLToPath(import.meta.url)),
  downloads = process.env.YOUMP3_DOWNLOADS || path.join(root, 'downloads');
await mkdir(downloads, { recursive: true });
const ytdlp = process.env.YTDLP_PATH || path.join(root, 'tools', 'yt-dlp.exe');
const bundledFfmpeg = path.join(root, 'tools', 'ffmpeg.exe');
const ffmpeg =
  process.env.FFMPEG_PATH ||
  (process.platform === 'win32' && existsSync(bundledFfmpeg) ? bundledFfmpeg : 'ffmpeg');
const settingsPath = path.join(downloads, 'settings.json');
const preferencesPath = path.join(downloads, 'preferences.json');
const indexPath = path.join(downloads, 'library.json');
export let settings = { metadata: true, cover: true, folder: process.env.YOUMP3_EXPORTS || '' };
const [loadedSettings, loadedPreferences, stored, dirEntries] = await Promise.all([
  readJSON(settingsPath, {}, (v) => v && typeof v === 'object' && !Array.isArray(v)),
  readJSON(preferencesPath, {}, (v) => v && typeof v === 'object' && !Array.isArray(v)),
  readJSON(indexPath, [], (v) => Array.isArray(v) && v.every(validJob)),
  readdir(downloads, { withFileTypes: true }),
]);
Object.assign(settings, loadedSettings);
export async function setFolder(folder) {
  settings.folder = folder;
  await atomicJSON(settingsPath, settings);
  return settings;
}
const children = new Set();
const searches = new Map();
let maintenanceTask = null;
const waves = new Map(),
  descriptions = new Map();
const workers = new Set();
const workerPids = new Map();
function stopWorker(worker) {
  const pid = workerPids.get(worker);
  if (pid) {
    workerPids.delete(worker);
    terminateProcess({ pid });
  }
  try {
    worker.postMessage('cancel');
  } catch {}
  worker.terminate().catch(() => {});
}
export function stopWorkers() {
  firebaseSync?.stopTimers?.();
  for (const profile of Object.values(profiles)) profile.resolver.close();
  for (const child of children) terminateProcess(child);
  for (const worker of workers) stopWorker(worker);
  try {
    for (const profile of Object.values(profiles)) profile.db.close();
  } catch {}
}
let preferences = loadedPreferences;
let startupDirty = false;
const jobs = new Map(
  stored.map((j) => {
    if (!['done', 'error', 'canceled'].includes(j.status)) {
      j.status = 'queued';
      j.interrupted = true;
      delete j.error;
      startupDirty = true;
    }
    if (j.editing) {
      j.editing = false;
      startupDirty = true;
    } else {
      j.editing = false;
    }
    if (j.analysisStatus === 'running') {
      j.analysisStatus = 'idle';
      startupDirty = true;
    }
    return [j.id, j];
  }),
);
const jobsCache = new Map();
function invalidateJobsCache() {
  jobsCache.clear();
}
let saving = Promise.resolve();
function persist() {
  invalidateJobsCache();
  const task = atomicJSON(indexPath, [...jobs.values()]);
  saving = task.catch(() => {});
  return task;
}
const uuidPattern = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const orphanDirs = dirEntries.filter(
  (entry) => entry.isDirectory() && uuidPattern.test(entry.name) && !jobs.has(entry.name),
);
if (orphanDirs.length) {
  await Promise.all(
    orphanDirs.map(async (entry) => {
      const files = await readdir(path.join(downloads, entry.name));
      const file = files.find((f) =>
        /^(audio|edited-[a-f0-9-]+)\.(mp3|wav|flac|m4a|opus|ogg)$/.test(f),
      );
      if (file) {
        const s = await stat(path.join(downloads, entry.name, file));
        jobs.set(entry.name, {
          id: entry.name,
          title: 'Ранее скачанное аудио',
          format: path.extname(file).slice(1),
          file,
          status: 'done',
          progress: 100,
          size: s.size,
          created: s.birthtimeMs,
          service: 'archive',
        });
        startupDirty = true;
      }
    }),
  );
}
if (startupDirty) await persist();
// Keep the pre-existing music database for listeners. Studio files retain their paths.
function createProfile(mode, dir) {
  const db = createMusicDb(dir, mode);
  const resolver = createAudioResolver({
    db,
    cacheDir: path.join(dir, mode === 'studio' ? 'audio-cache-studio' : 'audio-cache'),
    ffmpeg,
    ytdlp,
    nodeBin: process.env.YOUMP3_NODE || 'node',
  });
  const handle = createMusicRouter({
    db,
    catalog,
    resolver,
    lyrics,
    jobs,
    downloads,
    settings,
    enqueueDownload: (options) => enqueueCatalogDownload({ ...options, mode }),
    onLibraryMutate: mode === 'listener' ? () => firebaseSync?.schedulePush?.() : undefined,
  });
  return { db, resolver, handle };
}
const profiles = {
  listener: createProfile('listener', downloads),
  studio: createProfile('studio', downloads),
};
const firebaseSync = createFirebaseSync({
  downloadsDir: downloads,
  db: profiles.listener.db,
});
if (process.env.YOUMP3_SEARCH_PLUGINS)
  profiles[preferences['app-mode'] === 'studio' ? 'studio' : 'listener'].resolver.warmup();

const legacyListenerJobs = profiles.listener.db.linkedJobIds();
function jobMode(job) {
  return job.libraryMode || (legacyListenerJobs.has(job.id) ? 'listener' : 'studio');
}
async function enqueueCatalogDownload({
  mode,
  url,
  service,
  format = 'mp3',
  quality = '320',
  title,
  artist,
  album,
  coverUrl,
}) {
  const options = validate({ url, service, format, quality });
  const duplicate = [...jobs.values()].find(
    (j) =>
      jobMode(j) === mode &&
      j.url === options.url &&
      j.format === options.format &&
      String(j.quality) === String(options.quality) &&
      !j.missing &&
      !j.deletedAt &&
      !['error', 'canceled'].includes(j.status),
  );
  if (duplicate) return { id: duplicate.id, duplicate: true };
  const catalogMeta =
    title || artist || album || coverUrl
      ? {
          title: String(title || '').slice(0, 500),
          artist: String(artist || '').slice(0, 200),
          album: String(album || '').slice(0, 200),
          coverUrl: String(coverUrl || '').slice(0, 1000),
        }
      : undefined;
  const job = {
    ...options,
    libraryMode: mode,
    id: randomUUID(),
    title: title || 'Ожидает загрузки',
    track: title || undefined,
    artist: artist || undefined,
    album: album || undefined,
    catalogMeta,
    status: 'queued',
    progress: 0,
    created: Date.now(),
    settings: { ...settings },
  };
  jobs.set(job.id, job);
  await persist();
  pump();
  return job.id;
}
let analyzing = false;
async function analyze(job) {
  analyzing = true;
  job.analysisStatus = 'running';
  delete job.analysisError;
  await persist();
  if (job.url && job.description === undefined) {
    try {
      const info = JSON.parse(
        await run(ytdlp, [
          '--ignore-config',
          '--skip-download',
          '--dump-single-json',
          '--no-playlist',
          '--socket-timeout',
          '12',
          '--js-runtimes',
          process.env.YOUMP3_NODE ? 'node:' + process.env.YOUMP3_NODE : 'node',
          '--',
          job.url,
        ]),
      );
      job.description = String(info.description || '').slice(0, 60000);
    } catch {
      job.descriptionWarning = 'Описание недоступно; используется локальный анализ.';
    }
  }
  job.descriptionAnalysis = descriptionMusic(job.description);
  const declared = job.descriptionAnalysis;
  const needs = { bpm: !declared.bpm, key: !declared.key };
  if (!needs.bpm && !needs.key) {
    job.analysisStatus = 'done';
    analyzing = false;
    await persist();
    return;
  }
  const worker = new Worker(new URL('./src/analyze.cjs', import.meta.url), {
    workerData: { ffmpeg, file: path.join(downloads, job.id, job.file), needs },
  });
  workers.add(worker);
  worker.once('exit', () => {
    workers.delete(worker);
    workerPids.delete(worker);
  });
  const timeout = setTimeout(() => stopWorker(worker), 180000);
  timeout.unref();
  let received = false;
  worker.on('message', async (result) => {
    if (result?.type === 'pid' && result.pid) {
      workerPids.set(worker, result.pid);
      return;
    }
    if (received) return;
    received = true;
    workerPids.delete(worker);
    if (result.error) {
      job.analysisStatus = 'error';
      job.analysisError = result.error;
    } else {
      job.analysisStatus = 'done';
      job.analysis = result;
    }
    clearTimeout(timeout);
    analyzing = false;
    await persist().catch(() => {});
  });
  worker.once('error', (error) => {
    job.analysisError = error.message;
  });
  worker.once('exit', async () => {
    clearTimeout(timeout);
    if (!received) {
      job.analysisStatus = 'error';
      job.analysisError ||= 'Анализ прерван.';
      analyzing = false;
      await persist().catch(() => {});
    }
  });
}
const owned = new Map();
let working = false;
async function pump() {
  if (working) return;
  working = true;
  try {
    let job;
    while ((job = [...jobs.values()].find((j) => j.status === 'queued'))) await processJob(job);
  } catch {
  } finally {
    working = false;
  }
}
async function exportJob(job) {
  if (!job.settings?.folder) return;
  try {
    const name = safeName(
      job.artist ? job.artist + ' — ' + (job.track || job.title) : job.title,
      job.format,
    );
    const src = path.join(downloads, job.id, job.file);
    let dest = null;
    for (let n = 0; n < 1000; n++) {
      const candidate = path.join(
        job.settings.folder,
        n === 0
          ? name
          : n === 1
            ? job.id.slice(0, 8) + ' — ' + name
            : job.id.slice(0, 8) + '-' + n + ' — ' + name,
      );
      try {
        await copyFile(src, candidate, fsConstants.COPYFILE_EXCL);
        dest = candidate;
        break;
      } catch (e) {
        if (e.code !== 'EEXIST') throw e;
      }
    }
    if (!dest) throw new Error('Не удалось подобрать свободное имя файла.');
    job.exported = dest;
    delete job.exportError;
  } catch (e) {
    job.exportError = 'Не удалось сохранить в папку: ' + e.message;
  }
}
async function fetchCover(url, dir) {
  const u = new URL(url);
  if (
    u.protocol !== 'https:' ||
    !['ytimg.com', 'sndcdn.com'].some(
      (domain) => u.hostname === domain || u.hostname.endsWith('.' + domain),
    )
  )
    throw new Error('Обложка недоступна.');
  const res = await fetch(url, { redirect: 'error', signal: AbortSignal.timeout(8000) });
  if (!res.ok) throw new Error('Обложка недоступна.');
  const chunks = [];
  let size = 0;
  for await (const chunk of res.body) {
    size += chunk.length;
    if (size > 8 * 1024 * 1024) {
      await res.body.cancel().catch(() => {});
      throw new Error('Обложка слишком большая.');
    }
    chunks.push(chunk);
  }
  const file = path.join(dir, 'thumbnail-image');
  await writeFile(file, Buffer.concat(chunks));
  return file;
}
function run(command, args, onLine = () => {}, owner) {
  return new Promise((resolve, reject) => {
    if (owner?.status === 'canceled') return reject(new Error('Отменено'));
    const p = spawn(command, args, { windowsHide: true, shell: false });
    p.stdout.setEncoding('utf8');
    p.stderr.setEncoding('utf8');
    let out = '',
      err = '',
      pending = '',
      settled = false;
    const cleanup = () => {
      clearTimeout(timeout);
      children.delete(p);
      if (owner && owned.get(owner.id) === p) owned.delete(owner.id);
    };
    const done = (error, value) => {
      if (settled) return;
      settled = true;
      cleanup();
      error ? reject(error) : resolve(value);
    };
    const timeout = setTimeout(
      () => {
        terminateProcess(p);
        done(new Error('Превышено время ожидания. Повторите задачу.'));
      },
      owner ? 1800000 : 90000,
    );
    timeout.unref();
    children.add(p);
    if (owner) owned.set(owner.id, p);
    p.stdout.on('data', (b) => {
      if (settled) return;
      out += b;
      if (out.length > 8 * 1024 * 1024) {
        terminateProcess(p);
        done(new Error('Слишком большой ответ инструмента.'));
        return;
      }
      pending += b;
      let lines = pending.split(/[\r\n]+/);
      pending = lines.pop();
      lines.forEach(onLine);
    });
    p.stderr.on('data', (b) => {
      if (!settled) err = (err + b).slice(-8000);
    });
    p.on('error', (e) => done(e));
    p.on('close', (code) => {
      cleanup();
      if (settled) return;
      if (pending) onLine(pending);
      if (owner?.status === 'canceled') return done(new Error('Отменено'));
      code === 0 ? done(null, out) : done(new Error(err || `Процесс завершился с кодом ${code}`));
    });
  });
}
async function cleanJobTempFiles(dir) {
  try {
    const entries = await readdir(dir);
    for (const f of entries) {
      if (/^source\./i.test(f) || /\.part$/i.test(f) || f === 'thumbnail-image') {
        await unlink(path.join(dir, f)).catch(() => {});
      }
    }
  } catch {}
}
async function processJob(job) {
  const dir = path.join(downloads, job.id);
  try {
    await mkdir(dir, { recursive: true });
    if (job.status === 'canceled') return;
    if (job.kind === 'trim') {
      const parent = jobs.get(job.parentId);
      if (!parent || parent.status !== 'done' || parent.deletedAt || parent.editing)
        throw new Error('Исходник недоступен.');
      job.status = 'converting';
      job.file = 'audio.' + job.format;
      invalidateJobsCache();
      if (parent.cover && job.settings.cover) {
        await copyFile(path.join(downloads, parent.id, 'cover.jpg'), path.join(dir, 'cover.jpg'));
        job.cover = true;
      }
      await run(
        ffmpeg,
        encodeArgs(
          { ...job, coverPath: job.cover ? path.join(dir, 'cover.jpg') : undefined },
          path.join(downloads, parent.id, parent.file),
          path.join(dir, job.file),
        ),
        () => {},
        job,
      );
      job.size = (await stat(path.join(dir, job.file))).size;
      job.progress = 100;
      if (job.status === 'canceled') return;
      await exportJob(job);
      if (job.status !== 'canceled') job.status = 'done';
      return;
    }
    await cleanJobTempFiles(dir);
    job.status = 'info';
    invalidateJobsCache();
    const info = JSON.parse(
      await run(
        ytdlp,
        [
          '--ignore-config',
          '--js-runtimes',
          process.env.YOUMP3_NODE ? 'node:' + process.env.YOUMP3_NODE : 'node',
          '--no-playlist',
          '--socket-timeout',
          '30',
          '--skip-download',
          '--dump-single-json',
          '--',
          job.url,
        ],
        () => {},
        job,
      ),
    );
    if (info.entries || info._type === 'playlist')
      throw new Error('Вставьте ссылку на отдельный трек, а не плейлист.');
    if (info.extractor_key && !/^(Youtube|Soundcloud)$/i.test(info.extractor_key))
      throw new Error('Ссылка должна вести на видео YouTube или трек SoundCloud.');
    if (info.is_live) throw new Error('Дождитесь окончания прямой трансляции.');
    if (
      [...jobs.values()].some(
        (j) =>
          j.id !== job.id &&
          jobMode(j) === jobMode(job) &&
          !j.deletedAt &&
          j.status === 'done' &&
          j.sourceId === info.id &&
          j.service === job.service,
      ) &&
      !job.force
    )
      throw new Error('Этот трек уже есть в библиотеке (распознана короткая ссылка).');
    job.description = String(info.description || '').slice(0, 60000);
    job.descriptionAnalysis = descriptionMusic(job.description);
    const meta = job.catalogMeta;
    job.title = String(meta?.title || info.track || info.title || 'Без названия').slice(0, 500);
    job.track = job.title;
    job.artist = String(meta?.artist || info.artist || info.creator || info.uploader || '').slice(
      0,
      200,
    );
    job.album = String(meta?.album || info.album || '').slice(0, 200);
    job.sourceId = info.id;
    job.duration = info.duration;
    job.status = 'downloading';
    await persist();
    await run(
      ytdlp,
      conversionArgs(job, dir),
      (line) => {
        const m = line.match(/download:\s*([\d.]+)%/);
        if (m) {
          const nextProgress = Math.min(99, Number(m[1]));
          if (nextProgress !== job.progress) {
            job.progress = nextProgress;
            invalidateJobsCache();
          }
        }
        if (line.includes('[ExtractAudio]')) {
          job.status = 'converting';
          job.progress = 99;
          invalidateJobsCache();
        }
      },
      job,
    );
    const source = (await readdir(dir)).find((f) =>
      /^source\.(m4a|webm|ogg|mp4|mp3|wav|flac|opus|aac|mka)$/.test(f),
    );
    if (!source) throw new Error('Исходная аудиодорожка не найдена.');
    job.status = 'converting';
    job.progress = 99;
    job.file = 'audio.' + job.format;
    invalidateJobsCache();
    const preferredCover = job.catalogMeta?.coverUrl || info.thumbnail;
    if (preferredCover && job.settings.cover) {
      let thumb = null;
      try {
        try {
          thumb = await fetchCover(preferredCover, dir);
        } catch {
          if (info.thumbnail && info.thumbnail !== preferredCover) {
            thumb = await fetchCover(info.thumbnail, dir);
          } else {
            throw new Error('cover unavailable');
          }
        }
        await run(
          ffmpeg,
          [
            '-nostdin',
            '-v',
            'error',
            '-y',
            '-protocol_whitelist',
            'file,pipe',
            '-i',
            thumb,
            '-frames:v',
            '1',
            '-vf',
            'scale=600:600:force_original_aspect_ratio=decrease',
            path.join(dir, 'cover.jpg'),
          ],
          () => {},
          job,
        );
        job.cover = true;
      } catch (e) {
        if (job.status === 'canceled') throw e;
        job.coverWarning = 'Обложка недоступна; аудио сохранено без неё.';
      } finally {
        if (thumb) await unlink(thumb).catch(() => {});
      }
    }
    await run(
      ffmpeg,
      encodeArgs(
        { ...job, coverPath: job.cover ? path.join(dir, 'cover.jpg') : undefined },
        path.join(dir, source),
        path.join(dir, job.file),
      ),
      () => {},
      job,
    );
    await unlink(path.join(dir, source)).catch(() => {});
    if (!job.file) throw new Error('Конвертация не создала файл.');
    job.size = (await stat(path.join(dir, job.file))).size;
    job.progress = 100;
    if (job.status === 'canceled') return;
    await exportJob(job);
    if (job.status !== 'canceled') job.status = 'done';
  } catch (e) {
    if (job.status !== 'canceled') {
      job.status = 'error';
      job.error = e.message.replaceAll(root, '[локальная папка]').slice(-2000);
    }
  } finally {
    await cleanJobTempFiles(dir);
    await persist().catch(() => {});
  }
}
function json(res, status, data) {
  res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8' });
  res.end(JSON.stringify(data));
}
async function bodyJSON(req, limit = 262144) {
  let size = 0,
    chunks = [];
  for await (const chunk of req) {
    size += chunk.length;
    if (size > limit) throw Object.assign(new Error('Слишком большой запрос'), { status: 413 });
    chunks.push(chunk);
  }
  try {
    const b = JSON.parse(Buffer.concat(chunks));
    if (!b || typeof b !== 'object' || Array.isArray(b)) throw Error();
    return b;
  } catch {
    throw Object.assign(new Error('Ожидается объект JSON'), { status: 400 });
  }
}
let healthCache = null;
async function checkBinary(bin, versionArgs) {
  if (bin.includes(path.sep) || bin.includes('/')) {
    try {
      const s = await stat(bin);
      return s.isFile() && s.size > 0;
    } catch {
      return false;
    }
  }
  try {
    await run(bin, versionArgs);
    return true;
  } catch {
    return false;
  }
}
async function getHealth() {
  if (healthCache?.ready) return healthCache;
  const [ytdlpOk, ffmpegOk] = await Promise.all([
    checkBinary(ytdlp, ['--version']),
    checkBinary(ffmpeg, ['-version']),
  ]);
  const result = { ready: ytdlpOk && ffmpegOk, ytdlp: ytdlpOk, ffmpeg: ffmpegOk };
  if (result.ready) healthCache = result;
  return result;
}
const assetCache = new Map();
async function readAsset(asset) {
  const full = path.join(root, 'public', asset);
  const s = await stat(full);
  const cached = assetCache.get(asset);
  if (cached && cached.mtimeMs === s.mtimeMs && cached.size === s.size) return cached;
  const buf = await readFile(full);
  const entry = {
    buf,
    mtimeMs: s.mtimeMs,
    size: s.size,
    etag: `"${s.size}-${Math.trunc(s.mtimeMs)}"`,
  };
  assetCache.set(asset, entry);
  return entry;
}
const validPreferences = (b) =>
  b &&
  typeof b === 'object' &&
  !Array.isArray(b) &&
  Object.entries(b).every(
    ([k, v]) => /^[a-z-]{1,40}$/.test(k) && typeof v === 'string' && v.length <= 1024 * 1024,
  );
export const server = http.createServer(async (req, res) => {
  try {
    if (!/^((127\.0\.0\.1|localhost):\d+)$/.test(req.headers.host || ''))
      return json(res, 403, { error: 'Только локальное подключение' });
    const origin = req.headers.origin;
    if (origin && origin !== `http://${req.headers.host}`)
      return json(res, 403, { error: 'Недопустимый источник' });
    res.setHeader('X-Content-Type-Options', 'nosniff');
    res.setHeader('Referrer-Policy', 'strict-origin-when-cross-origin');
    const u = new URL(req.url, 'http://localhost');
    if (u.pathname.startsWith('/api/auth/')) {
      if (u.pathname === '/api/auth/state' && req.method === 'GET') {
        return json(res, 200, firebaseSync.getState());
      }
      if (u.pathname === '/api/auth/web-config' && req.method === 'GET') {
        const cfg = firebaseSync.getWebConfig();
        if (!cfg) return json(res, 404, { error: 'Firebase ещё не настроен' });
        return json(res, 200, cfg);
      }
      if (u.pathname === '/api/auth/config' && req.method === 'POST') {
        const body = await bodyJSON(req);
        return json(res, 200, firebaseSync.saveConfig(body.config ?? body));
      }
      if (u.pathname === '/api/auth/google/start' && req.method === 'POST') {
        if (!firebaseSync.getState().configured) {
          return json(res, 400, { error: 'Сначала подключите firebaseConfig' });
        }
        const nonce = firebaseSync.createAuthState();
        const port = server.address()?.port || Number(process.env.PORT || 3210);
        return json(res, 200, {
          authUrl: `http://localhost:${port}/auth-google.html?state=${encodeURIComponent(nonce)}`,
        });
      }
      if (u.pathname === '/api/auth/google/callback' && req.method === 'POST') {
        const body = await bodyJSON(req);
        return json(res, 200, await firebaseSync.completeGoogleLogin(body));
      }
      if (u.pathname === '/api/auth/sync' && req.method === 'POST') {
        return json(res, 200, await firebaseSync.syncNow());
      }
      if (u.pathname === '/api/auth/logout' && req.method === 'POST') {
        return json(res, 200, firebaseSync.logout());
      }
      return json(res, 404, { error: 'Не найдено' });
    }
    const requestedMode = req.headers['x-yoump3-mode'] || u.searchParams.get('mode');
    const mode = requestedMode === 'studio' ? 'studio' : 'listener';
    const jobScope = requestedMode === 'listener' || requestedMode === 'studio' ? mode : null;
    if (maintenanceTask && req.method === 'POST' && u.pathname !== '/api/search')
      return json(res, 409, { error: 'Дождитесь завершения резервного копирования.' });
    res.setHeader(
      'Content-Security-Policy',
      u.pathname === '/auth-google.html'
        ? "default-src 'self'; script-src 'self' 'unsafe-inline' https://www.gstatic.com https://apis.google.com https://*.firebaseapp.com https://accounts.google.com; style-src 'self' 'unsafe-inline'; img-src 'self' data: https://*.googleusercontent.com; frame-src 'self' https://*.firebaseapp.com https://accounts.google.com; connect-src 'self' https://*.googleapis.com https://*.firebaseapp.com https://www.gstatic.com; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
        : "default-src 'self'; script-src 'self' https://w.soundcloud.com; style-src 'self' 'unsafe-inline'; img-src 'self' data: https://*.ytimg.com https://*.sndcdn.com https://*.dzcdn.net https://*.googleusercontent.com https://api.deezer.com; media-src 'self' blob:; frame-src https://www.youtube-nocookie.com https://w.soundcloud.com; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
    );
    if (
      (u.pathname.startsWith('/api/catalog/') || u.pathname.startsWith('/api/music/')) &&
      (await profiles[mode].handle(req, res, u))
    )
      return;
    if (u.pathname === '/api/preferences') {
      if (req.method === 'GET') return json(res, 200, preferences);
      if (req.method !== 'POST') return json(res, 405, { error: 'Метод не поддерживается' });
      const b = await bodyJSON(req, 2 * 1024 * 1024);
      if (!validPreferences(b))
        return json(res, 400, { error: 'Некорректные настройки интерфейса' });
      preferences = b;
      await atomicJSON(path.join(downloads, 'preferences.json'), preferences);
      return json(res, 200, { ok: true });
    }
    const libraryAction = u.pathname.match(/^\/api\/(trash|restore|retry)\/([a-f0-9-]+)$/);
    if (libraryAction && req.method === 'POST') {
      const j = jobs.get(libraryAction[2]);
      if (!j) return json(res, 404, { error: 'Трек не найден.' });
      if (
        j.editing ||
        j.analysisStatus === 'running' ||
        !['done', 'error', 'canceled'].includes(j.status)
      )
        return json(res, 409, { error: 'Дождитесь завершения операции.' });
      if (libraryAction[1] === 'trash') j.deletedAt = Date.now();
      else if (libraryAction[1] === 'restore') delete j.deletedAt;
      else {
        if (
          (!j.url && j.kind !== 'trim') ||
          j.deletedAt ||
          !['error', 'canceled'].includes(j.status)
        )
          return json(res, 400, { error: 'Повтор доступен для неудачной загрузки.' });
        j.status = 'queued';
        j.progress = 0;
        delete j.error;
      }
      await persist();
      pump();
      return json(res, 200, { ok: true });
    }
    const scopedJobs = () => [...jobs.values()].filter((j) => !jobScope || jobMode(j) === jobScope);
    if (u.pathname === '/api/storage' && req.method === 'GET') {
      const report = await storageReport(downloads, scopedJobs());
      invalidateJobsCache();
      return json(res, 200, { ...report, warnings });
    }
    if (u.pathname === '/api/storage/clean' && req.method === 'POST') {
      const b = await bodyJSON(req);
      if (isBusy()) return json(res, 409, { error: 'Дождитесь завершения задач.' });
      await withMaintenance(async () => {
        const snapshot = scopedJobs();
        const purgeIds =
          b.purge === true ? snapshot.filter((j) => j.deletedAt).map((j) => j.id) : [];
        await cleanStorage(downloads, snapshot, b.purge === true);
        for (const id of purgeIds) {
          jobs.delete(id);
          waves.delete(id);
        }
        await persist();
      });
      return json(res, 200, { ok: true });
    }
    const editRoute = u.pathname.match(/^\/api\/(correct|metadata|art)\/([a-f0-9-]+)$/);
    if (editRoute && req.method === 'POST') {
      const j = jobs.get(editRoute[2]);
      if (!j || j.status !== 'done' || j.deletedAt)
        return json(res, 404, { error: 'Готовый трек не найден.' });
      if (j.editing || j.analysisStatus === 'running')
        return json(res, 409, { error: 'Дождитесь завершения текущей операции.' });
      if (editRoute[1] === 'correct') {
        try {
          const b = await bodyJSON(req);
          j.manualAnalysis = b.reset ? null : correction(b);
          await persist();
          return json(res, 200, { ok: true });
        } catch (e) {
          return json(res, 400, { error: e.message });
        }
      }
      const dir = path.join(downloads, j.id);
      if (editRoute[1] === 'art') {
        j.editing = true;
        invalidateJobsCache();
        const temp = path.join(dir, 'custom-image');
        try {
          const chunks = [];
          let size = 0;
          for await (const b of req) {
            size += b.length;
            if (size > 5 * 1024 * 1024) return json(res, 413, { error: 'Обложка до 5 МБ.' });
            chunks.push(b);
          }
          await writeFile(temp, Buffer.concat(chunks));
          await run(ffmpeg, [
            '-nostdin',
            '-v',
            'error',
            '-y',
            '-protocol_whitelist',
            'file,pipe',
            '-i',
            temp,
            '-frames:v',
            '1',
            '-vf',
            'scale=800:800:force_original_aspect_ratio=decrease',
            path.join(dir, 'pending-cover.jpg'),
          ]);
          j.pendingCover = true;
          invalidateJobsCache();
          return json(res, 200, { ok: true });
        } catch {
          return json(res, 400, { error: 'Не удалось прочитать изображение.' });
        } finally {
          j.editing = false;
          invalidateJobsCache();
          await unlink(temp).catch(() => {});
        }
      }
      const b = await bodyJSON(req);
      if (j.editing || j.analysisStatus === 'running' || j.deletedAt)
        return json(res, 409, { error: 'Дождитесь завершения текущей операции.' });
      const title = String(b.title || '')
          .trim()
          .slice(0, 200),
        artist = String(b.artist || '')
          .trim()
          .slice(0, 160),
        album = String(b.album || '')
          .trim()
          .slice(0, 200);
      if (!title) return json(res, 400, { error: 'Укажите название.' });
      j.editing = true;
      invalidateJobsCache();
      try {
        const usePending = j.pendingCover && b.usePendingCover !== false;
        const cover = b.removeCover
          ? null
          : usePending
            ? 'pending-cover.jpg'
            : j.cover
              ? 'cover.jpg'
              : null;
        const previousFile = j.file;
        const file = 'edited-' + randomUUID() + '.' + j.format;
        const options = {
          ...j,
          title,
          track: title,
          artist,
          album,
          trim: null,
          settings: { ...j.settings, metadata: true, cover: !!cover },
          quality: j.quality || (['wav', 'flac'].includes(j.format) ? '16' : '192'),
          coverPath: cover ? path.join(dir, cover) : null,
        };
        await run(ffmpeg, encodeArgs(options, path.join(dir, j.file), path.join(dir, file)));
        if (cover === 'pending-cover.jpg')
          await copyFile(path.join(dir, cover), path.join(dir, 'cover.jpg'));
        else if (b.removeCover) await unlink(path.join(dir, 'cover.jpg')).catch(() => {});
        Object.assign(j, {
          title,
          track: title,
          artist,
          album,
          file,
          cover: !!cover,
          pendingCover: false,
          modified: Date.now(),
          size: (await stat(path.join(dir, file))).size,
        });
        await exportJob(j);
        j.editing = false;
        await persist();
        await unlink(path.join(dir, previousFile)).catch(() => {});
        await unlink(path.join(dir, 'pending-cover.jpg')).catch(() => {});
        return json(res, 200, { ok: true });
      } catch (e) {
        return json(res, 500, { error: e.message });
      } finally {
        j.editing = false;
        invalidateJobsCache();
      }
    }
    const waveMatch = u.pathname.match(/^\/api\/wave\/([a-f0-9-]+)$/);
    if (waveMatch && req.method === 'GET') {
      const j = jobs.get(waveMatch[1]);
      if (!j || j.status !== 'done' || j.deletedAt)
        return json(res, 404, { error: 'Аудио недоступно.' });
      if (j.editing) return json(res, 409, { error: 'Дождитесь завершения текущей операции.' });
      const existingWave = waves.get(j.id);
      if (!existingWave || existingWave.status === 'error') {
        if (waves.size >= 60) {
          const oldest = [...waves.entries()].find(([, v]) => v.status !== 'running')?.[0];
          if (oldest) waves.delete(oldest);
        }
        const state = { status: 'running' };
        waves.set(j.id, state);
        (async () => {
          try {
            const cache = path.join(downloads, j.id, 'wave.json');
            try {
              const data = JSON.parse(await readFile(cache, 'utf8'));
              Object.assign(state, { status: 'done', ...data });
              return;
            } catch {}
            if (!j.duration || j.duration <= 0) {
              let text = '';
              try {
                await run(ffmpeg, [
                  '-nostdin',
                  '-hide_banner',
                  '-protocol_whitelist',
                  'file,pipe',
                  '-i',
                  path.join(downloads, j.id, j.file),
                ]);
              } catch (e) {
                text = e.message;
              }
              const m = text.match(/Duration:\s*(\d+):(\d+):([\d.]+)/);
              const parsedDuration = m ? +m[1] * 3600 + +m[2] * 60 + +m[3] : 0;
              if (!parsedDuration || parsedDuration <= 0)
                throw new Error('Не удалось определить длительность.');
              j.duration = parsedDuration;
              await persist().catch(() => {});
            }
            const data = await waveform(
              ffmpeg,
              path.join(downloads, j.id, j.file),
              j.duration,
              children,
            );
            await writeFile(cache, JSON.stringify(data));
            Object.assign(state, { status: 'done', ...data });
          } catch (e) {
            Object.assign(state, { status: 'error', error: e.message });
          }
        })();
      }
      return json(res, 200, waves.get(j.id));
    }
    const detailsMatch = u.pathname.match(/^\/api\/description\/([\w-]{11})$/);
    if (detailsMatch && req.method === 'GET') {
      const id = detailsMatch[1];
      const existingDesc = descriptions.get(id);
      if (!existingDesc || existingDesc.status === 'error') {
        if ([...descriptions.values()].filter((d) => d.status === 'running').length >= 2)
          return json(res, 429, { error: 'Дождитесь загрузки описания.' });
        if (descriptions.size > 40) {
          const oldest = [...descriptions.entries()].find(([, v]) => v.status !== 'running')?.[0];
          if (oldest) descriptions.delete(oldest);
        }
        const state = { status: 'running' };
        descriptions.set(id, state);
        const task = startSearch(
          ytdlp,
          { service: 'youtube', query: id, page: 1, details: true },
          children,
        );
        task.promise.then(
          (data) => Object.assign(state, { status: 'done', ...data }),
          (e) => Object.assign(state, { status: 'error', error: e.message }),
        );
      }
      return json(res, 200, descriptions.get(id));
    }
    if (u.pathname === '/api/search' && req.method === 'POST') {
      let options;
      try {
        options = searchOptions(await bodyJSON(req));
      } catch (e) {
        return json(res, 400, { error: e.message });
      }
      for (const [id, s] of searches)
        if (Date.now() - s.created > 300000) {
          s.cancel();
          searches.delete(id);
        }
      const cached = [...searches.values()].find(
        (s) => s.key === JSON.stringify(options) && s.status === 'done',
      );
      if (cached) return json(res, 200, { id: cached.id });
      if ([...searches.values()].filter((s) => s.status === 'running').length >= 2)
        return json(res, 429, { error: 'Дождитесь завершения поиска или отмените его.' });
      if (searches.size >= 30) {
        const old = [...searches.values()].find((s) => s.status !== 'running');
        if (old) searches.delete(old.id);
      }
      const task = startSearch(ytdlp, options, children),
        id = randomUUID(),
        s = {
          id,
          key: JSON.stringify(options),
          status: 'running',
          created: Date.now(),
          items: [],
          cancel: task.cancel,
        };
      searches.set(id, s);
      task.promise.then(
        (items) => {
          if (s.status === 'running') {
            s.items = items;
            s.status = 'done';
          }
        },
        (e) => {
          if (s.status === 'running') {
            s.status = 'error';
            s.error = e.message;
          }
        },
      );
      return json(res, 202, { id });
    }
    const searchMatch = u.pathname.match(/^\/api\/search\/([a-f0-9-]+)$/);
    if (searchMatch) {
      const s = searches.get(searchMatch[1]);
      if (!s) return json(res, 404, { error: 'Поиск устарел. Повторите запрос.' });
      if (req.method === 'DELETE') {
        if (s.status === 'running') {
          s.status = 'canceled';
          s.cancel();
        }
        return json(res, 200, { ok: true });
      }
      if (req.method !== 'GET') return json(res, 405, { error: 'Метод не поддерживается' });
      const { cancel, key, ...data } = s;
      return json(res, 200, data);
    }
    if (u.pathname === '/api/settings') {
      if (req.method === 'POST') {
        const b = await bodyJSON(req);
        if (typeof b.metadata === 'boolean') settings.metadata = b.metadata;
        if (typeof b.cover === 'boolean') settings.cover = b.cover;
        await atomicJSON(settingsPath, settings);
      }
      return json(res, 200, settings);
    }
    const action = u.pathname.match(/^\/api\/(cancel|edit|trim)\/([a-f0-9-]+)$/);
    if (action && req.method === 'POST') {
      const j = jobs.get(action[2]);
      if (!j) return json(res, 404, { error: 'Трек не найден' });
      if (action[1] === 'cancel') {
        if (['done', 'error', 'canceled'].includes(j.status))
          return json(res, 409, { error: 'Задача уже завершена' });
        j.status = 'canceled';
        terminateProcess(owned.get(j.id));
        await persist();
        return json(res, 200, { ok: true });
      }
      const b = await bodyJSON(req);
      if (action[1] === 'edit') {
        if (typeof b.favorite === 'boolean') j.favorite = b.favorite;
        if (Array.isArray(b.tags))
          j.tags = [
            ...new Set(
              b.tags
                .filter((t) => typeof t === 'string')
                .map((t) => t.trim().slice(0, 32))
                .filter(Boolean),
            ),
          ].slice(0, 15);
        await persist();
        return json(res, 200, { ok: true });
      }
      const start = Number(b.start),
        end = Number(b.end);
      if (
        j.status !== 'done' ||
        j.deletedAt ||
        j.editing ||
        !Number.isFinite(start) ||
        !Number.isFinite(end) ||
        start < 0 ||
        end <= start ||
        end - start > 21600 ||
        (j.duration && end > j.duration + 0.1)
      )
        return json(res, 400, { error: 'Укажите корректное начало и конец фрагмента.' });
      const job = {
        id: randomUUID(),
        libraryMode: jobMode(j),
        parentId: j.id,
        kind: 'trim',
        trim: { start, end },
        fadeIn: Math.max(0, Math.min(10, (end - start) / 2, Number(b.fadeIn) || 0)),
        fadeOut: Math.max(0, Math.min(10, (end - start) / 2, Number(b.fadeOut) || 0)),
        title: j.title + ' (фрагмент)',
        artist: j.artist,
        track: (j.track || j.title) + ' (фрагмент)',
        album: j.album,
        format: j.format === 'ogg' ? 'mp3' : j.format,
        quality: j.quality || (['wav', 'flac'].includes(j.format) ? '16' : '192'),
        status: 'queued',
        created: Date.now(),
        progress: 0,
        service: j.service,
        tags: j.tags || [],
        settings: { ...settings },
        duration: end - start,
      };
      jobs.set(job.id, job);
      await persist();
      pump();
      return json(res, 202, { id: job.id });
    }
    if (u.pathname === '/api/import' && req.method === 'POST') {
      const name = u.searchParams.get('name') || 'audio.mp3',
        ext = path.extname(name).slice(1).toLowerCase();
      if (!['mp3', 'wav', 'flac', 'm4a', 'opus', 'ogg'].includes(ext))
        return json(res, 400, { error: 'Поддерживаются MP3, WAV, FLAC, M4A, Opus и OGG.' });
      const id = randomUUID(),
        dir = path.join(downloads, id);
      await mkdir(dir);
      const file = 'audio.' + ext;
      const cleanupImportDir = () => rm(dir, { recursive: true, force: true }).catch(() => {});
      let size = 0;
      const handle = await open(path.join(dir, file), 'w');
      try {
        for await (const b of req) {
          size += b.length;
          if (size > 200 * 1024 * 1024)
            throw Object.assign(new Error('Лимит импорта — 200 МБ.'), { status: 413 });
          await handle.write(b);
        }
      } catch (e) {
        await handle.close().catch(() => {});
        await cleanupImportDir();
        return json(res, e.status || 500, {
          error: e.status ? e.message : 'Не удалось сохранить файл при импорте.',
        });
      }
      await handle.close();
      if (!size) {
        await cleanupImportDir();
        return json(res, 400, { error: 'Файл пуст.' });
      }
      let probe = '';
      try {
        await run(ffmpeg, [
          '-nostdin',
          '-hide_banner',
          '-protocol_whitelist',
          'file,pipe',
          '-i',
          path.join(dir, file),
        ]);
      } catch (e) {
        probe = e.message;
      }
      const durationMatch = probe.match(/Duration:\s*(\d+):(\d+):([\d.]+)/);
      const seconds = durationMatch
        ? Number(durationMatch[1]) * 3600 + Number(durationMatch[2]) * 60 + Number(durationMatch[3])
        : 0;
      if (!durationMatch || !/Audio:/i.test(probe) || !Number.isFinite(seconds) || seconds <= 0) {
        await cleanupImportDir();
        return json(res, 400, { error: 'Не удалось прочитать аудиофайл.' });
      }
      const tag = (key) =>
        probe.match(new RegExp('^\\s*' + key + '\\s*:\\s*(.+)$', 'im'))?.[1]?.trim();
      const title = (
        tag('title') ||
        path
          .basename(name)
          .replace(/\.[^.]+$/, '')
          .trim() ||
        'Без названия'
      ).slice(0, 200);
      const artist = (tag('artist') || '').slice(0, 160);
      const album = (tag('album') || '').slice(0, 200);
      const job = {
        id,
        title,
        track: title,
        artist,
        album,
        duration: seconds,
        libraryMode: jobScope || 'studio',
        service: 'import',
        format: ext,
        file,
        status: 'done',
        progress: 100,
        size,
        created: Date.now(),
      };
      jobs.set(id, job);
      await persist();
      return json(res, 201, { id });
    }
    const am = u.pathname.match(/^\/api\/analyze\/([a-f0-9-]+)$/);
    if (am && req.method === 'POST') {
      const job = jobs.get(am[1]);
      if (!job || job.status !== 'done' || job.deletedAt)
        return json(res, 404, { error: 'Готовый файл не найден.' });
      if (analyzing || job.editing)
        return json(res, 409, { error: 'Дождитесь завершения анализа.' });
      analyze(job).catch(async (e) => {
        analyzing = false;
        job.analysisStatus = 'error';
        job.analysisError = e.message;
        await persist().catch(() => {});
      });
      return json(res, 202, { ok: true });
    }
    if (u.pathname === '/api/health') {
      if (req.method !== 'GET') return json(res, 405, { error: 'Метод не поддерживается' });
      const result = await getHealth();
      return json(res, 200, result);
    }
    if (u.pathname === '/api/jobs' && req.method === 'GET') {
      while (true) {
        const pendingSave = saving;
        await pendingSave;
        if (pendingSave === saving) break;
      }
      const trash = u.searchParams.has('trash');
      const compact = u.searchParams.has('compact');
      const cacheKey =
        (jobScope === 'listener' ? 4 : jobScope === 'studio' ? 8 : 0) |
        (trash ? 2 : 0) |
        (compact ? 1 : 0);
      let cached = jobsCache.get(cacheKey);
      if (!cached) {
        const payload = [...jobs.values()]
          .filter(
            (j) => (!jobScope || jobMode(j) === jobScope) && (trash ? j.deletedAt : !j.deletedAt),
          )
          .map(({ file, description, ...j }) => (compact ? j : { ...j, description }));
        const text = JSON.stringify(payload);
        const tag = '"' + createHash('sha256').update(text).digest('hex') + '"';
        cached = { text, tag };
        jobsCache.set(cacheKey, cached);
      }
      res.setHeader('ETag', cached.tag);
      if (req.headers['if-none-match'] === cached.tag) {
        res.writeHead(304);
        return res.end();
      }
      res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
      return res.end(cached.text);
    }

    if (u.pathname === '/api/jobs' && req.method === 'POST') {
      if (!req.headers['content-type']?.startsWith('application/json'))
        return json(res, 415, { error: 'Ожидается JSON' });
      const input = await bodyJSON(req, 4096);
      let options;
      try {
        options = validate(input);
      } catch (e) {
        return json(res, 400, { error: e.message });
      }
      const duplicate = [...jobs.values()].find(
        (j) =>
          jobMode(j) === (jobScope || 'studio') &&
          j.url === options.url &&
          !j.deletedAt &&
          !['error', 'canceled'].includes(j.status),
      );
      if (duplicate && input.force !== true)
        return json(res, 409, {
          error: 'Эта ссылка уже в библиотеке или очереди.',
          duplicateId: duplicate.id,
        });
      const job = {
        ...options,
        libraryMode: jobScope || 'studio',
        id: randomUUID(),
        title: 'Ожидает загрузки',
        status: 'queued',
        progress: 0,
        created: Date.now(),
        force: input.force === true,
        settings: { ...settings },
      };
      jobs.set(job.id, job);
      await persist();
      pump();
      return json(res, 202, { id: job.id });
    }
    const media = u.pathname.match(/^\/api\/(stream|cover)\/([a-f0-9-]+)$/);
    if (media) {
      if (!['GET', 'HEAD'].includes(req.method))
        return json(res, 405, { error: 'Метод не поддерживается' });
      const j = jobs.get(media[2]);
      if (!j || j.deletedAt || j.status !== 'done')
        return json(res, 404, { error: 'Файл недоступен' });
      const cover = media[1] === 'cover';
      if (cover && !j.cover) return json(res, 404, { error: 'Нет обложки' });
      const file = path.join(downloads, j.id, cover ? 'cover.jpg' : j.file);
      let s;
      try {
        s = await stat(file);
      } catch {
        if (!cover && !j.missing) {
          j.missing = true;
          invalidateJobsCache();
        }
        return json(res, 404, { error: 'Файл отсутствует на диске.' });
      }
      if (!cover && j.missing) {
        j.missing = false;
        invalidateJobsCache();
      }
      if (cover) {
        const etag = `"${s.size}-${Math.trunc(s.mtimeMs)}"`;
        res.setHeader('ETag', etag);
        res.setHeader('Cache-Control', 'private, max-age=300');
        if (req.headers['if-none-match'] === etag) {
          res.writeHead(304);
          return res.end();
        }
      }
      let range;
      if (req.headers.range) {
        range = rangeHeader(req.headers.range, s.size);
        if (!range) {
          res.writeHead(416, { 'Content-Range': 'bytes */' + s.size });
          return res.end();
        }
      }
      const mime = cover
        ? 'image/jpeg'
        : {
            mp3: 'audio/mpeg',
            wav: 'audio/wav',
            m4a: 'audio/mp4',
            flac: 'audio/flac',
            opus: 'audio/ogg',
            ogg: 'audio/ogg',
          }[j.format] || 'application/octet-stream';
      res.writeHead(range ? 206 : 200, {
        'Content-Type': mime,
        'Accept-Ranges': 'bytes',
        'Content-Length': range ? range.end - range.start + 1 : s.size,
        ...(range ? { 'Content-Range': `bytes ${range.start}-${range.end}/${s.size}` } : {}),
      });
      if (req.method === 'HEAD') return res.end();
      const stream = createReadStream(file, range || {});
      res.on('close', () => stream.destroy());
      stream.on('error', () => res.destroy());
      return stream.pipe(res);
    }
    const match = u.pathname.match(/^\/api\/files\/([a-f0-9-]+)$/);
    if (match && ['GET', 'HEAD'].includes(req.method)) {
      const j = jobs.get(match[1]);
      if (!j || j.deletedAt || j.status !== 'done')
        return json(res, 404, { error: 'Файл не найден' });
      const file = path.join(downloads, j.id, j.file);
      let info;
      try {
        info = await stat(file);
      } catch {
        return json(res, 404, {
          error: 'Файл отсутствует на диске. Восстановите копию или загрузите снова.',
        });
      }
      const name = safeName(j.artist ? j.artist + ' — ' + (j.track || j.title) : j.title, j.format),
        encoded = encodeURIComponent(name).replace(
          /[!'()*]/g,
          (c) => '%' + c.charCodeAt(0).toString(16).toUpperCase(),
        );
      res.writeHead(200, {
        'Content-Type': 'application/octet-stream',
        'Content-Length': info.size,
        'Content-Disposition': `attachment; filename="audio.${j.format}"; filename*=UTF-8''${encoded}`,
      });
      if (req.method === 'HEAD') return res.end();
      const stream = createReadStream(file);
      stream.on('error', () => res.destroy());
      res.on('close', () => stream.destroy());
      return stream.pipe(res);
    }
    const assets = {
      '/preferences.js': 'preferences.js',
      '/workspace.js': 'workspace.js',
      '/workspace.css': 'workspace.css',
      '/studio-redesign.css': 'studio-redesign.css',
      '/ym-player.css': 'ym-player.css',
      '/music-platform.css': 'music-platform.css',
      '/listener-design.css': 'listener-design.css',
      '/ym-wave.css': 'ym-wave.css',
      '/ym-wave.js': 'ym-wave.js',
      '/artist-picker.js': 'artist-picker.js',
      '/hotkeys.js': 'hotkeys.js',
      '/notifications.js': 'notifications.js',
      '/ym-springs.js': 'ym-springs.js',
      '/ym-tab-pill.js': 'ym-tab-pill.js',
      '/ym-jelly-slider.js': 'ym-jelly-slider.js',
      '/ym-spring-controls.js': 'ym-spring-controls.js',
      '/ym-palette.js': 'ym-palette.js',
      '/ym-lyrics.js': 'ym-lyrics.js',
      '/ym-player-motion.js': 'ym-player-motion.js',
      '/ym-cover-parallax.js': 'ym-cover-parallax.js',
      '/ym-cover-ripple.js': 'ym-cover-ripple.js',
      '/quick-search.js': 'quick-search.js',
      '/account-widget.js': 'account-widget.js',
      '/auth-google.html': 'auth-google.html',
      '/ym-player-range.js': 'ym-player-range.js',
      '/ym-player-engine.js': 'ym-player-engine.js',
      '/ym-player-ui.js': 'ym-player-ui.js',
      '/window-controls.js': 'window-controls.js',
      '/ym-sidebar.js': 'ym-sidebar.js',
      '/artist-search.js': 'artist-search.js',
      '/playback-session.js': 'playback-session.js',
      '/music-views.js': 'music-views.js',
      '/motion.js': 'motion.js',
      '/icons.js': 'icons.js',
      '/lucide.svg': 'lucide.svg',
      '/check.svg': 'check.svg',
      '/library-view.js': 'library-view.js',
      '/logo.svg': 'logo.svg',
      '/timeline.css': 'timeline.css',
      '/description-music.mjs': '../src/description-music.mjs',
      '/': 'index.html',
      '/style.css': 'style.css',
      '/app.js': 'app.js',
    };
    const asset = assets[u.pathname];
    if (!asset) return json(res, 404, { error: 'Не найдено' });
    if (!['GET', 'HEAD'].includes(req.method))
      return json(res, 405, { error: 'Метод не поддерживается' });
    const entry = await readAsset(asset);
    res.setHeader(
      'Content-Type',
      asset.endsWith('svg')
        ? 'image/svg+xml'
        : asset.endsWith('css')
          ? 'text/css'
          : asset.endsWith('js') || asset.endsWith('mjs')
            ? 'text/javascript'
            : 'text/html; charset=utf-8',
    );
    res.setHeader('ETag', entry.etag);
    res.setHeader('Cache-Control', asset.endsWith('svg') ? 'public, max-age=86400' : 'no-cache');
    if (req.headers['if-none-match'] === entry.etag) {
      res.writeHead(304);
      return res.end();
    }
    if (req.method === 'HEAD') return res.end();
    res.end(entry.buf);
  } catch (e) {
    if (res.headersSent) {
      res.destroy();
      return;
    }
    json(res, e.status || 500, {
      error: e.status
        ? e.message
        : 'Не удалось выполнить операцию. Проверьте файл и свободное место.',
    });
  }
});
export function isBusy() {
  return (
    !!maintenanceTask ||
    [...jobs.values()].some((j) => j.editing) ||
    analyzing ||
    [...jobs.values()].some((j) => !['done', 'error', 'canceled'].includes(j.status))
  );
}
export const listening = new Promise((resolve, reject) => {
  for (const profile of Object.values(profiles)) server.once('close', profile.resolver.close);
  server.once('error', reject);
  server.listen(
    process.env.PORT === undefined ? 3210 : Number(process.env.PORT),
    '127.0.0.1',
    () => {
      const port = server.address().port;
      console.log('YouMP3 → http://127.0.0.1:' + port);
      resolve(port);
      pump();
    },
  );
});
export function fileFor(id) {
  const j = jobs.get(id);
  if (!j || j.deletedAt || j.status !== 'done') throw Error('Файл не найден.');
  return path.join(downloads, j.id, j.file);
}
async function withMaintenance(operation) {
  if (isBusy()) throw Error('Дождитесь завершения задач.');
  const task = operation();
  maintenanceTask = task;
  try {
    return await task;
  } finally {
    if (maintenanceTask === task) maintenanceTask = null;
  }
}
export const waitForMaintenance = () => maintenanceTask?.catch(() => {});
export function backupTo(folder) {
  return withMaintenance(async () => {
    await saving;
    const files = structuredClone(
      [...jobs.values()].map((job) => ({ ...job, libraryMode: jobMode(job) })),
    );
    return backupLibrary(
      downloads,
      folder,
      files,
      {},
      structuredClone(preferences),
      exportCollections(profiles),
    );
  });
}
export function restoreFrom(folder) {
  return withMaintenance(async () => {
    await saving;
    const result = await restoreLibrary(downloads, folder, jobs);
    for (const j of result.jobs) jobs.set(j.id, j);
    for (const r of result.repaired || []) {
      const existing = jobs.get(r.id);
      if (existing) {
        existing.file = r.file;
        existing.size = r.size;
        existing.cover = r.cover;
        existing.missing = false;
      }
    }
    if (validPreferences(result.preferences)) {
      preferences = result.preferences;
      await atomicJSON(path.join(downloads, 'preferences.json'), preferences);
    }
    await persist();
    const collections = importCollections(result.music, profiles, (id, mode) => {
      const job = jobs.get(id);
      return (
        job && jobMode(job) === mode && job.status === 'done' && !job.deletedAt && !job.missing
      );
    });
    return { count: result.jobs.length + (result.repaired?.length || 0), collections };
  });
}
export async function exportTo(ids, folder) {
  if (!Array.isArray(ids) || ids.length > 1000) throw Error('Выберите до 1000 треков.');
  let count = 0;
  for (const id of new Set(ids)) {
    const j = jobs.get(id);
    if (!j || j.deletedAt || j.status !== 'done') continue;
    const name = safeName(j.artist ? j.artist + ' — ' + (j.track || j.title) : j.title, j.format);
    let saved = false;
    for (let n = 0; n < 1000; n++) {
      const target = path.join(folder, n ? id.slice(0, 8) + '-' + n + ' — ' + name : name);
      try {
        await copyFile(fileFor(id), target, 1);
        saved = true;
        break;
      } catch (e) {
        if (e.code !== 'EEXIST') throw e;
      }
    }
    if (!saved) throw Error('Не удалось выбрать свободное имя файла.');
    count++;
  }
  return { count };
}
