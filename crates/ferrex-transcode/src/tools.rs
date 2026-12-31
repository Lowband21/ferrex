//! Running FFmpeg as a separate program that learns nothing about the server.
//!
//! The server's environment holds its database password, token keys and API
//! keys. A child gets only what a graphics driver or the font lookup reads,
//! it may only open local files and its own pipes, and it has no network. A
//! film that somebody else has reaches it over one port of this machine.

use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

/// The FFmpeg programs the server uses.
#[derive(Debug, Clone)]
pub struct Tools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    cache: Option<PathBuf>,
}

/// What an installed FFmpeg can do.
#[derive(Debug, Clone, Default)]
pub struct Features {
    pub version: String,
    /// Its filters and encoders.
    names: HashSet<String>,
}

impl Features {
    pub fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    #[cfg(test)]
    pub(crate) fn of(names: &str) -> Self {
        Self {
            version: "test".into(),
            names: names.split_whitespace().map(String::from).collect(),
        }
    }
}

/// The first release that can hand sound from one filter graph to another.
const OLDEST: (u32, u32) = (7, 1);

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
            cache: None,
        }
    }

    /// Lets graphics drivers keep what they compiled in `directory`, so that
    /// later conversions start sooner.
    pub fn with_cache(self, directory: PathBuf) -> Self {
        Self {
            cache: Some(directory),
            ..self
        }
    }

    pub fn ffmpeg(&self) -> Command {
        self.command(&self.ffmpeg, None)
    }

    pub fn ffprobe(&self) -> Command {
        self.command(&self.ffprobe, None)
    }

    /// One that reaches this port of the machine, and nothing else.
    pub(crate) fn ffmpeg_reading(&self, port: Option<u16>) -> Command {
        self.command(&self.ffmpeg, port)
    }

    pub(crate) fn ffprobe_reading(&self, port: Option<u16>) -> Command {
        self.command(&self.ffprobe, port)
    }

    /// A command with a cleared environment, no input, and no network but for
    /// a `port` of this machine. The child is killed when its handle is
    /// dropped.
    fn command(&self, program: &Path, port: Option<u16>) -> Command {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = port;
        #[cfg(not(target_os = "macos"))]
        let mut command = Command::new(program);
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            let mut rules =
                String::from("(version 1)(allow default)(deny network*)");
            if let Some(port) = port {
                rules.push_str(&format!(
                    "(allow network-outbound (remote tcp \"localhost:{port}\"))"
                ));
            }
            command.args(["-p", &rules]).arg(program);
            command
        };
        command
            .env_clear()
            .envs(env::vars_os().filter(|(name, _)| passed_on(name)))
            // By their place in the machine, which is how they are found.
            .env("CUDA_DEVICE_ORDER", "PCI_BUS_ID")
            .envs(self.cache.iter().flat_map(|cache| {
                ["HOME", "XDG_CACHE_HOME"].map(|name| (name, cache))
            }))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        // SAFETY: the closure runs between fork and exec and only makes
        // async-signal-safe system calls. Their failure changes nothing.
        unsafe {
            command.pre_exec(move || {
                // The server itself and its database come first.
                libc::setpriority(libc::PRIO_PROCESS, 0, 5);
                // It crashes when a device cannot read a film at all, which a
                // trial finds out. That is no reason to keep its memory.
                let none = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                #[cfg(target_os = "linux")]
                leave_network(port);
                Ok(())
            });
        }
        command
    }

    /// Asks the installed FFmpeg what it can do.
    pub async fn features(&self) -> Result<Features, ToolError> {
        let ask = |what: &'static str| async move {
            let mut command = self.ffmpeg();
            command.args(["-v", "error", what]);
            let limit = Duration::from_secs(20);
            let text = Self::output(command, 1 << 20, limit).await?;
            Ok::<_, ToolError>(String::from_utf8_lossy(&text).into_owned())
        };
        let (version, filters, encoders) = tokio::try_join!(
            ask("-version"),
            ask("-filters"),
            ask("-encoders")
        )?;
        let version = version.split_whitespace().nth(2).unwrap_or_default();
        if release(version).is_some_and(|one| one < OLDEST) {
            let found = version.to_owned();
            return Err(ToolError::TooOld { found });
        }
        // Flags come first, then the name.
        let names = filters.lines().chain(encoders.lines());
        let names = names.filter_map(|line| line.split_whitespace().nth(1));
        Ok(Features {
            version: version.to_owned(),
            names: names.map(String::from).collect(),
        })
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

    /// The end of what a command says about itself, however it goes.
    pub(crate) async fn messages(
        mut command: Command,
        timeout: Duration,
    ) -> String {
        let child = command.stderr(Stdio::piped()).spawn();
        let Ok(mut child) = child else {
            return String::new();
        };
        let messages = read_tail(child.stderr.take());
        let messages = tokio::time::timeout(timeout, messages).await;
        String::from_utf8_lossy(&messages.unwrap_or_default()).into_owned()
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

/// Takes the network away from this process and all it starts, for good. A
/// file that was made to trick FFmpeg then reaches no other machine. Only a
/// `port` stays, for a film that comes from this server itself.
///
/// Where a kernel refuses, FFmpeg's own list of protocols still holds.
#[cfg(target_os = "linux")]
fn leave_network(port: Option<u16>) {
    #[cfg(target_arch = "x86_64")]
    const ARCHITECTURE: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const ARCHITECTURE: u32 = 0xc000_00b7;
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    // SAFETY: only fills in numbers and makes system calls that read them.
    unsafe {
        use libc::{BPF_JUMP, BPF_STMT, seccomp_data};
        use std::mem::offset_of;
        const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
        const IS: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
        const FROM: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
        const ONLY: u16 = (libc::BPF_ALU | libc::BPF_AND | libc::BPF_K) as u16;
        const ANSWER: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
        let refusal = libc::SECCOMP_RET_ERRNO | libc::EACCES as u32;
        let words = offset_of!(seccomp_data, args) as u32;
        // There is no family with the other number.
        let internet = match port {
            Some(_) => libc::AF_INET as u32,
            None => u32::MAX,
        };
        // The last two numbers of a jump are how many lines to skip when the
        // comparison holds and when it does not.
        let mut filter = [
            BPF_STMT(LOAD, offset_of!(seccomp_data, arch) as u32),
            BPF_JUMP(IS, ARCHITECTURE, 0, 14),
            BPF_STMT(LOAD, offset_of!(seccomp_data, nr) as u32),
            // Another set of numbers for the same calls.
            BPF_JUMP(FROM, 0x4000_0000, 12, 0),
            // Could open a socket without the call for it.
            BPF_JUMP(IS, libc::SYS_io_uring_setup as u32, 11, 0),
            BPF_JUMP(IS, libc::SYS_socket as u32, 0, 11),
            BPF_STMT(LOAD, words),
            // What stays inside the machine.
            BPF_JUMP(IS, libc::AF_UNIX as u32, 9, 0),
            BPF_JUMP(IS, libc::AF_NETLINK as u32, 8, 0),
            BPF_JUMP(IS, internet, 0, 6),
            // Not for names, which would tell another machine something.
            BPF_STMT(LOAD, words + size_of::<u64>() as u32),
            BPF_STMT(ONLY, 0xf),
            BPF_JUMP(IS, libc::SOCK_STREAM as u32, 0, 3),
            // Plain TCP. Others can reach ports that nobody watches.
            BPF_STMT(LOAD, words + 2 * size_of::<u64>() as u32),
            BPF_JUMP(IS, 0, 2, 0),
            BPF_JUMP(IS, libc::IPPROTO_TCP as u32, 1, 0),
            BPF_STMT(ANSWER, refusal),
            BPF_STMT(ANSWER, libc::SECCOMP_RET_ALLOW),
        ];
        let program = libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        if let Some(port) = port {
            keep_to_port(port);
        }
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &raw const program,
        );
    }
}

