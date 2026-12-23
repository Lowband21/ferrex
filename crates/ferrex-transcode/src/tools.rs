//! Running FFmpeg as a separate program that learns nothing about the server.
//!
//! The server's environment holds its database password, token keys and API
//! keys. A child gets only what a graphics driver or the font lookup reads,
//! and it may only open local files and its own pipes.

use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

/// The FFmpeg programs the server uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// Variables passed on, by exact name or by a prefix ending in `_`.
const PASSED_ON: &[&str] = &[
    "LANG",
    "LC_ALL",
    "TZ",
    "TMPDIR",
    // Windows cannot load its own libraries without this.
    "SYSTEMROOT",
    "LD_LIBRARY_PATH",
    "XDG_DATA_DIRS",
    "FONTCONFIG_",
    // Graphics drivers.
    "LIBVA_",
    "VDPAU_",
    "VK_",
    "MESA_",
    "RADV_",
    "AMD_",
    "ANV_",
    "INTEL_",
    "NVIDIA_",
    "CUDA_",
    "OCL_",
    "__GLX_",
    "__EGL_",
];

impl Tools {
    /// Bare names are looked up on this process's `PATH` once, because the
    /// children do not get one.
    pub fn new(ffmpeg: impl AsRef<OsStr>, ffprobe: impl AsRef<OsStr>) -> Self {
        Self {
            ffmpeg: resolve(ffmpeg.as_ref()),
            ffprobe: resolve(ffprobe.as_ref()),
        }
    }

    /// A command with a cleared environment and no input. The child is killed
    /// when its handle is dropped.
    pub fn command(program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(env::vars_os().filter(|(name, _)| passed_on(name)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command
    }

    /// Gives way to everything else the machine does, for work nobody waits
    /// for.
    pub fn in_background(command: &mut Command) {
        #[cfg(unix)]
        // SAFETY: the closure runs between fork and exec and only makes
        // async-signal-safe system calls. Their failure changes nothing.
        unsafe {
            command.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 15);
                #[cfg(target_os = "linux")]
                {
                    const THIS_PROCESS: libc::c_int = 1;
                    const IDLE: libc::c_int = 3 << 13;
                    libc::syscall(libc::SYS_ioprio_set, THIS_PROCESS, 0, IDLE);
                }
                Ok(())
            });
        }
        #[cfg(not(unix))]
        let _ = command;
    }

    /// Runs a command to the end and returns what it printed.
    pub async fn output(
        mut command: Command,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, ToolError> {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(ToolError::Start)?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let run = async {
            let (output, message) =
                tokio::join!(read_limited(stdout, limit), read_tail(stderr));
            let (output, complete) = output?;
            if !complete {
                return Err(ToolError::TooMuchOutput);
            }
            let status = child.wait().await.map_err(ToolError::Start)?;
            if status.success() {
                Ok(output)
            } else {
                Err(ToolError::Failed(complaint(&message)))
            }
        };
        match tokio::time::timeout(timeout, run).await {
            Ok(Err(ToolError::TooMuchOutput)) => {
                let _ = child.kill().await;
                Err(ToolError::TooMuchOutput)
            }
            Ok(result) => result,
            Err(_) => {
                let _ = child.kill().await;
                Err(ToolError::TimedOut)
            }
        }
    }
}

/// Reads at most `limit` bytes; whether that was all. Closing the pipe early
/// ends a child that prints without end.
async fn read_limited(
    source: Option<impl tokio::io::AsyncRead + Unpin>,
    limit: usize,
) -> Result<(Vec<u8>, bool), ToolError> {
    let mut kept = Vec::new();
    let Some(mut source) = source else {
        return Ok((kept, true));
    };
    (&mut source)
        .take(limit as u64)
        .read_to_end(&mut kept)
        .await
        .map_err(ToolError::Start)?;
    let more = source.read(&mut [0; 1]).await.map_err(ToolError::Start)?;
    Ok((kept, more == 0))
}

