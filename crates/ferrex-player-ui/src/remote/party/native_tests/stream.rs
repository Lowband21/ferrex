//! Local byte ranges for the disposable movie and recorded episode.
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::watch,
};

pub(super) async fn interruptible(
    bytes: Vec<u8>,
) -> (url::Url, watch::Sender<bool>) {
    ranges(bytes, "mp4", "video/mp4").await
}

pub(super) async fn recording(bytes: Vec<u8>) -> url::Url {
    let (url, gate) = ranges(bytes, "mkv", "video/x-matroska").await;
    gate.send_replace(true);
    url
}

async fn ranges(
    bytes: Vec<u8>,
    extension: &str,
    content_type: &'static str,
) -> (url::Url, watch::Sender<bool>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let path = format!("/{}.{extension}", uuid::Uuid::new_v4());
    let url =
        url::Url::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap();
    let (resume, gate) = watch::channel(false);
    let data = Arc::new(bytes);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let data = data.clone();
            let gate = gate.clone();
            let path = path.clone();
            tokio::spawn(async move {
                // A seek can close a range before its response completes.
                let _ = serve(socket, &path, &data, content_type, gate).await;
            });
        }
    });
    (url, resume)
}

async fn serve(
    socket: TcpStream,
    path: &str,
    data: &[u8],
    content_type: &str,
    mut gate: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let mut socket = BufReader::new(socket);
    let mut line = String::new();
    socket.read_line(&mut line).await?;
    if !line.starts_with(&format!("GET {path} ")) {
        return Ok(());
    }
    let mut start = 0;
    let mut end = data.len();
    let mut status = "200 OK".to_owned();
    loop {
        line.clear();
        if socket.read_line(&mut line).await? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((from, to)) = line
            .trim()
            .to_ascii_lowercase()
            .strip_prefix("range: bytes=")
            .and_then(|s| s.split_once('-'))
        {
            start = from.parse().unwrap_or(0);
            end = to
                .parse::<usize>()
                .map_or(end, |n| n.saturating_add(1).min(end));
            if start >= end {
                return Ok(());
            }
            status = format!(
                "206 Partial Content\r\nContent-Range: bytes {start}-{}/{}",
                end - 1,
                data.len()
            );
        }
    }
    let socket = socket.get_mut();
    let header = format!(
        "HTTP/1.1 {status}\r\nAccept-Ranges: bytes\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        end - start
    );
    socket.write_all(header.as_bytes()).await?;
    let split = (data.len() * 3 / 10).clamp(start, end);
    socket.write_all(&data[start..split]).await?;
    if split < end && gate.wait_for(|go| *go).await.is_ok() {
        socket.write_all(&data[split..end]).await?;
    }
    Ok(())
}
