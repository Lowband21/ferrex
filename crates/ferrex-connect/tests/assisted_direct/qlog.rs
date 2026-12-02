//! An independent, packet-level check of the actual tuple used for every send.
//! PathList alone caches transport labels and cannot prove migration safety.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    path::Path,
};

#[derive(Default)]
pub struct Summary {
    pub retransmitted_stream_frames: usize,
}

pub async fn check(
    directory: &Path,
    expect_relay_data: bool,
    expected_files: usize,
) -> Result<Summary> {
    // Endpoint::close does not destroy application-held Connection/stream
    // handles. Wait for every writer's final flush, never ignore a partial tail.
    tokio::time::timeout(super::lab::WAIT, async {
        loop {
            let files = std::fs::read_dir(directory)?
                .map(|entry| entry.map(|e| e.path()))
                .collect::<std::io::Result<Vec<_>>>()?;
            let traces: Vec<_> = files
                .iter()
                .filter(|p| p.extension().is_some_and(|e| e == "qlog"))
                .collect();
            if traces.len() == expected_files
                && traces
                    .iter()
                    .all(|p| p.with_extension("qlog.closed").exists())
            {
                return anyhow::Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .context("qlog writers did not close")??;
    let mut summary = Summary::default();
    let mut files = 0;
    let mut relay_stream_frames = 0;
    let mut direct_stream_frames = 0;
    let mut relay_application_bytes = 0;
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("qlog") {
            continue;
        }
        files += 1;
        let text = std::fs::read_to_string(&path)?;
        let mut tuples = HashMap::new();
        let mut application_tuples = HashSet::new();
        let mut sent_offsets = HashSet::new();
        for record in text.split('\u{1e}').filter(|s| !s.trim().is_empty()) {
            let value: Value = serde_json::from_str(record)?;
            let data = &value["data"];
            if value["name"] == "quic:tuple_assigned" {
                let tuple = data["tuple_id"]
                    .as_str()
                    .context("qlog tuple id")?
                    .to_owned();
                // Iroh 1.5.0's socket/mapped_addrs.rs uses this private /48.
                // Subnet 1 is relay; subnet 0 is bootstrap fanout, which can
                // include a relay and must never carry application data either.
                let remote = &data["tuple_remote"];
                let address: IpAddr = remote["ip_v4"]
                    .as_str()
                    .or_else(|| remote["ip_v6"].as_str())
                    .context("tuple has no remote IP")?
                    .parse()?;
                let relay = match address {
                    IpAddr::V6(ip)
                        if ip.segments()[..3] == [0xfd15, 0x070a, 0x510b] =>
                    {
                        match ip.segments()[3] {
                            1 => Some(true),
                            _ => None, // bootstrap or custom: no direct-path proof
                        }
                    }
                    _ => Some(false),
                };
                ensure!(
                    expect_relay_data
                        || !application_tuples.contains(&tuple)
                        || relay == Some(false),
                    "an application path changed to a non-direct tuple"
                );
                tuples.insert(tuple, relay);
            } else if value["name"] == "quic:packet_sent" {
                let tuple =
                    value["tuple"].as_str().context("packet has no tuple")?;
                let route = *tuples
                    .get(tuple)
                    .context("packet tuple was not assigned")?;
                for frame in data["frames"]
                    .as_array()
                    .context("packet has no frame list")?
                {
                    if frame["frame_type"] == "stream"
                        || frame["frame_type"] == "datagram"
                    {
                        ensure!(
                            data["header"]["packet_type"] == "1RTT",
                            "early application data is forbidden"
                        );
                        if frame["frame_type"] == "stream"
                            && frame["raw"]["length"].as_u64().unwrap_or(0) > 0
                        {
                            let stream = frame["stream_id"]
                                .as_u64()
                                .context("stream id missing")?;
                            let offset = frame["offset"]
                                .as_u64()
                                .context("stream offset missing")?;
                            if !sent_offsets.insert((stream, offset)) {
                                summary.retransmitted_stream_frames += 1;
                            }
                        }
                        let relay = route.context(
                            "application frame used bootstrap/custom tuple",
                        )?;
                        if relay {
                            relay_stream_frames += 1;
                            relay_application_bytes += frame["raw"]["length"]
                                .as_u64()
                                .context("application frame length missing")?;
                        } else {
                            direct_stream_frames += 1;
                            application_tuples.insert(tuple.to_owned());
                        }
                    }
                }
            }
        }
    }
    ensure!(
        files == expected_files,
        "expected {expected_files} endpoint qlogs, found {files}"
    );
    println!(
        "qlog actual tuples: direct_application_frames={direct_stream_frames}, relay_application_frames={relay_stream_frames}, relay_application_bytes_including_retransmissions={relay_application_bytes}"
    );
    ensure!(
        (relay_stream_frames > 0) == expect_relay_data,
        "qlog relay application-frame invariant failed"
    );
    println!(
        "qlog retransmitted STREAM offsets: {}",
        summary.retransmitted_stream_frames
    );
    Ok(summary)
}

/// Marks a trace complete only when the transport releases its final writer.
/// The standard file factory buffers until Drop without a completion signal.
pub fn factory(
    directory: &Path,
    prefix: &str,
) -> std::sync::Arc<dyn noq::QlogFactory> {
    std::sync::Arc::new(Factory {
        directory: directory.to_owned(),
        prefix: prefix.to_owned(),
    })
}
struct Factory {
    directory: std::path::PathBuf,
    prefix: String,
}
impl noq::QlogFactory for Factory {
    fn for_connection(
        &self,
        side: noq::Side,
        _remote: std::net::SocketAddr,
        cid: noq::ConnectionId,
        _now: std::time::Instant,
    ) -> Option<noq::QlogConfig> {
        let path = self
            .directory
            .join(format!("{}-{cid}-{side:?}.qlog", self.prefix));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("create owned qlog");
        Some(noq::QlogConfig::new(Box::new(Writer {
            file: std::io::BufWriter::new(file),
            closed: path.with_extension("qlog.closed"),
        })))
    }
}
struct Writer {
    file: std::io::BufWriter<std::fs::File>,
    closed: std::path::PathBuf,
}
impl std::io::Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        use std::io::Write;
        if let Err(error) = self
            .file
            .flush()
            .and_then(|()| std::fs::write(&self.closed, b"complete\n"))
        {
            eprintln!("qlog final flush failed: {error}");
        }
    }
}
