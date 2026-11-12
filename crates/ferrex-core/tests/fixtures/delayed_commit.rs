//! A local PostgreSQL protocol proxy: hold or drop the successful COMMIT reply
//! after the real disposable database has committed, without delaying its SQL.
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, UnixStream},
    sync::Notify,
    task::JoinHandle,
};

#[derive(Clone, Copy)]
pub enum CommitReply {
    Hold,
    Drop,
}

pub struct CommitProxy {
    pub pool: PgPool,
    pub committed: Arc<Notify>,
    pub release: Arc<Notify>,
    pub commits: Arc<AtomicUsize>,
    task: JoinHandle<io::Result<()>>,
}
impl Drop for CommitProxy {
    fn drop(&mut self) {
        self.release.notify_waiters();
        self.task.abort();
    }
}
impl CommitProxy {
    pub async fn start(
        source: &PgPool,
        reply: CommitReply,
    ) -> anyhow::Result<Self> {
        let options = source.connect_options();
        let socket = options
            .get_socket()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "commit proxy requires the disposable Unix-socket cluster"
                )
            })?
            .join(format!(".s.PGSQL.{}", options.get_port()));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let committed = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let commits = Arc::new(AtomicUsize::new(0));
        let (notice, gate, count) =
            (committed.clone(), release.clone(), commits.clone());
        let task = tokio::spawn(async move {
            let (client, _) = listener.accept().await?;
            let backend = UnixStream::connect(socket).await?;
            let (mut client_read, mut client_write) = client.into_split();
            let (mut backend_read, mut backend_write) = backend.into_split();
            // SSL is disabled on the local client; first message is Startup.
            let size = client_read.read_u32().await?;
            if !(8..=1_048_576).contains(&size) {
                return Err(io::Error::other(
                    "invalid PostgreSQL startup size",
                ));
            }
            let mut startup = vec![0; (size - 4) as usize];
            client_read.read_exact(&mut startup).await?;
            backend_write.write_u32(size).await?;
            backend_write.write_all(&startup).await?;
            let frontend = forward(&mut client_read, &mut backend_write);
            let backend = async {
                loop {
                    let (kind, bytes) = read_frame(&mut backend_read).await?;
                    if kind == b'C' && bytes.as_slice() == b"COMMIT\0" {
                        count.fetch_add(1, Ordering::SeqCst);
                        notice.notify_one();
                        match reply {
                            CommitReply::Hold => gate.notified().await,
                            CommitReply::Drop => {
                                return Err(io::Error::new(
                                    io::ErrorKind::ConnectionAborted,
                                    "fixture lost COMMIT reply",
                                ));
                            }
                        }
                    }
                    write_frame(&mut client_write, kind, &bytes).await?;
                }
                #[allow(unreachable_code)]
                Ok::<(), io::Error>(())
            };
            tokio::pin!(frontend, backend);
            tokio::select! {result=&mut frontend=>result,result=&mut backend=>result}
        });
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET search_path=ferrex,public")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(
                PgConnectOptions::new_without_pgpass()
                    .host("127.0.0.1")
                    .port(address.port())
                    .username(options.get_username())
                    .database(options.get_database().ok_or_else(|| {
                        anyhow::anyhow!("disposable test database required")
                    })?)
                    .ssl_mode(PgSslMode::Disable),
            )
            .await?;
        Ok(Self {
            pool,
            committed,
            release,
            commits,
            task,
        })
    }
    pub async fn close(&self) {
        self.release.notify_waiters();
        self.pool.close().await;
    }
}
async fn read_frame(
    reader: &mut (impl AsyncRead + Unpin),
) -> io::Result<(u8, Vec<u8>)> {
    let kind = reader.read_u8().await?;
    let size = reader.read_u32().await?;
    if !(4..=16 * 1024 * 1024).contains(&size) {
        return Err(io::Error::other("invalid PostgreSQL frame size"));
    }
    let mut bytes = vec![0; (size - 4) as usize];
    reader.read_exact(&mut bytes).await?;
    Ok((kind, bytes))
}
async fn write_frame(
    writer: &mut (impl AsyncWrite + Unpin),
    kind: u8,
    bytes: &[u8],
) -> io::Result<()> {
    writer.write_u8(kind).await?;
    writer.write_u32(bytes.len() as u32 + 4).await?;
    writer.write_all(bytes).await
}
async fn forward(
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
) -> io::Result<()> {
    loop {
        let (kind, bytes) = read_frame(reader).await?;
        write_frame(writer, kind, &bytes).await?;
    }
}
