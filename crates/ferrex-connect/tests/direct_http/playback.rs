//! Interrupted original-file reads through the real QUIC bridge.
use super::*;

const TAG: &str =
    "\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"";

/// An original-file response. The test disconnects the peer after receiving
/// the first four bytes, so the bridge cannot know the offset in advance.
pub(super) async fn stream(
    State(state): State<StateData>,
    uri: axum::http::Uri,
    headers: HeaderMap,
) -> Response<Body> {
    let attempt = state.requests.fetch_add(1, Ordering::SeqCst);
    let case = uri.query().unwrap_or_default();
    if case == "native" {
        return interrupted_audio(&state, &headers, attempt);
    }
    // Losing the first connection before HTTP headers and the second
    // after a few bytes must not result in a third automatic request.
    let attempt = if case == "before-and-after" {
        if attempt == 0 {
            state
                .current
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .close(0u32.into(), b"before headers");
            return std::future::pending().await;
        }
        attempt - 1
    } else {
        attempt
    };
    let range = headers.get("range").and_then(|v| v.to_str().ok());
    if headers.get("cookie").and_then(|v| v.to_str().ok())
        != Some("play=fixture")
        || (attempt > 0 && case == "denied")
    {
        return Response::builder().status(401).body(Body::empty()).unwrap();
    }
    let file = match case {
        "steady" | "rapid" => {
            let mut data = b"0123".to_vec();
            data.extend(std::iter::repeat_n(b'x', PROGRESS));
            data.extend_from_slice(b"tail");
            bytes::Bytes::from(data)
        }
        _ => bytes::Bytes::from_static(b"0123456789abcdef"),
    };
    let last = file.len() - 1;
    let (mut first, mut end) = match (attempt, range) {
        (0, None) => (0, file.len()),
        (0, Some("bytes=2-11")) => (2, 12),
        (1, Some(r)) if r == format!("bytes=4-{last}") => (4, file.len()),
        (2, Some(r)) if r == format!("bytes={}-{last}", 4 + PROGRESS) => {
            (4 + PROGRESS, file.len())
        }
        (1, Some("bytes=6-11")) => (6, 12),
        _ => {
            return Response::builder()
                .status(416)
                .body(Body::empty())
                .unwrap();
        }
    };
    let mut tag = TAG.to_owned();
    if attempt > 0 {
        if headers.get("if-range").and_then(|v| v.to_str().ok()) != Some(TAG) {
            return Response::builder()
                .status(400)
                .body(Body::empty())
                .unwrap();
        }
        match case {
            "changed" => tag = tag.replace('a', "b"),
            "shifted" => {
                first -= 1;
                end -= 1;
            }
            "full" => {
                first = 0;
                end = 16;
            }
            _ => {}
        }
    } else if case == "weak" {
        tag = format!("W/{tag}");
    }
    let mut response = Response::builder()
        .header("content-type", "video/mp4")
        .header("accept-ranges", "bytes")
        .header("content-length", end - first)
        .header("etag", tag);
    if attempt > 0 && case == "ambiguous-type" {
        response = response.header("content-type", "text/plain");
    }
    if case == "no-tag" {
        response.headers_mut().unwrap().remove("etag");
    }
    if first != 0 {
        let total =
            file.len() + usize::from(attempt > 0 && case == "wrong-total");
        response = response.status(206).header(
            "content-range",
            format!("bytes {first}-{}/{total}", end - 1),
        );
    }
    let progress = match (attempt, case) {
        (0, _) | (1, "twice" | "trickle") => 4,
        (1, "steady" | "rapid") => PROGRESS,
        _ => 0,
    };
    let body = if progress > 0 {
        let chunk = file.slice(first..first + progress);
        let release = state.release.clone();
        let stream_error = case == "stream-error";
        let partial = futures_util::stream::once(async move {
            Ok::<_, std::io::Error>(chunk)
        })
        .chain(futures_util::stream::once(async move {
            if stream_error {
                release.notified().await;
                return Err(std::io::Error::other("file read interrupted"));
            }
            std::future::pending().await
        }));
        Body::from_stream(partial)
    } else {
        Body::from(file.slice(first..end))
    };
    response.body(body).unwrap()
}

fn wav() -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend(1636u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(1600u32.to_le_bytes());
    wav.extend((0..1600).map(|i| (i % 239) as u8));
    wav
}

