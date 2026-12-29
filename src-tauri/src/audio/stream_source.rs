use parking_lot::{Condvar, Mutex};
use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use symphonia::core::io::MediaSource;
use tokio::sync::mpsc::UnboundedSender;

struct InnerBuffer {
    data: Vec<u8>,
    /// Priority-fetched byte ranges (start_offset -> bytes) populated on HTTP Range seek
    /// so seeking ahead of sequential download resolves in milliseconds instead of waiting for full download.
    ranges: BTreeMap<usize, Vec<u8>>,
    total_len: Option<u64>,
    estimated_len: Option<f64>,
    eof: bool,
    failed: bool,
    cancelled: bool,
    seek_gen: u64,
    range_tx: Option<UnboundedSender<u64>>,
    requested_offsets: Vec<u64>,
}

impl InnerBuffer {
    /// Try reading bytes starting at `pos` from either contiguous `data` or any cached priority range.
    fn read_available(&self, pos: usize, buf: &mut [u8]) -> usize {
        if pos < self.data.len() {
            let avail = self.data.len() - pos;
            let n = avail.min(buf.len());
            buf[..n].copy_from_slice(&self.data[pos..pos + n]);
            return n;
        }
        // Check priority-fetched range chunks
        if let Some((&start, chunk)) = self.ranges.range(..=pos).next_back() {
            let end = start + chunk.len();
            if pos < end {
                let offset = pos - start;
                let n = (end - pos).min(buf.len());
                buf[..n].copy_from_slice(&chunk[offset..offset + n]);
                return n;
            }
        }
        0
    }

    fn has_byte(&self, pos: usize) -> bool {
        if pos < self.data.len() {
            return true;
        }
        if let Some((&start, chunk)) = self.ranges.range(..=pos).next_back() {
            if pos < start + chunk.len() {
                return true;
            }
        }
        false
    }

    fn request_priority_range(&mut self, pos: u64) {
        let Some(ref tx) = self.range_tx else {
            return;
        };
        if let Some(total) = self.total_len {
            if pos >= total {
                return;
            }
        }
        // Avoid duplicate rapid requests for the same 64 KB window
        let bucket = pos / (64 * 1024);
        if self.requested_offsets.contains(&bucket) {
            return;
        }
        if self.requested_offsets.len() > 64 {
            self.requested_offsets.remove(0);
        }
        self.requested_offsets.push(bucket);
        let _ = tx.send(pos);
    }
}

/// Thread-safe growable audio byte buffer fed asynchronously by Tokio / `PrewarmCache`
/// and consumed synchronously by a `symphonia` decoder thread starting from the first 16–32 KB.
/// Supports instant priority HTTP Range fetches when seeking ahead of the sequential download cursor.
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
                    ranges: BTreeMap::new(),
                    total_len,
                    estimated_len: None,
                    eof: false,
                    failed: false,
                    cancelled: false,
                    seek_gen: 0,
                    range_tx: None,
                    requested_offsets: Vec::new(),
                }),
                Condvar::new(),
            )),
        }
    }

    /// Attach an async HTTP Range fetcher channel so forward seeks ahead of sequential buffering
    /// immediately prioritize downloading the target byte range.
    pub fn attach_range_fetcher(&self, tx: UnboundedSender<u64>) {
        let mut g = self.inner.0.lock();
        g.range_tx = Some(tx);
    }

    /// Insert a priority-fetched byte range chunk at `offset` and wake waiting readers/seekers.
    pub fn push_range(&self, offset: usize, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        if g.cancelled {
            return;
        }
        // Merge or store range chunk
        let mut start = offset;
        let mut merged = chunk.to_vec();
        if let Some((&prev_start, prev_chunk)) = g.ranges.range(..=offset).next_back() {
            let prev_end = prev_start + prev_chunk.len();
            if prev_end >= offset {
                let mut combined = prev_chunk.clone();
                if offset + chunk.len() > prev_end {
                    let tail_start = prev_end - offset;
                    combined.extend_from_slice(&chunk[tail_start..]);
                }
                start = prev_start;
                merged = combined;
            }
        }
        g.ranges.insert(start, merged);
        cv.notify_all();
    }

    /// Interrupt any decoder thread currently blocked on old-position read/seek so a new seek executes immediately.
    pub fn notify_seek_interrupt(&self) {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        g.seek_gen = g.seek_gen.wrapping_add(1);
        g.requested_offsets.clear();
        cv.notify_all();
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
        // Prune priority range chunks already covered by contiguous `data`
        let seq_len = g.data.len();
        g.ranges.retain(|&s, c| s + c.len() > seq_len);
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
        g.ranges.clear();
        g.range_tx = None;
        cv.notify_all();
    }

    pub fn fail(&self) {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        g.failed = true;
        g.eof = true;
        g.range_tx = None;
        cv.notify_all();
    }

    pub fn cancel(&self) {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        g.cancelled = true;
        g.eof = true;
        g.range_tx = None;
        cv.notify_all();
    }

    pub fn failed(&self) -> bool {
        self.inner.0.lock().failed
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.0.lock().cancelled
    }

    pub fn buffered_bytes(&self) -> usize {
        self.inner.0.lock().data.len()
    }

    pub fn buffered_fraction(&self) -> f64 {
        let g = self.inner.0.lock();
        if g.eof && !g.failed && !g.cancelled {
            return 1.0;
        }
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
        let gen = self.inner.0.lock().seek_gen;
        StreamingMediaSource {
            inner: self.inner.clone(),
            pos: 0,
            last_seek_gen: gen,
        }
    }
}

