//! Real child-process regression: no database, catalog or private filesystem.
#![cfg(all(unix, debug_assertions))]

use async_trait::async_trait;
use axum::{Router, routing::get};
use ferrex_core::{
    domain::scan::{
        fs_watch::{FsWatchConfig, FsWatchService, NoopFsWatchObserver},
        orchestration::{
            LibraryActorCommand, LibraryCommandExecutor, LibraryRootsId,
        },
    },
    types::LibraryId,
};
use ferrex_server::infra::lifecycle::{
    run_with_bounded_runtime, serve_with_shutdown,
};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

struct NoCommands;
#[async_trait]
impl LibraryCommandExecutor for NoCommands {
    async fn execute_library_command(
        &self,
        _: LibraryId,
        _: LibraryActorCommand,
    ) -> ferrex_core::error::Result<()> {
        panic!(
            "cold watcher registration must not execute or acknowledge scan work"
        )
    }
}

#[test]
fn cold_start_child() {
    let Ok(mode) = std::env::var("FERREX_COLD_SHUTDOWN_CHILD") else {
        return;
    };
    let directory = std::path::PathBuf::from(
        std::env::var_os("FERREX_COLD_SHUTDOWN_FIXTURE").unwrap(),
    );
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .init();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    // Deliberately uninterruptible synthetic OS call; its only release is process
    // exit. This is not a delay knob or fixture hook in the production server.
    std::mem::forget(release_tx);
    let application = async {
        let mut terminate = tokio::signal::unix::signal(
            tokio::signal::unix::SignalKind::terminate(),
        )
        .unwrap();
        let watch = FsWatchService::new(
            FsWatchConfig::default(),
            Arc::new(NoopFsWatchObserver),
            Arc::new(NoCommands),
        );
        watch
            .register_with_init_barrier_for_test(
                LibraryId::new(),
                vec![(LibraryRootsId(0), directory.clone())],
                entered_tx,
                release_rx,
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while entered_rx.try_recv().is_err() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        std::fs::write(directory.join("ready"), address.to_string()).unwrap();
        let cancel = CancellationToken::new();
        let signal_cancel = cancel.clone();
        let signal = tokio::spawn(async move {
            terminate.recv().await;
            signal_cancel.cancel();
        });
        let handle = axum_server::Handle::new();
        serve_with_shutdown(
            axum_server::Server::from_listener(listener)
                .handle(handle.clone())
                .serve(
                    Router::new()
                        .route("/health", get(|| async { "healthy" }))
                        .into_make_service(),
                ),
            handle,
            cancel,
            Duration::from_millis(50),
        )
        .await
        .unwrap();
        if mode == "bounded" {
            watch.shutdown().await;
        }
        signal.await.unwrap();
        std::fs::write(
            directory.join("async-returned"),
            "no scan work completed",
        )
        .unwrap();
    };
    if mode == "legacy" {
        // Same implicit runtime drop as #[tokio::main] in the deployed baseline.
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(application);
        drop(runtime);
        panic!("legacy runtime must still be waiting for the blocked watcher")
    } else {
        run_with_bounded_runtime(application, Duration::from_millis(100))
            .unwrap();
    }
}

fn run_child(mode: &str) {
    let fixture = tempfile::tempdir().unwrap();
    let output =
        std::fs::File::create(fixture.path().join("process.log")).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "cold_start_child", "--nocapture"])
        .env("FERREX_COLD_SHUTDOWN_CHILD", mode)
        .env("FERREX_COLD_SHUTDOWN_FIXTURE", fixture.path())
        .stdout(Stdio::from(output.try_clone().unwrap()))
        .stderr(Stdio::from(output))
        .spawn()
        .unwrap();
    let started = Instant::now();
    let ready = fixture.path().join("ready");
    while !ready.exists() {
        if started.elapsed() > Duration::from_secs(5)
            || child.try_wait().unwrap().is_some()
        {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "child did not reach cold health: {}",
                std::fs::read_to_string(fixture.path().join("process.log"))
                    .unwrap()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut connection =
        std::net::TcpStream::connect(std::fs::read_to_string(ready).unwrap())
            .unwrap();
    connection
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    connection
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut response = [0; 1024];
    let read = connection.read(&mut response).unwrap();
    assert!(String::from_utf8_lossy(&response[..read]).contains("200 OK"));
    let stop = Instant::now();
    assert!(
        Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    if mode == "legacy" {
        while !fixture.path().join("async-returned").exists()
            && stop.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(fixture.path().join("async-returned").exists());
        std::thread::sleep(Duration::from_millis(300));
        let still_waiting = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            still_waiting,
            "baseline should wait after the HTTP/application future returned"
        );
        eprintln!(
            "legacy: application returned, blocked watcher kept process alive; harness killed owned child"
        );
    } else {
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if stop.elapsed() > Duration::from_secs(3) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("cold process exit deadline exceeded");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let log = std::fs::read_to_string(fixture.path().join("process.log"))
            .unwrap();
        assert!(
            log.contains("watcher OS IO unfinished at process exit"),
            "must not claim blocked initialization finished: {log}"
        );
        eprintln!(
            "bounded: clean child process exit after {:?}; unfinished watcher IO explicitly reported",
            stop.elapsed()
        );
    }
}

#[test]
fn cold_runtime_drop_reproduces_and_bounded_shutdown_exits() {
    run_child("legacy");
    run_child("bounded");
}
