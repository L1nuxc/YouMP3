use crate::models::SourceMapping;
use crate::utils::{now_ms, now_sec};
use bytes::Bytes;
use parking_lot::Mutex;
use std::collections::VecDeque;

/// Maximum number of pre-warmed tracks held in RAM (~32 × 192 KB ≈ 6 MB).
pub const PREWARM_MAX_TRACKS: usize = 32;
/// Initial audio prefix size pre-warmed into RAM (~6–8 seconds of audio).
pub const PREWARM_PREFIX_BYTES: usize = 192 * 1024;
/// Sliding range-window chunk size for parallel continuation & cache fill.
pub const RANGE_CHUNK_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone)]
pub struct PrewarmEntry {
    pub track_id: String,
    pub mapping: SourceMapping,
    pub content_type: String,
    pub total_len: u64,
    pub prefix: Bytes,
    pub is_complete: bool,
    pub supports_range: bool,
    pub hls_remaining: Option<Vec<String>>,
    pub created_at_ms: i64,
}

impl PrewarmEntry {
    pub fn is_valid(&self) -> bool {
        if self.prefix.is_empty() {
            return false;
        }
        // Keep RAM entry valid while upstream URL is still alive (or if complete audio is already in RAM)
        if self.is_complete {
            return true;
        }
        let now = now_sec();
        self.mapping.expires_at == 0 || self.mapping.expires_at > now + 20
    }
}

/// Bounded LRU ring buffer in RAM storing `mapping` + first 192 KB of real audio bytes.
pub struct PrewarmCache {
    capacity: usize,
    entries: Mutex<VecDeque<PrewarmEntry>>,
}

impl PrewarmCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: Mutex::new(VecDeque::with_capacity(capacity.max(1))),
        }
    }

    pub fn get(&self, track_id: &str) -> Option<PrewarmEntry> {
        let mut q = self.entries.lock();
        let pos = q.iter().position(|e| e.track_id == track_id)?;
        let entry = q.remove(pos)?;
        if !entry.is_valid() {
            return None;
        }
        let cloned = entry.clone();
        q.push_back(entry);
        Some(cloned)
    }

    pub fn contains_valid(&self, track_id: &str) -> bool {
        let q = self.entries.lock();
        q.iter()
            .find(|e| e.track_id == track_id)
            .map(|e| e.is_valid())
            .unwrap_or(false)
    }

    pub fn put(&self, mut entry: PrewarmEntry) {
        if entry.prefix.is_empty() {
            return;
        }
        if entry.created_at_ms == 0 {
            entry.created_at_ms = now_ms();
        }
        let mut q = self.entries.lock();
        if let Some(pos) = q.iter().position(|e| e.track_id == entry.track_id) {
            q.remove(pos);
        }
        while q.len() >= self.capacity {
            q.pop_front();
        }
        q.push_back(entry);
    }

    pub fn remove(&self, track_id: &str) {
        let mut q = self.entries.lock();
        if let Some(pos) = q.iter().position(|e| e.track_id == track_id) {
            q.remove(pos);
        }
    }

    pub fn clear(&self) {
        self.entries.lock().clear();
    }

    pub fn stats(&self) -> (usize, usize) {
        let q = self.entries.lock();
        let count = q.len();
        let bytes: usize = q.iter().map(|e| e.prefix.len()).sum();
        (count, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_mapping(id: &str) -> SourceMapping {
        SourceMapping {
            track_id: id.into(),
            provider: "youtube".into(),
            video_id: "abc12345678".into(),
            page_url: "https://www.youtube.com/watch?v=abc12345678".into(),
            stream_url: "https://rr1---sn-test.googlevideo.com/videoplayback".into(),
            content_type: "audio/mp4".into(),
            byte_len: 3_000_000,
            duration_sec: 180.0,
            score: 100,
            pinned: false,
            expires_at: now_sec() + 3600,
            updated_at: now_ms(),
        }
    }

    #[test]
    fn test_prewarm_lru_eviction() {
        let cache = PrewarmCache::new(3);
        for i in 1..=4 {
            let id = format!("dz:{i}");
            cache.put(PrewarmEntry {
                track_id: id.clone(),
                mapping: dummy_mapping(&id),
                content_type: "audio/mp4".into(),
                total_len: 1_000_000,
                prefix: Bytes::from(vec![i as u8; 1024]),
                is_complete: false,
                supports_range: true,
                hls_remaining: None,
                created_at_ms: now_ms(),
            });
            if i == 2 {
                // Touch dz:1 so dz:2 becomes LRU
                assert!(cache.get("dz:1").is_some());
            }
        }
        assert!(cache.get("dz:2").is_none());
        assert!(cache.get("dz:1").is_some());
        assert!(cache.get("dz:3").is_some());
        assert!(cache.get("dz:4").is_some());
        let (cnt, bytes) = cache.stats();
        assert_eq!(cnt, 3);
        assert_eq!(bytes, 3072);
    }
}
