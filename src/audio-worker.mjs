import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { terminateProcess } from './process.mjs';

// A single yt-dlp process keeps its network connections across catalog lookups.
// Only search text and result indices cross the pipe from the app to the plugin.
export function createAudioWorker(binary, scoreCandidate) {
  let worker,
    sequence = 0,
    closed = false,
    retryAfter = 0;
  const requests = new Map();
  function start() {
    if (closed || !binary || Date.now() < retryAfter) return;
    if (worker) return worker;
    const pluginDir =
      process.env.YOUMP3_SEARCH_PLUGINS ||
      fileURLToPath(new URL('../search-plugins/', import.meta.url));
    const child = spawn(
      binary,
      [
        '--ignore-config',
        '--plugin-dirs',
        pluginDir,
        '--quiet',
        '--no-warnings',
        '--skip-download',
        '--socket-timeout',
        '4',
        '--retries',
        '0',
        '--extractor-retries',
        '0',
        '--',
        'yoump3-audio:stdio',
      ],
      {
        env: { ...process.env, YOUMP3_PLAYER_WORKER: '1' },
        windowsHide: true,
        stdio: ['pipe', 'pipe', 'ignore'],
      },
    );
    worker = child;
    const fail = () => {
      if (worker !== child) return;
      worker = undefined;
      retryAfter = Date.now() + 30000;
      for (const task of requests.values()) task.finish(null);
      if (child.exitCode === null && child.pid) terminateProcess(child);
    };
    child.once('error', fail);
    child.once('exit', fail);
    child.stdin.on('error', fail);
    createInterface({ input: child.stdout }).on('line', (line) => {
      if (closed || child !== worker) return;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        return;
      }
      if (msg.ready) return;
      const task = requests.get(msg.id);
      if (Array.isArray(msg.matches)) {
        const best =
          task &&
          msg.matches
            .map((item, index) => ({ ...item, index, score: scoreCandidate(item, task.track) }))
            .filter(
              (item) =>
                item.score >= 75 &&
                item.duration_sec > 0 &&
                (!task.track.duration_sec ||
                  Math.abs(task.track.duration_sec - item.duration_sec) <= 5),
            )
            .sort((a, b) => b.score - a.score)[0];
        child.stdin.write(JSON.stringify({ id: msg.id, index: best?.index ?? -1 }) + '\n');
        if (best) task.choice = best;
        else task?.finish(null);
      } else if (
        task?.choice &&
        msg.stream_url &&
        /^https:\/\/soundcloud\.com\//.test(msg.page_url)
      ) {
        task.finish({
          track_id: task.track.id,
          provider: 'soundcloud',
          video_id: msg.video_id,
          page_url: msg.page_url,
          stream_url: msg.stream_url,
          content_type: 'audio/mp4',
          duration_sec: task.choice.duration_sec,
          byte_len: 0,
          score: task.choice.score,
          pinned: false,
          expires_at: Math.floor(Date.now() / 1000) + 240,
          updated_at: Date.now(),
        });
      } else task?.finish(null);
    });
    return child;
  }
  function lookup(track) {
    const child = start();
    if (!child || requests.size >= 8) return Promise.resolve(null);
    const id = ++sequence,
      query = [track.artist, track.title].filter(Boolean).join(' ').slice(0, 200);
    return new Promise((resolve) => {
      const finish = (value) => {
        clearTimeout(timer);
        requests.delete(id);
        resolve(value);
      };
      const timer = setTimeout(() => finish(null), 6500);
      requests.set(id, { track, finish });
      child.stdin.write(JSON.stringify({ id, query }) + '\n');
    });
  }
  function close() {
    closed = true;
    for (const task of requests.values()) task.finish(null);
    if (worker && !worker.stdin.writableEnded) worker.stdin.end();
  }
  return { start, lookup, close };
}
