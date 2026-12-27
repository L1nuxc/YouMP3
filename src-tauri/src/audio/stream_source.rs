use parking_lot::{Condvar, Mutex};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use symphonia::core::io::MediaSource;

struct InnerBuffer {
    data: Vec<u8>,
    total_len: Option<u64>,
    estimated_len: Option<f64>,
    eof: bool,
    failed: bool,
    cancelled: bool,
}

/// Thread-safe growable audio byte buffer fed asynchronously by Tokio / `PrewarmCache`
/// and consumed synchronously by a `symphonia` decoder thread starting from the first 16–32 KB.
#[derive(Clone)]
pub struct SharedAudioStream {
    inner: Arc<(Mutex<InnerBuffer>, Condvar)>,
}

impl SharedAudioStream {
    pub fn new(total_len: Option<u64>) -> Self {
        let cap = total_len
            .map(|n| (n as usize).min(256 * 1024))
            .unwrap_or(64 * 1024);
        Self {
            inner: Arc::new((
                Mutex::new(InnerBuffer {
                    data: Vec::with_capacity(cap),
                    total_len,
                    estimated_len: None,
                    eof: false,
                    failed: false,
                    cancelled: false,
                }),
                Condvar::new(),
            )),
        }
    }

    // SoundCloud fMP4 is chunked. Keep the 128 kb/s estimate separate from
    // byte_len(), which the demuxer uses for exact seeks.
    pub fn estimate_duration(&self, seconds: f64) {
        if seconds.is_finite() && seconds > 0.0 {
            self.inner.0.lock().estimated_len = Some(seconds * 16_000.0);
        }
    }

    pub fn set_total_len(&self, total: Option<u64>) {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        if total.is_some() {
            g.total_len = total;
        }
        cv.notify_all();
    }

    pub fn push(&self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        if g.cancelled {
            return;
        }
        g.data.extend_from_slice(chunk);
        cv.notify_all();
    }

    pub fn finish(&self) {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        g.eof = true;
        if g.data.is_empty() || g.total_len.is_some_and(|len| len != g.data.len() as u64) {
            g.failed = true;
        } else if g.total_len.is_none() {
            g.total_len = Some(g.data.len() as u64);
        }
        cv.notify_all();
    }

    pub fn fail(&self) {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        g.failed = true;
        g.eof = true;
        cv.notify_all();
    }

    pub fn cancel(&self) {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        g.cancelled = true;
        g.eof = true;
        cv.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.0.lock().cancelled
    }

    pub fn buffered_bytes(&self) -> usize {
        self.inner.0.lock().data.len()
    }

    pub fn buffered_fraction(&self) -> f64 {
        let g = self.inner.0.lock();
        if g.eof && !g.failed && !g.cancelled { return 1.0; }
        let bytes = g.data.len() as f64;
        match g.total_len {
            Some(total) if total > 0 => (bytes / total as f64).min(0.999),
            _ => g.estimated_len.map_or(0.0, |len| (bytes / len).min(0.98)),
        }
    }

    /// Wait until at least `min_bytes` (e.g. 16–32 KB) or EOF arrives so Symphonia can probe immediately.
    pub fn wait_initial(&self, min_bytes: usize) -> bool {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        while g.data.len() < min_bytes && !g.eof && !g.cancelled && !g.failed {
            cv.wait(&mut g);
        }
        !g.cancelled && !g.failed && !g.data.is_empty()
    }

    pub fn reader(&self) -> StreamingMediaSource {
        StreamingMediaSource {
            inner: self.inner.clone(),
            pos: 0,
        }
    }
}

pub struct StreamingMediaSource {
    inner: Arc<(Mutex<InnerBuffer>, Condvar)>,
    pos: usize,
}

impl Read for StreamingMediaSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        loop {
            if g.cancelled {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            if self.pos < g.data.len() {
                let avail = g.data.len() - self.pos;
                let n = avail.min(buf.len());
                buf[..n].copy_from_slice(&g.data[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if g.failed {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stream failed"));
            }
            if g.eof {
                return Ok(0);
            }
            cv.wait(&mut g);
        }
    }
}

impl Seek for StreamingMediaSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        let target: i64 = match pos {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                // If total length is known, use it; otherwise wait for EOF
                let end_len = if let Some(t) = g.total_len {
                    t as i64
                } else {
                    while !g.eof && !g.cancelled && !g.failed {
                        cv.wait(&mut g);
                    }
                    g.data.len() as i64
                };
                end_len + delta
            }
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative seek position",
            ));
        }
        let target_u = target as usize;
        // Wait if seeking slightly ahead of currently buffered bytes (bounded by EOF/cancel)
        while target_u > g.data.len() && !g.eof && !g.cancelled && !g.failed {
            cv.wait(&mut g);
        }
        if g.cancelled {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        if g.failed && target_u >= g.data.len() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stream failed"));
        }
        self.pos = target_u.min(g.data.len());
        Ok(self.pos as u64)
    }
}

impl MediaSource for StreamingMediaSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        let g = self.inner.0.lock();
        g.total_len.or_else(|| if g.eof { Some(g.data.len() as u64) } else { None })
    }
}