/// Cut the actual socket after yielding half the WAV. The peer only serves
/// the rest to an exact conditional range, never a player-initiated restart.
fn interrupted_audio(
    state: &StateData,
    headers: &HeaderMap,
    attempt: usize,
) -> Response<Body> {
    let response = Response::builder()
        .header("content-type", "audio/wav")
        .header("accept-ranges", "bytes")
        .header("etag", TAG);
    let wav = bytes::Bytes::from(wav());
    match attempt {
        0 => {
            let peer = state.current.lock().unwrap().clone().unwrap();
            let partial = futures_util::stream::once(async move {
                Ok::<_, std::io::Error>(wav.slice(..822))
            })
            .chain(futures_util::stream::once(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                peer.close(0u32.into(), b"interrupted audio");
                std::future::pending().await
            }));
            response
                .header("content-length", 1644)
                .body(Body::from_stream(partial))
                .unwrap()
        }
        1 if headers.get("if-range").is_some_and(|v| v == TAG)
            && headers.get("range").is_some_and(|v| v == "bytes=822-1643") =>
        {
            state.audio_resumes.fetch_add(1, Ordering::SeqCst);
            response
                .status(206)
                .header("content-length", 822)
                .header("content-range", "bytes 822-1643/1644")
                .body(Body::from(wav.slice(822..)))
                .unwrap()
        }
        _ => Response::builder().status(416).body(Body::empty()).unwrap(),
    }
}

#[tokio::test]
async fn playback_continues_at_the_exact_offset_only_for_the_same_authorized_file()
 {
    check_cuts([
        "whole",
        "partial",
        "denied",
        "changed",
        "shifted",
        "ambiguous-type",
        "wrong-total",
        "stream-error",
        "rapid",
        "full",
        "weak",
        "no-tag",
        "transcode_session=fixture",
        "asset=chunk",
        "twice",
        "before-and-after",
    ])
    .await;
}

const PROGRESS: usize = 256 * 1024;

/// Further cuts may be retried only after sustained, useful playback.
/// Run both cases concurrently so the opt-in check costs one retry window.
#[tokio::test]
#[ignore = "requires thirty seconds of sustained playback"]
async fn a_later_network_change_can_resume_again_only_after_progress() {
    tokio::join!(check_cuts(["steady"]), check_cuts(["trickle"]));
}

