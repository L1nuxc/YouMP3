/** Retry short provider/network outages, and cancel the delay on a song change. */
export async function retryLyrics(request, signal) {
  const delays = [650, 1500];
  for (let attempt = 0; ; attempt++) {
    signal?.throwIfAborted?.();
    try {
      return await request();
    } catch (error) {
      signal?.throwIfAborted?.();
      const status = error && typeof error === 'object' ? error.status : undefined;
      if (
        attempt === delays.length ||
        (status !== undefined && status !== 408 && status !== 429 && status < 500)
      ) {
        throw error;
      }
      await new Promise((resolve, reject) => {
        const abort = () => {
          clearTimeout(timer);
          reject(signal.reason);
        };
        const timer = setTimeout(() => {
          signal?.removeEventListener('abort', abort);
          resolve();
        }, delays[attempt]);
        signal?.addEventListener('abort', abort, { once: true });
      });
    }
  }
}

export function parseLrc(lrc) {
  if (!lrc) return [];
  const offset = Number(String(lrc).match(/\[offset:([+-]?\d+)\]/i)?.[1] || 0) / 1000;
  const result = [];
  for (const raw of String(lrc).split(/\r?\n/)) {
    const times = [...raw.matchAll(/\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]/g)];
    const text = raw
      .replace(/\[[^\]]*\]/g, '')
      .replace(/<\d+:\d+(?:\.\d+)?>/g, '')
      .trim();
    if (!text) continue;
    for (const match of times) {
      if (Number(match[2]) >= 60) continue;
      result.push({
        time: Math.max(
          0,
          Number(match[1]) * 60 + Number(match[2]) + Number(`0.${match[3] || 0}`) - offset,
        ),
        text,
      });
    }
  }
  return result.sort((a, b) => a.time - b.time);
}

export function activeLine(lines, time, offsetMs = 0) {
  const targetTime = time + offsetMs / 1000;
  let low = 0;
  let high = lines.length - 1;
  let result = -1;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    if (lines[mid].time <= targetTime) {
      result = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return result;
}
