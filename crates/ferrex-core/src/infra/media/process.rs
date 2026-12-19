//! Resource bounds shared by media inventory and timed-text extraction.
//! Drain both pipes concurrently and keep raw stderr out of status messages.
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{self, AsyncRead, AsyncReadExt},
    process::Command,
    time,
};

#[derive(Debug)]
pub(super) struct CappedBytes {
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
}

pub(super) async fn read_capped<R: AsyncRead + Unpin>(
    mut reader: R,
    cap: usize,
) -> io::Result<CappedBytes> {
    let mut bytes = Vec::with_capacity(cap.min(8192));
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if bytes.len() < cap {
            let remaining = cap - bytes.len();
            let keep = remaining.min(read);
            bytes.extend_from_slice(&chunk[..keep]);
            if keep < read {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }
    Ok(CappedBytes { bytes, truncated })
}

#[derive(Debug)]
pub(crate) struct BoundedCommandOutput {
    pub(crate) status: std::process::ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stdout_truncated: bool,
}

#[derive(Debug)]
pub(crate) enum BoundedCommandError {
    TimedOut,
    Io(io::ErrorKind),
    Join,
}

pub(crate) async fn run_bounded_command(
    program: &Path,
    input: Option<std::fs::File>,
    args: &[String],
    timeout: Duration,
    stdout_cap: usize,
    stderr_cap: usize,
) -> std::result::Result<BoundedCommandOutput, BoundedCommandError> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(input.map_or_else(Stdio::null, Stdio::from))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| BoundedCommandError::Io(err.kind()))?;

    let stdout = child
        .stdout
        .take()
        .ok_or(BoundedCommandError::Io(io::ErrorKind::Other))?;
    let stderr = child
        .stderr
        .take()
        .ok_or(BoundedCommandError::Io(io::ErrorKind::Other))?;

    let stdout_task = tokio::spawn(read_capped(stdout, stdout_cap));
    let stderr_task = tokio::spawn(read_capped(stderr, stderr_cap));

    let status = match time::timeout(timeout, child.wait()).await {
        Ok(status) => {
            status.map_err(|err| BoundedCommandError::Io(err.kind()))?
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err(BoundedCommandError::TimedOut);
        }
    };

    let stdout = stdout_task
        .await
        .map_err(|_| BoundedCommandError::Join)?
        .map_err(|err| BoundedCommandError::Io(err.kind()))?;
    let _stderr = stderr_task
        .await
        .map_err(|_| BoundedCommandError::Join)?
        .map_err(|err| BoundedCommandError::Io(err.kind()))?;

    Ok(BoundedCommandOutput {
        status,
        stdout: stdout.bytes,
        stdout_truncated: stdout.truncated,
    })
}
