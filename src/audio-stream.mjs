import { Readable } from 'node:stream';

function mediaUrl(value, base) {
  const url = new URL(value, base);
  if (
    url.protocol !== 'https:' ||
    url.username ||
    url.password ||
    url.port ||
    !/(^|\.)(sndcdn\.com|soundcloud\.cloud|soundcloud\.com)$/.test(url.hostname)
  ) {
    throw new Error('Unsupported media host');
  }
  return url.href;
}

// Only complete, unencrypted, fragmented MP4 playlists can be concatenated
// directly. Never present a manifest, preview or transport stream as an MP4.
export function parseAudioPlaylist(text, base, expected) {
  if (
    !text.startsWith('#EXTM3U') ||
    !text.includes('#EXT-X-ENDLIST') ||
    /#EXT-X-(KEY|BYTERANGE|DISCONTINUITY|STREAM-INF)[:\r\n]/.test(text)
  )
    throw new Error('Unsupported audio playlist');
  const urls = [];
  let duration = 0,
    pending = false;
  for (const line of text.split(/\r?\n/).map((s) => s.trim())) {
    if (line.startsWith('#EXT-X-MAP:')) {
      const match = /^#EXT-X-MAP:URI="([^"]+)"$/.exec(line);
      if (!match || urls.length) throw new Error('Invalid MP4 initialization');
      urls.push(mediaUrl(match[1], base));
    } else if (line.startsWith('#EXTINF:')) {
      const seconds = Number(line.slice(8).split(',')[0]);
      if (!urls.length || pending || !Number.isFinite(seconds) || seconds <= 0)
        throw new Error('Invalid segment duration');
      duration += seconds;
      pending = true;
    } else if (line && !line.startsWith('#')) {
      if (!pending || urls.length >= 512) throw new Error('Invalid audio segment');
      urls.push(mediaUrl(line, base));
      pending = false;
    }
  }
  if (pending || urls.length < 2 || !expected || Math.abs(duration - expected) > 4)
    throw new Error('Incomplete audio playlist');
  return urls;
}

async function readBounded(response, limit) {
  if (!response.ok || !response.body) {
    await response.body?.cancel();
    throw new Error('Audio HTTP ' + response.status);
  }
  const buffers = [];
  let length = 0;
  for await (const chunk of response.body) {
    length += chunk.length;
    if (length > limit) throw new Error('Audio segment too large');
    buffers.push(chunk);
  }
  if (!length) throw new Error('Empty audio segment');
  return Buffer.concat(buffers, length);
}

export async function soundCloudAudio(mapping, signal, range) {
  const start = await loadSoundCloudStart(mapping, signal, range);
  return start instanceof Response ? start : streamSoundCloudStart(start, signal);
}

export async function loadSoundCloudStart(mapping, signal, range) {
  const url = mediaUrl(mapping.stream_url);
  // Limit manifest loading without cutting off a long progressive audio stream.
  const deadline = new AbortController();
  const timer = setTimeout(() => deadline.abort(), 8000);
  let text;
  try {
    const manifest = await fetch(url, {
      redirect: 'error',
      signal: AbortSignal.any([signal, deadline.signal]),
      headers: range && mapping.content_type === 'audio/mpeg' ? { Range: range } : {},
    });
    if (!manifest.ok || !/mpegurl/i.test(manifest.headers.get('content-type'))) return manifest;
    text = (await readBounded(manifest, 512 * 1024)).toString();
  } finally {
    clearTimeout(timer);
  }
  const urls = parseAudioPlaylist(text, url, mapping.duration_sec);
  const [init, first] = await Promise.all([
    segment(urls[0], signal, 128 * 1024),
    readIntro(urls[1], signal),
  ]);
  if (init.toString('ascii', 4, 8) !== 'ftyp') throw new Error('Invalid MP4 audio');
  return { init, first, urls };
}

// Read ahead at most one segment. Each pending chunk can be consumed as soon as
// it arrives, even if a click races the initial background request.
async function readIntro(url, signal) {
  const response = await fetch(url, {
    redirect: 'error',
    signal: AbortSignal.any([signal, AbortSignal.timeout(9000)]),
  });
  if (!response.ok || !response.body) {
    await response.body?.cancel();
    throw new Error('Audio HTTP ' + response.status);
  }
  const reader = response.body.getReader();
  let length = 0;
  async function read() {
    const { value, done } = await reader.read();
    if (done) {
      if (!length) throw new Error('Empty first segment');
      return null;
    }
    length += value.byteLength;
    if (length > 1024 * 1024) {
      await reader.cancel();
      throw new Error('First audio segment too large');
    }
    return { value, next: read().catch((error) => ({ error })) };
  }
  return read();
}

async function segment(url, signal, limit = 4 * 1024 * 1024) {
  for (let attempt = 0; ; attempt++) {
    signal.throwIfAborted();
    try {
      const response = await fetch(url, {
        redirect: 'error',
        signal: AbortSignal.any([signal, AbortSignal.timeout(9000)]),
      });
      return await readBounded(response, limit);
    } catch (error) {
      if (attempt || signal.aborted) throw error;
    }
  }
}

export function streamSoundCloudStart({ init, first, urls }, signal) {
  async function* chunks() {
    yield init;
    for (let part = first; part; part = await part.next) {
      signal.throwIfAborted();
      if (part.error) throw part.error;
      yield part.value;
    }
    for (let i = 2; i < urls.length; i += 5) {
      yield* await Promise.all(urls.slice(i, i + 5).map((url) => segment(url, signal)));
    }
  }
  return new Response(Readable.toWeb(Readable.from(chunks())), {
    headers: { 'Content-Type': 'audio/mp4' },
  });
}