/// Reads everything, so that a child reporting a damaged file is not stopped
/// by a full pipe, and keeps the end.
pub(crate) async fn read_tail(
    source: Option<impl tokio::io::AsyncRead + Unpin>,
) -> Vec<u8> {
    const KEPT: usize = 4096;
    let mut tail = Vec::new();
    let mut chunk = [0; KEPT];
    if let Some(mut source) = source {
        while let Ok(count @ 1..) = source.read(&mut chunk).await {
            tail.extend_from_slice(&chunk[..count]);
            tail.drain(..tail.len().saturating_sub(KEPT));
        }
    }
    tail
}

/// Why a tool did not give an answer.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("the program could not run: {0}")]
    Start(#[source] std::io::Error),
    #[error("the program took too long")]
    TimedOut,
    #[error("the program printed more than expected")]
    TooMuchOutput,
    /// What it printed last. FFmpeg puts file names in its messages, so this
    /// goes to the server's log and never to a client.
    #[error("the program failed: {0}")]
    Failed(String),
}

/// The end of what a program printed. FFmpeg names the cause first and then
/// what it could not do because of it.
pub(crate) fn complaint(message: &[u8]) -> String {
    let message = String::from_utf8_lossy(message);
    let mut lines = message
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .rev()
        .take(3)
        .collect::<Vec<_>>();
    lines.reverse();
    if lines.is_empty() {
        return "no message".into();
    }
    lines.join("; ")
}

fn passed_on(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    PASSED_ON.iter().any(|allowed| {
        if allowed.ends_with('_') {
            name.starts_with(allowed)
        } else {
            name == *allowed
        }
    })
}

fn resolve(program: &OsStr) -> PathBuf {
    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.to_owned();
    }
    let mut file = OsString::from(program);
    if path.extension().is_none() {
        file.push(env::consts::EXE_SUFFIX);
    }
    env::var_os("PATH")
        .into_iter()
        .flat_map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .map(|directory| directory.join(&file))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| path.to_owned())
}

/// Names a local file so that FFmpeg cannot read a scheme or an option into
/// its path.
pub(crate) fn local_file(path: &Path) -> OsString {
    let mut argument = OsString::from("file:");
    argument.push(path);
    argument
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_driver_settings_are_passed_on() {
        for name in [
            "LIBVA_DRIVER_NAME",
            "VK_DRIVER_FILES",
            "LD_LIBRARY_PATH",
            "LC_ALL",
        ] {
            assert!(passed_on(name.as_ref()), "{name}");
        }
        for name in [
            "DATABASE_URL",
            "AUTH_TOKEN_KEY",
            "TMDB_API_KEY",
            "PATH",
            "HOME",
            "LANGUAGE_MODEL_KEY",
            "LD_PRELOAD",
            "VKEY",
        ] {
            assert!(!passed_on(name.as_ref()), "{name}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_is_bounded_and_failures_say_why() {
        let shell = resolve("sh".as_ref());
        assert!(shell.is_absolute(), "{shell:?}");
        let run = |script: &str, limit, seconds| {
            let mut command = Tools::command(&shell);
            command.args(["-c", script]);
            Tools::in_background(&mut command);
            Tools::output(command, limit, Duration::from_secs(seconds))
        };
        assert_eq!(run("echo hello", 100, 10).await.unwrap(), b"hello\n");
        assert_eq!(
            run("echo ${HOME:-none}", 100, 10).await.unwrap(),
            b"none\n"
        );
        assert!(matches!(
            run("while :; do echo more; done", 1000, 10).await,
            Err(ToolError::TooMuchOutput)
        ));
        assert!(matches!(
            run("while :; do :; done", 100, 0).await,
            Err(ToolError::TimedOut)
        ));
        let talkative = "i=0; while [ $i -lt 9000 ]; do echo $i >&2; \
            i=$((i+1)); done; echo done";
        assert_eq!(run(talkative, 100, 20).await.unwrap(), b"done\n");
        match run("echo first >&2; echo why >&2; exit 3", 100, 10).await {
            Err(ToolError::Failed(message)) => {
                assert_eq!(message, "first; why");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            Tools::output(
                Tools::command(Path::new("/nowhere/ffprobe")),
                10,
                Duration::from_secs(1)
            )
            .await,
            Err(ToolError::Start(_))
        ));
    }
}
