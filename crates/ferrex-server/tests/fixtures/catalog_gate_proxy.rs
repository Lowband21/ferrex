//! Delay a real advisory-lock success beyond adoption's deadline on owned PG.
use anyhow::Result;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{
    os::unix::fs::FileTypeExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixStream},
    sync::Notify,
};

pub struct Observation {
    pub held: Notify,
    pub response_released: AtomicBool,
    pub unlock_sql_after_stall: AtomicBool,
}
impl Observation {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            held: Notify::new(),
            response_released: AtomicBool::new(false),
            unlock_sql_after_stall: AtomicBool::new(false),
        })
    }
}
pub async fn connect(
    pool: &PgPool,
    stall_gate: usize,
    observation: Arc<Observation>,
) -> Result<(PgPool, tokio::task::JoinHandle<()>)> {
    let base = pool.connect_options();
    let directory = base
        .get_socket()
        .map(|p| p.as_path())
        .unwrap_or_else(|| Path::new(base.get_host()));
    let socket = directory.join(format!(".s.PGSQL.{}", base.get_port()));
    assert!(
        std::fs::metadata(&socket)?.file_type().is_socket(),
        "only owned Unix PostgreSQL is supported"
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let task = tokio::spawn(async move {
        let Ok((client, _)) = listener.accept().await else {
            return;
        };
        let Ok(upstream) = UnixStream::connect(socket).await else {
            return;
        };
        let (mut cr, mut cw) = client.into_split();
        let (mut sr, mut sw) = upstream.into_split();
        let disconnected = Arc::new(Notify::new());
        let eof = disconnected.clone();
        let stalled = Arc::new(AtomicBool::new(false));
        let client_stalled = stalled.clone();
        let observed_client = observation.clone();
        let forward = tokio::spawn(async move {
            let mut buffer = [0u8; 16384];
            while let Ok(n) = cr.read(&mut buffer).await {
                if n == 0 {
                    break;
                }
                if client_stalled.load(Ordering::Acquire)
                    && buffer[..n]
                        .windows(b"pg_advisory_unlock".len())
                        .any(|w| w == b"pg_advisory_unlock")
                {
                    observed_client
                        .unlock_sql_after_stall
                        .store(true, Ordering::Release);
                }
                if sw.write_all(&buffer[..n]).await.is_err() {
                    break;
                }
            }
            drop(sw);
            eof.notify_one();
        });
        let mut gate_description = false;
        let mut gate_rows = 0;
        loop {
            let Ok(tag) = sr.read_u8().await else {
                break;
            };
            let Ok(length) = sr.read_u32().await else {
                break;
            };
            if !(4..=16 * 1024 * 1024).contains(&length) {
                break;
            }
            let mut payload = vec![0; length as usize - 4];
            if sr.read_exact(&mut payload).await.is_err() {
                break;
            }
            if tag == b'T' {
                gate_description = payload
                    .windows(b"acquired!\0".len())
                    .any(|w| w == b"acquired!\0");
            }
            if tag == b'D'
                && gate_description
                && (payload == b"\0\x01\0\0\0\x01t"
                    || payload == b"\0\x01\0\0\0\x01\x01")
            {
                gate_rows += 1;
                if gate_rows == stall_gate {
                    stalled.store(true, Ordering::Release);
                    observation.held.notify_one();
                    // PostgreSQL has actually acquired this session lock. Its
                    // success reaches the client only after the absolute3s
                    // window, unless the client disposes the socket first.
                    tokio::select! {
                        _ = disconnected.notified() => break,
                        _ = tokio::time::sleep(Duration::from_millis(3250)) => {
                            observation.response_released.store(true,Ordering::Release);
                        }
                    }
                }
            }
            if cw.write_u8(tag).await.is_err()
                || cw.write_u32(length).await.is_err()
                || cw.write_all(&payload).await.is_err()
            {
                break;
            }
        }
        forward.abort();
        let _ = forward.await;
        let _ = cw.shutdown().await;
    });
    let options = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(port)
        .username(base.get_username())
        .database(base.get_database().unwrap())
        .ssl_mode(PgSslMode::Disable)
        .options([("search_path", "ferrex,public")]);
    let proxy = PgPoolOptions::new()
        .max_connections(1)
        .min_connections(0)
        .connect_with(options)
        .await?;
    Ok((proxy, task))
}