pub struct StreamingMediaSource {
    inner: Arc<(Mutex<InnerBuffer>, Condvar)>,
    pos: usize,
    last_seek_gen: u64,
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
            if g.seek_gen != self.last_seek_gen {
                self.last_seek_gen = g.seek_gen;
                return Err(io::Error::new(io::ErrorKind::Interrupted, "seek_interrupt"));
            }
            let n = g.read_available(self.pos, buf);
            if n > 0 {
                self.pos += n;
                // Proactively trigger next priority Range chunk if reading inside sparse range ahead of sequential download
                if self.pos > g.data.len() && !g.eof && !g.has_byte(self.pos + 64 * 1024) {
                    g.request_priority_range(self.pos as u64);
                }
                return Ok(n);
            }
            if let Some(total) = g.total_len {
                if self.pos as u64 >= total {
                    return Ok(0);
                }
            }
            if g.failed {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stream failed"));
            }
            if g.eof {
                return Ok(0);
            }
            // Sequential reads wait for the feeder. Only sparse seeks need another request.
            if self.pos > g.data.len() { g.request_priority_range(self.pos as u64); }
            cv.wait(&mut g);
        }
    }
}

impl Seek for StreamingMediaSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let (lock, cv) = &*self.inner;
        let mut g = lock.lock();
        self.last_seek_gen = g.seek_gen;
        let target: i64 = match pos {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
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
        if let Some(total) = g.total_len {
            let clamped = (target_u as u64).min(total) as usize;
            if clamped < total as usize && !g.has_byte(clamped) && !g.eof {
                g.request_priority_range(clamped as u64);
                while !g.has_byte(clamped) && !g.eof && !g.cancelled && !g.failed {
                    if g.seek_gen != self.last_seek_gen {
                        self.last_seek_gen = g.seek_gen;
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "seek_interrupt"));
                    }
                    cv.wait(&mut g);
                }
            }
            if g.cancelled {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            if g.failed && !g.has_byte(clamped) && clamped >= g.data.len() {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stream failed"));
            }
            self.pos = clamped;
            return Ok(self.pos as u64);
        }

        // Unknown total length: wait until sequential download reaches target_u or EOF
        while target_u > g.data.len() && !g.eof && !g.cancelled && !g.failed {
            if g.seek_gen != self.last_seek_gen {
                self.last_seek_gen = g.seek_gen;
                return Err(io::Error::new(io::ErrorKind::Interrupted, "seek_interrupt"));
            }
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
        g.total_len
            .or_else(|| if g.eof { Some(g.data.len() as u64) } else { None })
    }
}
