use axum::{
    http::{header, HeaderMap, Method, StatusCode},
    routing::get,
    Router,
};
use bytes::Bytes;
use futures_util::StreamExt;
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use yoump3_lib::{
    audio::stream_source::SharedAudioStream,
    db::MusicDb,
    models::{SourceMapping, Track},
    services::{
        prewarm::{PrewarmEntry, PREWARM_PREFIX_BYTES, RANGE_CHUNK_BYTES},
        resolver::AudioResolver,
    },
};

#[tokio::test]
async fn parallel_ranges_fill_memory_and_cache_and_allow_seek() {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(MusicDb::open(dir.path(), "listener").unwrap());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let resolver = AudioResolver::new(
        db.clone(),
        true,
        dir.path().join("audio-cache"),
        Default::default(),
        Default::default(),
        client.clone(),
        client.clone(),
        client,
    );
    let track = db
        .upsert_track(&Track {
            id: "yt:fixture".into(),
            title: "Test".into(),
            ..Default::default()
        })
        .unwrap();
    // Two minutes of mono 48 kHz, 16-bit PCM. Break the transfer at the
    // byte corresponding to 0:40, even while the next range is in flight.
    const CUT: usize = 44 + 40 * 96_000;
    let len = 44 + 120 * 96_000;
    let data = Bytes::from((0..len).map(|i| (i % 251) as u8).collect::<Vec<_>>());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let resumes = Arc::new(AtomicUsize::new(0));
    let resume_counter = resumes.clone();
    let body = data.clone();
    let app = Router::new().route(
        "/",
        get(move |headers: HeaderMap| {
            let data = body.clone();
            let calls = calls.clone();
            let resumed = resume_counter.clone();
            async move {
                let range = headers[header::RANGE]
                    .to_str()
                    .unwrap()
                    .strip_prefix("bytes=")
                    .unwrap();
                let (start, end) = range.split_once('-').unwrap();
                let (start, end) = (
                    start.parse::<usize>().unwrap(),
                    end.parse::<usize>().unwrap(),
                );
                assert!(end - start < RANGE_CHUNK_BYTES as usize);
                calls.fetch_add(1, Ordering::SeqCst);
                if start == CUT {
                    resumed.fetch_add(1, Ordering::SeqCst);
                }
                if start == PREWARM_PREFIX_BYTES {
                    tokio::time::timeout(std::time::Duration::from_secs(3), async {
                        while calls.load(Ordering::SeqCst) < 2 {
                            tokio::task::yield_now().await;
                        }
                    })
                    .await
                    .expect("two parallel windows");
                }
                let chunk = if start < CUT && CUT <= end {
                    let prefix = data.slice(start..CUT);
                    let stream = futures_util::stream::once(async move {
                        Ok::<_, std::io::Error>(prefix)
                    }).chain(futures_util::stream::once(async {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
                    }));
                    axum::body::Body::from_stream(stream)
                } else {
                    axum::body::Body::from(data.slice(start..=end))
                };
                (
                    StatusCode::PARTIAL_CONTENT,
                    [(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))],
                    chunk,
                )
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    resolver.prewarm.put(PrewarmEntry {
        track_id: track.id.clone(),
        mapping: serde_json::from_value::<SourceMapping>(serde_json::json!({
            "track_id": track.id, "provider":"youtube", "stream_url":url
        }))
        .unwrap(),
        content_type: "audio/wav".into(),
        total_len: len as u64,
        prefix: data.slice(..PREWARM_PREFIX_BYTES),
        is_complete: false,
        supports_range: true,
        hls_remaining: None,
        created_at_ms: 0,
    });
    let response = resolver
        .stream_track(&Method::GET, &HeaderMap::new(), &track, false)
        .await
        .unwrap();
    let shared = SharedAudioStream::new(Some(len as u64));
    let mut chunks = response.into_body().into_data_stream();
    let mut reader = shared.reader();
    let seek = tokio::task::spawn_blocking(move || {
        reader.seek(SeekFrom::Start((len - 40) as u64)).unwrap();
        let mut tail = [0; 40];
        reader.read_exact(&mut tail).unwrap();
        tail
    });
    while let Some(chunk) = chunks.next().await {
        shared.push(&chunk.unwrap());
    }
    shared.finish();
    assert_eq!(seek.await.unwrap().as_slice(), &data[len - 40..]);
    let expected = (len - PREWARM_PREFIX_BYTES).div_ceil(RANGE_CHUNK_BYTES as usize);
    assert_eq!(count.load(Ordering::SeqCst), expected + 1);
    assert_eq!(resumes.load(Ordering::SeqCst), 1);
    assert_eq!(shared.buffered_fraction(), 1.);
    let mut cached = shared.reader();
    let mut times = Vec::new();
    for i in 0..1000 {
        let pos = i * 65537 % (len - 4096);
        let mut block = [0; 4096];
        let start = std::time::Instant::now();
        cached.seek(SeekFrom::Start(pos as u64)).unwrap();
        cached.read_exact(&mut block).unwrap();
        times.push(start.elapsed());
        assert_eq!(block.as_slice(), &data[pos..pos + 4096]);
    }
    times.sort_unstable();
    eprintln!("Buffered byte seek + 4 KiB read, p99: {:?}", times[989]);
    assert_eq!(
        std::fs::read(resolver.cached_file_path(&track.id).unwrap()).unwrap(),
        data
    );
    server.abort();
}

#[test]
fn unknown_length_progress_and_truncated_streams() {
    let stream = SharedAudioStream::new(None);
    stream.estimate_duration(10.);
    stream.push(&[0; 32000]);
    assert!((stream.buffered_fraction() - 0.2).abs() < 1e-6);
    stream.finish();
    assert_eq!(stream.buffered_fraction(), 1.);
    let truncated = SharedAudioStream::new(Some(10));
    truncated.push(b"abc");
    truncated.finish();
    assert!(truncated.buffered_fraction() < 1.);
    let cancelled = SharedAudioStream::new(None);
    cancelled.cancel();
    assert_eq!(cancelled.buffered_fraction(), 0.);
}