async fn check_cuts(cases: impl IntoIterator<Item = &'static str>) {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(6))
        .retry(reqwest::retry::never())
        .build()
        .unwrap();
    let url = format!("{}/api/v1/stream/{}", bridge.base_url(), Uuid::new_v4());
    let cut = || {
        server
            .state
            .current
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .close(0u32.into(), b"mid-playback")
    };
    for case in cases {
        server.state.requests.store(0, Ordering::SeqCst);
        let mut request = client
            .get(format!("{url}?{case}"))
            .header("cookie", "play=fixture");
        let full = matches!(case, "whole" | "steady" | "rapid");
        if matches!(case, "steady" | "trickle") {
            request = request.timeout(Duration::from_secs(50));
        }
        if !full {
            request = request.header("range", "bytes=2-11");
        }
        let mut response = request.send().await.unwrap();
        assert_eq!(response.status().as_u16(), if full { 200 } else { 206 });
        let mut seen = Vec::<u8>::new();
        while seen.len() < 4 {
            seen.extend(response.chunk().await.unwrap().unwrap());
        }
        assert_eq!(&seen, if full { b"0123" } else { b"2345" });
        let lost = std::time::Instant::now();
        if case == "stream-error" {
            server.state.release.notify_one();
        } else {
            cut();
        }
        if matches!(case, "twice" | "steady" | "rapid" | "trickle") {
            let progress = if full { PROGRESS } else { 4 };
            while seen.len() < 4 + progress {
                seen.extend(response.chunk().await.unwrap().unwrap());
            }
            if full {
                assert_eq!(&seen[4..], vec![b'x'; PROGRESS]);
            } else {
                assert_eq!(&seen, b"23456789");
            }
            if matches!(case, "steady" | "trickle") {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            cut();
        }
        let tail = response.bytes().await;
        match case {
            "steady" => assert_eq!(tail.unwrap().as_ref(), b"tail"),
            "whole" => assert_eq!(tail.unwrap().as_ref(), b"456789abcdef"),
            "partial" => assert_eq!(tail.unwrap().as_ref(), b"6789ab"),
            _ => assert!(tail.is_err(), "incorrectly joined {case}"),
        }
        if matches!(case, "whole" | "partial") {
            println!("{case} playback resumed in {:?}", lost.elapsed());
        }
        assert_eq!(
            server.state.requests.load(Ordering::SeqCst),
            match case {
                "weak"
                | "no-tag"
                | "transcode_session=fixture"
                | "asset=chunk"
                | "stream-error" => 1,
                "steady" => 3,
                _ => 2,
            },
            "{case}"
        );
    }
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
async fn a_restarting_listener_can_refuse_one_replacement_handshake() {
    for refusals in [1, 2] {
        let server = Server::start().await;
        let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
        // A cold dial has no evidence of a listener restarting.
        server.state.refuse.store(1, Ordering::SeqCst);
        assert!(bridge.connect().await.is_err());
        assert_eq!(server.state.identities.load(Ordering::SeqCst), 0);

        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .retry(reqwest::retry::never())
            .build()
            .unwrap();
        let url =
            format!("{}/api/v1/stream/{}", bridge.base_url(), Uuid::new_v4());
        let mut response = client
            .get(url)
            .header("cookie", "play=fixture")
            .send()
            .await
            .unwrap();
        let mut body = Vec::new();
        while body.len() < 4 {
            body.extend(response.chunk().await.unwrap().unwrap());
        }
        assert_eq!(body, b"0123");
        server.state.refuse.store(refusals, Ordering::SeqCst);
        server
            .state
            .current
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .close(0u32.into(), b"restart");
        let tail = response.bytes().await;
        let expected = if refusals == 1 {
            assert_eq!(tail.unwrap().as_ref(), b"456789abcdef");
            2
        } else {
            assert!(tail.is_err(), "retry loop on a busy listener");
            1
        };
        assert_eq!(server.state.refuse.load(Ordering::SeqCst), 0);
        assert_eq!(server.state.identities.load(Ordering::SeqCst), expected);
        assert_eq!(server.state.requests.load(Ordering::SeqCst), expected);
        bridge.close().await;
        server.close().await;
    }
}

/// Exercises the real libsoup HTTP engine with an explicit process-local proxy.
#[tokio::test]
#[ignore = "requires gst-launch-1.0 in the queue check environment"]
async fn native_gstreamer_http_reaches_only_the_pinned_bridge() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let proxy = url::Url::parse(bridge.base_url())
        .unwrap()
        .origin()
        .ascii_serialization();
    let directory = tempfile::tempdir().unwrap();
    let received = directory.path().join("received.wav");
    let output = tokio::process::Command::new("gst-launch-1.0")
        .args([
            "-q",
            "souphttpsrc",
            &format!(
                "location={}/api/v1/stream/{}?native",
                bridge.base_url(),
                Uuid::new_v4()
            ),
            &format!("proxy={proxy}"),
            "automatic-redirect=false",
            "!",
            "filesink",
            &format!("location={}", received.display()),
        ])
        .env("http_proxy", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("no_proxy", "")
        .env("NO_PROXY", "")
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(20), output)
        .await
        .unwrap()
        .unwrap();
    assert!(output.status.success(), "{}", output.status);
    assert_eq!(server.state.audio_resumes.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read(received).unwrap(), wav());
    bridge.close().await;
    server.close().await;
}

#[tokio::test]
#[ignore = "requires mpv in the queue check environment"]
async fn native_mpv_plays_direct_bytes_with_system_proxy_disabled() {
    let server = Server::start().await;
    let bridge = Bridge::start(server.descriptor.clone()).await.unwrap();
    let output = tokio::process::Command::new("mpv")
        .args([
            "--no-config",
            "--vo=null",
            "--ao=null",
            "--terminal=no",
            "--ytdl=no",
            "--stream-lavf-o=http_proxy=",
            &format!(
                "{}/api/v1/stream/{}?native",
                bridge.base_url(),
                Uuid::new_v4()
            ),
        ])
        .env("http_proxy", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("no_proxy", "")
        .env("NO_PROXY", "")
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(20), output)
        .await
        .unwrap()
        .unwrap();
    assert!(output.status.success(), "{}", output.status);
    assert_eq!(server.state.audio_resumes.load(Ordering::SeqCst), 1);
    assert!(bridge.transferred().received > 1600);
    bridge.close().await;
    server.close().await;
}
