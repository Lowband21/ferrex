//! What a film is read from: a file of this machine, or a film that somebody
//! else has and that this server fetches while it is converted.

use crate::{
    inspect::{InspectError, Stamp},
    read_at::ReadAt,
    tools::{Tools, VIDEO_CONTAINERS, local_file},
};
use std::{
    fmt,
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::process::Command;

/// A film that is no file of this machine. Whoever can get at it hands it to
/// FFmpeg over a port of this machine that leads nowhere else.
pub trait Remote: fmt::Debug + Send + Sync {
    /// Tells this version of the film from any other.
    fn stamp(&self) -> Stamp;

    /// Reads what is at `offset`, and waits until it is there. Zero at the
    /// end. Nobody calls it where waiting would hold up something else.
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize>;

    /// Where FFmpeg reads it: a port of `127.0.0.1`, and the path there.
    fn address(&self) -> (u16, &str);

    /// Whether it could be read when somebody last tried.
    fn check(&self) -> io::Result<()>;
}

/// What a film is read from.
#[derive(Debug, Clone)]
pub struct Input {
    /// Where it is. Of a remote film it is only a name, for what is logged
    /// and remembered.
    path: PathBuf,
    remote: Option<Arc<dyn Remote>>,
}

impl<P: Into<PathBuf>> From<P> for Input {
    fn from(path: P) -> Self {
        Self {
            path: path.into(),
            remote: None,
        }
    }
}

impl From<&Self> for Input {
    fn from(input: &Self) -> Self {
        input.clone()
    }
}

impl Input {
    /// A film that somebody else has, by a name that says nothing about them.
    pub fn remote(name: PathBuf, remote: Arc<dyn Remote>) -> Self {
        Self {
            path: name,
            remote: Some(remote),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    pub async fn stamp(&self) -> Result<Stamp, InspectError> {
        match &self.remote {
            Some(remote) => Ok(remote.stamp()),
            None => Stamp::of(&self.path).await,
        }
    }

    /// Whether it is still there.
    pub(crate) async fn check(&self) -> io::Result<()> {
        match &self.remote {
            Some(remote) => remote.check(),
            None => tokio::fs::File::open(&self.path).await.map(drop),
        }
    }

    pub(crate) fn open(&self) -> io::Result<Reader> {
        match &self.remote {
            Some(remote) => Ok(Reader::Remote(Arc::clone(remote))),
            None => File::open(&self.path).map(Reader::File),
        }
    }

    pub(crate) fn ffmpeg(&self, tools: &Tools) -> Command {
        tools.ffmpeg_reading(self.port())
    }

    pub(crate) fn ffprobe(&self, tools: &Tools) -> Command {
        tools.ffprobe_reading(self.port())
    }

    fn port(&self) -> Option<u16> {
        self.remote.as_ref().map(|remote| remote.address().0)
    }

    /// Names it as the next input of a command.
    pub(crate) fn name_to(&self, command: &mut Command) {
        let Some(remote) = &self.remote else {
            command.arg("-i").arg(local_file(&self.path));
            return;
        };
        let (port, path) = remote.address();
        command
            // Nobody has looked at it. It must not lead to anything else.
            .args(["-protocol_whitelist", "http,tcp"])
            .args(["-format_whitelist", VIDEO_CONTAINERS])
            .args(["-i", &format!("http://127.0.0.1:{port}/{path}")]);
    }
}

/// A film that is open for reading.
#[derive(Debug)]
pub(crate) enum Reader {
    File(File),
    Remote(Arc<dyn Remote>),
}

impl ReadAt for Reader {
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read_at(offset, buffer),
            Self::Remote(remote) => remote.read_at(offset, buffer),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering::SeqCst},
        },
        thread,
    };

    /// A film that is only there for whoever asks for a range of it.
    #[derive(Debug)]
    pub(crate) struct Elsewhere {
        film: Vec<u8>,
        port: u16,
        /// Where everybody began to read.
        pub asked: Mutex<Vec<usize>>,
        /// Nothing comes any more.
        pub gone: AtomicBool,
    }

    impl Elsewhere {
        pub fn of(film: &Path) -> (Input, Arc<Self>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let elsewhere = Arc::new(Self {
                film: std::fs::read(film).unwrap(),
                port: listener.local_addr().unwrap().port(),
                asked: Mutex::default(),
                gone: AtomicBool::new(false),
            });
            let there = Arc::downgrade(&elsewhere);
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let Some(there) = there.upgrade() else { return };
                    // Whoever hangs up has read enough.
                    thread::spawn(move || there.answer(stream).ok());
                }
            });
            let name = PathBuf::from("a film/that is elsewhere.mkv");
            (Input::remote(name, elsewhere.clone()), elsewhere)
        }

        fn answer(&self, mut stream: TcpStream) -> io::Result<()> {
            let mut from = 0;
            for line in BufReader::new(stream.try_clone()?).lines() {
                let line = line?.to_ascii_lowercase();
                if line.is_empty() {
                    break;
                }
                if let Some(range) = line.strip_prefix("range: bytes=") {
                    from = range.split('-').next().unwrap().parse().unwrap();
                }
            }
            self.asked.lock().unwrap().push(from);
            if self.gone.load(SeqCst) {
                return Ok(());
            }
            let (size, rest) = (self.film.len(), &self.film[from..]);
            write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nConnection: close\r\n\
                 Content-Range: bytes {from}-{}/{size}\r\n\
                 Content-Length: {}\r\n\r\n",
                size - 1,
                rest.len()
            )?;
            stream.write_all(rest)
        }
    }

    impl Remote for Elsewhere {
        fn stamp(&self) -> Stamp {
            Stamp {
                size: self.film.len() as u64,
                modified_ms: 0,
            }
        }

        fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
            self.check()?;
            self.film[..].read_at(offset, buffer)
        }

        fn address(&self) -> (u16, &str) {
            (self.port, "film")
        }

        fn check(&self) -> io::Result<()> {
            match self.gone.load(SeqCst) {
                true => Err(io::Error::other("nobody answers")),
                false => Ok(()),
            }
        }
    }
}