/// Lets this process and all it starts connect to one port only. Kernels
/// before 6.7 cannot say that, and leave it at what [`leave_network`] says.
///
/// # Safety
///
/// Only makes system calls that read numbers of its own, so it can run
/// between fork and exec.
#[cfg(target_os = "linux")]
unsafe fn keep_to_port(port: u16) {
    const BIND: u64 = 1 << 0;
    const CONNECT: u64 = 1 << 1;
    const TO_PORT: libc::c_int = 2;
    #[repr(C)]
    struct Handled {
        files: u64,
        network: u64,
    }
    #[repr(C)]
    struct Allowed {
        what: u64,
        port: u64,
    }
    let handled = Handled {
        files: 0,
        network: BIND | CONNECT,
    };
    let allowed = Allowed {
        what: CONNECT,
        port: port.into(),
    };
    // SAFETY: each call gets what the kernel's manual says it reads.
    unsafe {
        let rules = libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &raw const handled,
            size_of::<Handled>(),
            0,
        ) as libc::c_int;
        if rules < 0 {
            return;
        }
        let call = libc::SYS_landlock_add_rule;
        if libc::syscall(call, rules, TO_PORT, &raw const allowed, 0) == 0 {
            libc::syscall(libc::SYS_landlock_restrict_self, rules, 0);
        }
        libc::close(rules);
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
    #[error(
        "FFmpeg {found} is too old, {}.{} or newer is needed",
        OLDEST.0,
        OLDEST.1
    )]
    TooOld { found: String },
}

