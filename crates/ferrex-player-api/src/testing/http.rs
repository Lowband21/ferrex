//! A loopback HTTP/1.1 server for tests, with injected faults: one thread
//! per connection, each request recorded, each answered by the test's
//! handler with a status, a body and a fault (a dropped connection, an answer
//! cut short or held back). It stops when dropped.
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// A request the server read.
#[derive(Debug, Clone)]
pub struct Request {
    /// The method, as sent.
    pub method: String,
    /// The path and query, as sent.
    pub target: String,
    /// The `Authorization` header's value, or empty.
    pub bearer: String,
    /// The request line and headers.
    pub head: String,
    /// The body.
    pub body: Vec<u8>,
}

/// What the server answers, and the fault it injects.
pub struct Reply {
    /// The status code.
    pub status: u16,
    /// The body.
    pub body: String,
    /// Extra header lines, each ending in `\r\n`.
    pub headers: String,
    /// Promise 20 more body bytes than are sent, then close: the connection
    /// drops mid-answer.
    pub truncate: bool,
    /// Send the head, notify, and hold the body until the receiver gets a
    /// value (or 5 s pass).
    pub body_gate:
        Option<(Arc<tokio::sync::Notify>, std::sync::mpsc::Receiver<()>)>,
    /// Close the connection without answering at all.
    pub hang_up: bool,
}

impl Reply {
    /// A 200 with the API's success envelope around `data`.
    pub fn data(data: impl serde::Serialize) -> Self {
        Self::raw(
            200,
            serde_json::json!({"status":"success", "data":data}).to_string(),
        )
    }

    /// `status` with `body` as it is.
    pub fn raw(status: u16, body: String) -> Self {
        Self {
            status,
            body,
            headers: String::new(),
            truncate: false,
            body_gate: None,
            hang_up: false,
        }
    }

    /// `status` with the API's error envelope.
    pub fn error(status: u16, message: &str) -> Self {
        Self::raw(
            status,
            serde_json::json!({"error":{"message":message,"status":status}})
                .to_string(),
        )
    }

    /// No answer: the connection closes as soon as the request is read.
    pub fn hang_up() -> Self {
        Self {
            hang_up: true,
            ..Self::raw(0, String::new())
        }
    }
}

/// The server. Its URL takes requests until it is dropped.
pub struct Http {
    /// `http://127.0.0.1:<port>`.
    pub url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl Http {
    /// Serve every request with `handler`'s reply.
    pub fn new(
        handler: impl Fn(&Request) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(vec![]));
        let stop = Arc::new(AtomicBool::new(false));
        let (saved, stopping) = (requests.clone(), stop.clone());
        let handler = Arc::new(handler);
        let join = thread::spawn(move || {
            let mut workers = vec![];
            let deadline = Instant::now() + Duration::from_secs(60);
            while !stopping.load(Ordering::SeqCst) {
                assert!(Instant::now() < deadline, "HTTP test did not finish");
                let (socket, _) = match listener.accept() {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                let (saved, handler) = (saved.clone(), handler.clone());
                workers.push(thread::spawn(move || {
                    serve(socket, &saved, handler.as_ref())
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            url,
            requests,
            stop,
            join: Some(join),
        }
    }

    /// Every request read so far, in order.
    pub fn seen(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

/// Read one request and answer it. A client that closes or stalls before
/// its request is complete gets nothing.
fn serve(
    mut socket: std::net::TcpStream,
    saved: &Mutex<Vec<Request>>,
    handler: &(dyn Fn(&Request) -> Reply + Send + Sync),
) {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = vec![];
    let mut buf = [0; 4096];
    let end = loop {
        match socket.read(&mut buf) {
            Ok(n) if n > 0 => bytes.extend_from_slice(&buf[..n]),
            _ => return,
        }
        if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&bytes[..end]);
            let len = header
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|v| v.parse::<usize>().ok())
                })
                .unwrap_or(0);
            if bytes.len() >= end + 4 + len {
                break end;
            }
        }
    };
    let header = String::from_utf8_lossy(&bytes[..end]);
    let mut first = header.lines().next().unwrap().split_whitespace();
    let request = Request {
        method: first.next().unwrap().into(),
        target: first.next().unwrap().into(),
        bearer: header
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                    .map(|(_, v)| v.trim().to_owned())
            })
            .unwrap_or_default(),
        head: header.to_string(),
        body: bytes[end + 4..].to_vec(),
    };
    saved.lock().unwrap().push(request.clone());
    let reply = handler(&request);
    if reply.hang_up {
        return;
    }
    let extra = usize::from(reply.truncate) * 20;
    let _ = write!(
        socket,
        "HTTP/1.1 {} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
        reply.status,
        reply.body.len() + extra,
        reply.headers
    );
    if let Some((signal, wait)) = reply.body_gate {
        let _ = socket.flush();
        signal.notify_one();
        let _ = wait.recv_timeout(Duration::from_secs(5));
    }
    let _ = socket.write_all(reply.body.as_bytes());
}

impl Drop for Http {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take()
            && !thread::panicking()
        {
            j.join().unwrap();
        }
    }
}