/// The release FFmpeg was built from. Builds from between two releases are
/// named after a day or a change, and tend to be recent.
fn release(version: &str) -> Option<(u32, u32)> {
    let version = version.trim_start_matches('n');
    let mut numbers = version.split(|one: char| !one.is_ascii_digit());
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}

/// How FFmpeg goes on after it has named a cause.
const CONSEQUENCES: [&str; 6] = [
    "Error sending frames to consumers",
    "Could not open encoder before EOF",
    "Task finished with error code",
    "Terminating thread with return code",
    "Nothing was written into output file",
    "Conversion failed!",
];

/// The end of what a program printed, as far as it names a cause.
pub(crate) fn complaint(message: &[u8]) -> String {
    let message = String::from_utf8_lossy(message);
    let lines = message.lines().map(str::trim);
    let lines = lines.filter(|line| !line.is_empty()).collect::<Vec<_>>();
    let causes = lines.iter().copied().filter(|line| {
        !CONSEQUENCES.iter().any(|follows| line.contains(follows))
    });
    let causes = causes.collect::<Vec<_>>();
    let said = if causes.is_empty() { lines } else { causes };
    if said.is_empty() {
        return "no message".into();
    }
    said[said.len().saturating_sub(3)..].join("; ")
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

/// Container demuxers accepted for verified video handles. In particular a
/// playlist or concat manifest cannot name an unrelated file.
pub(crate) const VIDEO_CONTAINERS: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegts,asf,flv,ogg";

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
        let tools = Tools::new("sh", "/nowhere/ffprobe");
        assert!(tools.ffmpeg.is_absolute(), "{tools:?}");
        let run = |script: &str, limit, seconds| {
            let mut command = tools.ffmpeg();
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
            Tools::output(tools.ffprobe(), 10, Duration::from_secs(1)).await,
            Err(ToolError::Start(_))
        ));
    }

    #[tokio::test]
    async fn ffmpeg_tells_what_it_can_do() {
        let tools = Tools::new("ffmpeg", "ffprobe");
        let features = tools.features().await.unwrap();
        assert!(features.version.starts_with(|c: char| c.is_alphanumeric()));
        assert!(features.has("libx264") && features.has("scale"));
        assert!(!features.has("Filters:") && !features.has("libx263"));
    }

    #[test]
    fn a_failure_is_told_by_its_cause() {
        let printed = "\
            [hevc_nvenc @ 0x1] InitializeEncoder failed: invalid param (8)\n\
            [vost#0:0/hevc_nvenc @ 0x2] Error while opening encoder\n\
            [vf#0:0 @ 0x3] Task finished with error code: -22\n\
            [vost#0:0/hevc_nvenc @ 0x2] Could not open encoder before EOF\n\
            [vost#0:0/hevc_nvenc @ 0x2] Terminating thread with return code\n\
            [out#0/mp4 @ 0x4] Nothing was written into output file\n";
        assert_eq!(
            complaint(printed.as_bytes()),
            "[hevc_nvenc @ 0x1] InitializeEncoder failed: invalid param (8); \
             [vost#0:0/hevc_nvenc @ 0x2] Error while opening encoder"
        );
        assert_eq!(complaint(b"Conversion failed!\n"), "Conversion failed!");
        assert_eq!(complaint(b" \n"), "no message");
    }

    #[test]
    fn old_releases_are_recognized() {
        for version in ["5.1.6-0+deb12u1", "n7.0.2", "4.4.2-0ubuntu0.22.04.1"] {
            assert!(release(version).unwrap() < OLDEST, "{version}");
        }
        for version in ["7.1", "7.1.1-1+b1", "n8.0", "8.1.3-Jellyfin"] {
            assert!(release(version).unwrap() >= OLDEST, "{version}");
        }
        assert_eq!(release("N-118000-gdeadbeef12"), None);
    }

    /// Whether this kernel can keep a process to one port.
    #[cfg(target_os = "linux")]
    fn knows_ports() -> bool {
        const VERSION: libc::c_uint = 1;
        let nothing = std::ptr::null::<libc::c_void>();
        let call = libc::SYS_landlock_create_ruleset;
        // SAFETY: asks for a number and gives nothing to read.
        unsafe { libc::syscall(call, nothing, 0_usize, VERSION) >= 4 }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn ffmpeg_reaches_the_port_it_reads_from_and_no_other() {
        use std::net::{TcpListener, UdpSocket};
        let [own, other] = [(); 2].map(|()| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            listener
        });
        let nobody = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = own.local_addr().unwrap().port();
        let tools = Tools::new("ffmpeg", "ffprobe");
        let ask = async |address: String| {
            let mut command = tools.ffmpeg_reading(Some(port));
            // Whoever answers says nothing, so it gives up soon.
            command.args(["-v", "error", "-rw_timeout", "500000", "-i"]);
            command.arg(address);
            Tools::messages(command, Duration::from_secs(20)).await
        };
        let refused = |said: &str| {
            said.contains("Permission denied")
                || said.contains("Operation not permitted")
        };
        let said = ask(format!("tcp://{}", own.local_addr().unwrap())).await;
        assert!(!refused(&said), "{said}");
        assert!(own.accept().is_ok(), "{said}");

        let said = ask(format!("udp://{}", nobody.local_addr().unwrap())).await;
        assert!(refused(&said), "{said}");
        let said = ask("tcp://[::1]:9".into()).await;
        assert!(refused(&said), "{said}");
        #[cfg(target_os = "linux")]
        if !knows_ports() {
            return;
        }
        let said = ask(format!("tcp://{}", other.local_addr().unwrap())).await;
        assert!(refused(&said), "{said}");
        assert!(other.accept().is_err(), "{said}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn ffmpeg_reaches_no_other_machine() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mut command = Tools::new("ffmpeg", "ffprobe").ffmpeg();
        command.args(["-v", "error", "-i", &format!("tcp://{address}")]);
        let said = Tools::messages(command, Duration::from_secs(20)).await;
        assert!(
            said.contains("Permission denied")
                || said.contains("Operation not permitted"),
            "{said}"
        );
    }
}
