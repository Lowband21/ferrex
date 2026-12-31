//! One physical tune can supply many live windows and recorders. The last
//! owner stops the source and decoder. No player process owns a recording.
use super::{
    Accounts, CaptureMode, Channel, Problem, Result, Source, captions,
    disk::{Disk, Part},
    feed,
};
use chrono::Utc;
use parking_lot::{Mutex, RwLock};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{fs, io::AsyncWriteExt, process::Command};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) type Window = Arc<RwLock<Timeline>>;

#[derive(Debug, Default)]
pub(super) struct Timeline {
    pub parts: VecDeque<Part>,
    pub languages: Vec<String>,
    /// Monotonic media time of the oldest part. It survives window eviction.
    pub start_ms: u64,
    pub duration_ms: u64,
    pub bytes: u64,
    pub problem: Option<Problem>,
    pub ended: bool,
    pub interrupted: bool,
    pub discontinuities: u64,
    pub target_seconds: u64,
    direct_position: Option<feed::Position>,
}

impl Timeline {
    pub fn next(&self) -> u64 {
        self.parts.back().map_or(0, |p| p.serial.saturating_add(1))
    }
    pub fn push(&mut self, part: Part) {
        // Preserve the advertised target as the window slides. For raw
        // transports with no declared bound, allow two nominal 3s GOPs.
        // Accommodate an unexpectedly long GOP without ever shrinking
        // again when the part drops off the front (RFC 8216 §4.3.3.1).
        self.target_seconds = self
            .target_seconds
            .max(6)
            .max(part.millis.saturating_add(500) / 1000);
        self.duration_ms += part.millis;
        if let Some(text) = &part.captions {
            for (lang, _) in &text.languages {
                if self.languages.len() < 2 && !self.languages.contains(lang) {
                    self.languages.push(lang.clone())
                }
            }
        }
        self.bytes += part.usage();
        self.interrupted |= part.gap;
        self.parts.push_back(part);
        self.problem = None;
    }

    fn trim(&mut self, millis: u64, bytes: u64) -> Vec<PathBuf> {
        let mut old = Vec::new();
        while self.parts.len() > 1
            && (self.duration_ms > millis || self.bytes > bytes)
        {
            let part = self.parts.pop_front().expect("buffer length");
            self.duration_ms -= part.millis;
            self.start_ms += part.millis;
            self.bytes -= part.usage();
            if part.captions.is_some() {
                old.push(part.path.with_extension("captions"));
            }
            if part.gap || part.discontinuity {
                self.discontinuities += 1;
            }
            old.push(part.path);
        }
        old
    }

    pub fn part(&self, serial: u64) -> Option<&Part> {
        // A recovered journal may have holes. Its published numbers still
        // point at the original parts on disk, including after a gap.
        let offset = self
            .parts
            .binary_search_by_key(&serial, |p| p.serial)
            .ok()?;
        self.parts.get(offset)
    }

    #[cfg(test)]
    pub fn manifest(&self, key: Uuid, from_start: bool) -> Result<String> {
        self.playlist(key, from_start, None)
    }

    /// Some native demuxers expose no sliding seek range. A fixed cursor
    /// selects the first whole segment for that decoder without a new tune.
    /// Refreshes retain the cursor and still advance as old segments expire.
    pub fn playlist(
        &self,
        key: Uuid,
        from_start: bool,
        cursor: Option<u64>,
    ) -> Result<String> {
        self.rendition(key, from_start, cursor, None)
    }

    pub fn master(&self, key: Uuid, cursor: Option<u64>) -> String {
        use std::fmt::Write;
        let mut body = String::from("#EXTM3U\n#EXT-X-VERSION:6\n");
        let args = cursor.map_or_else(
            || format!("key={key}"),
            |at| format!("key={key}&cursor={at}"),
        );
        for (i, lang) in self.languages.iter().enumerate() {
            let lang = super::languages::hls(lang);
            let _ = writeln!(
                body,
                "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"text\",NAME=\"{}\",LANGUAGE=\"{lang}\",AUTOSELECT=YES,DEFAULT=NO,URI=\"text{i}.m3u8?{args}\"",
                lang.to_ascii_uppercase()
            );
        }
        let peak = self
            .parts
            .iter()
            .map(|p| p.bytes.saturating_mul(8000) / p.millis.max(1))
            .max()
            .unwrap_or(8_000_000);
        let _ = writeln!(
            body,
            "#EXT-X-STREAM-INF:BANDWIDTH={peak},SUBTITLES=\"text\"\nstream.m3u8?{args}"
        );
        body
    }

    pub fn rendition(
        &self,
        key: Uuid,
        from_start: bool,
        cursor: Option<u64>,
        language: Option<usize>,
    ) -> Result<String> {
        use std::fmt::Write;
        let mut start = self.start_ms;
        let mut skip = 0;
        let mut discontinuities = self.discontinuities;
        if let Some(at) = cursor {
            for p in self.parts.iter().take(self.parts.len().saturating_sub(1))
            {
                if start.saturating_add(p.millis) > at {
                    break;
                }
                start += p.millis;
                skip += 1;
                discontinuities += u64::from(p.gap || p.discontinuity);
            }
        }
        let Some(first) = self.parts.get(skip) else {
            return Err(self.problem.unwrap_or(Problem::Signal));
        };
        let seconds = self.target_seconds;
        let mut body = format!(
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:{seconds}\n#EXT-X-MEDIA-SEQUENCE:{}\n#EXT-X-DISCONTINUITY-SEQUENCE:{}\n",
            first.serial, discontinuities
        );
        if from_start {
            body.push_str("#EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-START:TIME-OFFSET=0,PRECISE=YES\n");
        }
        let suffix =
            language.map_or_else(|| String::from("ts"), |i| format!("{i}.vtt"));
        for p in self.parts.iter().skip(skip) {
            if p.gap || p.discontinuity {
                body.push_str("#EXT-X-DISCONTINUITY\n");
            }
            if let Some(at) =
                chrono::DateTime::<Utc>::from_timestamp_millis(p.at)
            {
                let _ = writeln!(
                    body,
                    "#EXT-X-PROGRAM-DATE-TIME:{}",
                    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                );
            }
            let _ = writeln!(
                body,
                "#EXTINF:{:.3},\n{}.{suffix}?key={key}",
                p.millis as f64 / 1000.,
                p.serial
            );
        }
        if self.ended {
            body.push_str("#EXT-X-ENDLIST\n");
        }
        Ok(body)
    }
}

/// Accounts still holding a particular tune. A reconnect can happen
/// without a client request, including after the provider ended the old
/// connection because its audience changed. Never reopen it on behalf of
/// a departed viewer. One remaining authorized viewer or job is enough.
#[derive(Debug, Default)]
pub struct Audience {
    members: Mutex<HashMap<Uuid, Weak<()>>>,
    joined: tokio::sync::Notify,
}

impl Audience {
    pub(super) fn join(&self, owner: Uuid) -> Arc<()> {
        let mut members = self.members.lock();
        members.retain(|_, alive| alive.strong_count() != 0);
        if let Some(token) = members.get(&owner).and_then(Weak::upgrade) {
            return token;
        }
        let token = Arc::new(());
        members.insert(owner, Arc::downgrade(&token));
        self.joined.notify_one();
        token
    }

    pub async fn permitted(
        &self,
        accounts: &dyn super::Provider,
        origin: Uuid,
    ) -> bool {
        let viewers = self.members.lock().clone();
        for (id, member) in viewers {
            if member.strong_count() > 0
                && accounts.may_watch(origin, id).await
                && member.strong_count() > 0
            {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone)]
pub(super) struct Subscription {
    tap: Arc<Tap>,
    _member: Arc<()>,
}

impl std::ops::Deref for Subscription {
    type Target = Tap;
    fn deref(&self) -> &Tap {
        &self.tap
    }
}

pub(super) struct Consumer {
    pub id: Uuid,
    pub owner: Uuid,
}

#[derive(Debug)]
pub(super) struct Tap {
    source: Uuid,
    pub window: Window,
    captures: AtomicUsize,
    lifetime: Lifetime,
}

#[derive(Debug, Clone, Default)]
struct Lifetime {
    audience: Arc<Audience>,
    cancel: CancellationToken,
    release: CancellationToken,
    /// Closing the input lets FFmpeg publish the last, possibly short part.
    drain: CancellationToken,
}

impl Tap {
    fn subscribe(self: Arc<Self>, owner: Uuid) -> Subscription {
        let member = self.lifetime.audience.join(owner);
        Subscription {
            tap: self,
            _member: member,
        }
    }

    pub fn attach(&self) {
        self.captures.fetch_add(1, Ordering::AcqRel);
    }
    pub fn detach(&self) {
        self.captures.fetch_sub(1, Ordering::AcqRel);
    }
    pub fn recording(&self) -> bool {
        self.captures.load(Ordering::Acquire) > 0
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.lifetime.cancel.cancel();
    }
}

#[derive(Default)]
pub(super) struct Hub(Mutex<HashMap<Uuid, Weak<Tap>>>);

pub(super) struct Engine {
    pub disk: Disk,
    pub ffmpeg: PathBuf,
    pub accounts: Accounts,
    pub stop: CancellationToken,
}

pub(super) enum Use<'a> {
    Viewer(Option<&'a Subscription>),
    /// Stations also due at this clock tick can share a warm receiver.
    Recording(&'a HashSet<Uuid>),
}

impl Hub {
    pub fn tuned(&self, channel: Uuid) -> bool {
        self.0
            .lock()
            .get(&channel)
            .is_some_and(|tap| tap.strong_count() > 0)
    }
    pub fn used(&self, source: Uuid) -> u16 {
        self.0
            .lock()
            .values()
            .filter_map(Weak::upgrade)
            .filter(|tap| tap.source == source)
            .count() as u16
    }

    /// Release a source only when the recording is its sole user. Remove it
    /// from the pool atomically so that a channel switch cannot reuse a
    /// draining converter. The recorder keeps the folder alive until copied.
    pub fn drain(&self, subscription: &Subscription) {
        let tap = &subscription.tap;
        let mut entries = self.0.lock();
        if Arc::strong_count(tap) == 1 {
            entries.retain(|_, v| v.as_ptr() != Arc::as_ptr(tap));
            tap.lifetime.drain.cancel();
        }
    }

    #[cfg(test)]
    pub fn tune(
        &self,
        engine: &Arc<Engine>,
        source: &Source,
        channel: &Channel,
        limit: u16,
        consumer: Uuid,
    ) -> Result<Subscription> {
        self.switch(
            engine,
            source,
            channel,
            limit,
            Consumer {
                id: consumer,
                owner: consumer,
            },
            Use::Viewer(None),
        )
    }

    /// Check a proposed change of station before retiring the previous
    /// screen. A shared tune, in particular a recording, still costs a slot.
    pub fn switch(
        &self,
        engine: &Arc<Engine>,
        source: &Source,
        channel: &Channel,
        limit: u16,
        consumer: Consumer,
        purpose: Use<'_>,
    ) -> Result<Subscription> {
        let mut entries = self.0.lock();
        entries.retain(|_, v| v.strong_count() != 0);
        let key = if source.share {
            channel.station.id
        } else {
            Uuid::new_v5(&channel.station.id, consumer.id.as_bytes())
        };
        if let Some(tap) = entries.get(&key).and_then(Weak::upgrade) {
            return Ok(tap.subscribe(consumer.owner));
        }
        let replace = match purpose {
            Use::Viewer(Some(t)) if Arc::strong_count(&t.tap) == 1 => {
                Some(&t.tap)
            }
            _ => None,
        };
        if entries
            .values()
            .filter_map(Weak::upgrade)
            .filter(|t| {
                t.source == source.id
                    && replace.is_none_or(|old| !Arc::ptr_eq(old, t))
            })
            .count()
            >= usize::from(limit)
        {
            let Use::Recording(wanted) = purpose else {
                return Err(Problem::Busy);
            };
            if limit == 0 {
                return Err(Problem::Busy);
            }
            // Scheduling is serialized. A concurrent viewer can never take
            // the slot between relinquishing it and admitting the recorder.
            // Evict only a live-only tune and disturb the fewest viewers.
            let (old, tap) = entries
                .iter()
                .filter_map(|(id, v)| Some((*id, v.upgrade()?)))
                .filter(|(_, t)| t.source == source.id && !t.recording())
                .min_by_key(|(id, t)| {
                    (wanted.contains(id), Arc::strong_count(t), *id)
                })
                .ok_or(Problem::Busy)?;
            entries.remove(&old);
            tap.lifetime.release.cancel();
        }
        if let Some(old) = replace {
            entries.retain(|_, v| v.as_ptr() != Arc::as_ptr(old));
            old.lifetime.cancel.cancel();
        }
        let tap = Arc::new(Tap {
            source: source.id,
            window: Default::default(),
            captures: AtomicUsize::new(0),
            lifetime: Lifetime {
                cancel: engine.stop.child_token(),
                ..Lifetime::default()
            },
        });
        entries.insert(key, Arc::downgrade(&tap));
        let tap = tap.subscribe(consumer.owner);
        let mut tuned = channel.clone();
        tuned.station.programmes.clear();
        tuned.keys.clear();
        tokio::spawn(worker(
            engine.clone(),
            source.clone(),
            tuned,
            tap.window.clone(),
            tap.lifetime.clone(),
        ));
        Ok(tap)
    }
}

async fn worker(
    engine: Arc<Engine>,
    source: Source,
    channel: Channel,
    window: Window,
    lifetime: Lifetime,
) {
    let Lifetime {
        cancel,
        drain,
        release,
        audience,
    } = &lifetime;
    let folder = engine.disk.buffer(Uuid::new_v4());
    if !engine.disk.buffers_available()
        || fs::create_dir(&folder).await.is_err()
    {
        let mut w = window.write();
        w.problem = Some(Problem::Storage);
        w.ended = true;
        return;
    }
    let mut retry = 1;
    while !cancel.is_cancelled() {
        let before = window.read().next();
        let result = tokio::select! {
            _=cancel.cancelled()=>break,
            _=release.cancelled()=>break,
            r=pass(&engine,&source,&channel,&folder,&window,&lifetime)=>r,
        };
        if drain.is_cancelled() {
            break;
        }
        let problem = result.err().unwrap_or(Problem::Signal);
        {
            let mut w = window.write();
            w.problem = Some(problem);
            if w.next() > before {
                retry = 1;
            }
            if !w.parts.is_empty() {
                w.interrupted = true;
            }
        }
        tokio::select! {
            _=cancel.cancelled()=>break,
            _=drain.cancelled()=>break,
            _=release.cancelled()=>break,
            _=audience.joined.notified(), if problem == Problem::Login=>{},
            _=tokio::time::sleep(Duration::from_secs(retry))=>{}
        }
        retry = (retry * 2).min(15);
    }
    {
        let mut w = window.write();
        w.ended = true;
        if release.is_cancelled() {
            w.problem = Some(Problem::Released);
        }
    }
    // A final collect may still need the files after the converter stops.
    cancel.cancelled().await;
    // If the volume changed, these names no longer identify our files.
    // The original buffer can be reclaimed when its volume is mounted again.
    if engine.disk.buffers_available() {
        let _ = fs::remove_dir_all(folder).await;
    }
}

pub(super) type Auxiliary = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

/// Keep the decoder confined to anonymous pipes. For split HLS audio, use
/// fd 1 and fd 2 as *inputs*, explicitly selected with -i pipe:N. Output is
/// already a set of local segment files. No source URL, listen socket or
/// network-capable FFmpeg protocol is involved.
#[cfg(unix)]
pub(super) fn auxiliary(cmd: &mut Command, n: usize) -> Result<Auxiliary> {
    let (tx, rx) =
        tokio::net::unix::pipe::pipe().map_err(|_| Problem::Converter)?;
    let input =
        Stdio::from(rx.into_blocking_fd().map_err(|_| Problem::Converter)?);
    match n {
        1 => {
            cmd.stdout(input);
        }
        2 => {
            cmd.stderr(input);
        }
        _ => return Err(Problem::Unsupported),
    }
    Ok(Box::new(tx))
}

fn extra_input(cmd: &mut Command, n: usize) -> Result<Auxiliary> {
    let writer = auxiliary(cmd, n)?;
    cmd.args([
        "-protocol_whitelist",
        "pipe",
        "-format_whitelist",
        "mpegts,mov,matroska,webm,aac,ac3,eac3,mp3",
        "-probesize",
        "1000000",
        "-analyzeduration",
        "1500000",
        "-i",
        &format!("pipe:{n}"),
    ]);
    Ok(writer)
}

#[cfg(not(unix))]
pub(super) fn auxiliary(_cmd: &mut Command, _n: usize) -> Result<Auxiliary> {
    Err(Problem::Unsupported)
}

fn converter(
    path: &Path,
    mode: CaptureMode,
    folder: &Path,
    prefix: &str,
    audio: &[feed::Rendition],
) -> Result<(Command, Vec<Auxiliary>)> {
    let mut cmd = Command::new(path);
    cmd.kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "-hide_banner",
            "-loglevel",
            if audio.len() == 2 { "quiet" } else { "error" },
            "-nostdin",
            "-fflags",
            "+genpts+discardcorrupt",
            "-protocol_whitelist",
            "pipe",
            "-format_whitelist",
            "mpegts,mov,matroska,webm,flv,mpeg,h264,aac",
            "-probesize",
            "4000000",
            "-analyzeduration",
            "3000000",
            "-i",
            "pipe:0",
        ]);
    let inputs = (1..=audio.len())
        .map(|n| extra_input(&mut cmd, n))
        .collect::<Result<Vec<_>>>()?;
    cmd.args(["-map", "0:v:0"]);
    for (i, track) in audio.iter().enumerate() {
        cmd.args(["-map", &format!("{}:a:0", i + 1)]);
        cmd.args([
            &format!("-metadata:s:a:{i}"),
            &format!("language={}", track.language),
        ]);
    }
    // Scope the negative mapping explicitly. A bare -map_metadata -1
    // also suppresses the language descriptors on individual tracks.
    cmd.args([
        "-map",
        "0:a?",
        "-map",
        "0:s?",
        "-map_metadata:g",
        "-1",
        "-map_chapters",
        "-1",
    ]);
    match mode {
        CaptureMode::Copy => {
            cmd.args(["-c", "copy"]);
        }
        CaptureMode::Compatible => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "21",
                "-pix_fmt",
                "yuv420p",
                "-threads",
                "4",
                "-force_key_frames",
                "expr:gte(t,n_forced*3)",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-ac",
                "2",
                "-c:s",
                "copy",
            ]);
        }
    }
    cmd.args([
        "-f",
        "segment",
        "-segment_format",
        "mpegts",
        "-segment_time",
        "3",
        "-segment_list_size",
        "32",
        "-segment_list_flags",
        "+live",
        "-segment_list_type",
        "csv",
        "-segment_list",
    ])
    .arg(folder.join(format!("{prefix}.csv")))
    .arg(folder.join(format!("{prefix}-%010d.ts")));
    Ok((cmd, inputs))
}

/// A closed HLS transport segment needs no remux. Share the same publication
/// and eviction rules as the FFmpeg path and journal programme boundaries.
async fn direct(
    disk: &Disk,
    folder: &Path,
    window: &Window,
    mut stream: feed::Feed,
    mut chunk: feed::Chunk,
    tracks: captions::Tracks,
    drain: &CancellationToken,
) -> Result<()> {
    let mut first = true;
    let mut utc = Utc::now().timestamp_millis();
    loop {
        if !chunk.transport() {
            return Err(Problem::Format);
        }
        let bytes = chunk.data.len() as u64;
        if bytes > disk.policy.buffer_limit() {
            return Err(Problem::Buffer);
        }
        if disk.writable() < bytes {
            return Err(Problem::Storage);
        }
        let path = folder.join(format!("{}.ts", Uuid::new_v4().simple()));
        let mut file = fs::File::create_new(&path)
            .await
            .map_err(|_| Problem::Storage)?;
        if file.write_all(&chunk.data).await.is_err()
            || file.flush().await.is_err()
        {
            drop(file);
            if disk.buffers_available() {
                let _ = fs::remove_file(path).await;
            }
            return Err(Problem::Storage);
        }
        drop(file);
        let captions = if !tracks.empty()
            && let Some(pts) = captions::pts(&chunk.data)
        {
            tracks.store(&path, pts, pts, chunk.millis).await
        } else {
            None
        };
        let at = chunk.at.unwrap_or(utc);
        utc = at.saturating_add(chunk.millis as i64);
        let old = {
            let mut w = window.write();
            let serial = w.next();
            w.push(Part {
                captions,
                serial,
                path,
                millis: chunk.millis,
                bytes,
                at,
                gap: chunk.gap || (first && serial > 0 && !chunk.continuation),
                discontinuity: chunk.discontinuity,
            });
            w.target_seconds = w.target_seconds.max(chunk.target_seconds);
            w.direct_position = chunk.position.take();
            w.trim(
                u64::from(disk.policy.buffer_minutes) * 60000,
                disk.policy.buffer_limit(),
            )
        };
        if !disk.buffers_available() {
            return Err(Problem::Storage);
        }
        for path in old {
            let _ = fs::remove_file(path).await;
        }
        first = false;
        if drain.is_cancelled() {
            return Ok(());
        }
        drop(chunk);
        let Some(next) =
            tokio::time::timeout(Duration::from_secs(35), stream.next())
                .await
                .map_err(|_| Problem::Signal)??
        else {
            return Ok(());
        };
        chunk = next;
    }
}

async fn pass(
    engine: &Engine,
    source: &Source,
    channel: &Channel,
    folder: &Path,
    window: &Window,
    lifetime: &Lifetime,
) -> Result<()> {
    let drain = &lifetime.drain;
    let disk = &engine.disk;
    if disk.status(0).available == 0 {
        return Err(Problem::Storage);
    }
    let (stream, first) =
        tokio::time::timeout(Duration::from_secs(30), async {
            let mut stream = feed::Feed::open(
                source,
                channel,
                &engine.accounts,
                &lifetime.audience,
            )
            .await?;
            stream.resume(window.read().direct_position.clone());
            let first = stream.next().await?.ok_or(Problem::Signal)?;
            Ok::<_, Problem>((stream, first))
        })
        .await
        .map_err(|_| Problem::Signal)??;
    let audio = stream.audio().to_vec();
    let clock = (!stream.subtitles().is_empty())
        .then(|| captions::pts(&first.data))
        .flatten();
    let tracks = captions::Tracks::start(
        &source.net,
        if clock.is_some() {
            stream.subtitles()
        } else {
            &[]
        },
    )
    .await;
    if source.mode == CaptureMode::Copy && first.transport() && audio.is_empty()
    {
        return direct(disk, folder, window, stream, first, tracks, drain)
            .await;
    }
    let anchor = first.at.unwrap_or_else(|| Utc::now().timestamp_millis());
    let prefix = Uuid::new_v4().simple().to_string();
    let (mut cmd, inputs) =
        converter(&engine.ffmpeg, source.mode, folder, &prefix, &audio)?;
    if !disk.buffers_available() {
        return Err(Problem::Storage);
    }
    let mut child = cmd.spawn().map_err(|_| Problem::Converter)?;
    drop(cmd);
    let stdin = child.stdin.take().ok_or(Problem::Converter)?;
    let missing = std::sync::atomic::AtomicBool::new(false);
    let gap = &missing;
    let deliver = async move {
        let extra = futures_util::future::try_join_all(
            audio.iter().zip(inputs).map(|(track, input)| {
                feed::Feed::audio_to(&source.net, track, input, gap)
            }),
        );
        tokio::try_join!(stream.pump(first, stdin, gap), extra)?;
        Ok(())
    };
    let send = async {
        tokio::select! {
            result=deliver=>result,
            _=drain.cancelled()=>Ok(()),
        }
    };
    tokio::pin!(send);
    let mut check = tokio::time::interval(Duration::from_millis(250));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut position = 0;
    let mut last = Instant::now();
    let mut input = None;
    // Opening the source anchors the first media instant. Waiting for the
    // first index update would shift every part by probe and encoder delay,
    // making a segment just before the end appear to belong to the next job.
    let mut utc = anchor;
    let index = folder.join(format!("{prefix}.csv"));
    let outcome = 'collect: loop {
        let done = tokio::select! {
            result=&mut send, if input.is_none()=>{input=Some(result);false}
            _=child.wait()=>true,
            _=check.tick()=>false,
        };
        if !disk.buffers_available() {
            break Err(Problem::Storage);
        }
        if let Ok(csv) = fs::read_to_string(&index).await {
            for line in csv.lines() {
                let Some((n, millis)) = closed(line, &prefix) else {
                    continue;
                };
                if n < position {
                    continue;
                }
                if n > position {
                    // A burst may have rolled the index past the reader or
                    // contained rows without a playable duration.
                    discard_segments(disk, folder, &prefix, position..n).await;
                }
                let path = folder.join(format!("{prefix}-{n:010}.ts"));
                let Ok(meta) = fs::metadata(&path).await else {
                    break 'collect Err(Problem::Storage);
                };
                let bytes = meta.len();
                if bytes == 0 {
                    continue;
                }
                if bytes > disk.policy.buffer_limit() {
                    break 'collect Err(Problem::Buffer);
                }
                let at = utc;
                let captions = if let Some(from) = clock {
                    let mut prefix = Vec::new();
                    use tokio::io::AsyncReadExt;
                    if let Ok(file) = fs::File::open(&path).await
                        && file
                            .take(188 * 1024)
                            .read_to_end(&mut prefix)
                            .await
                            .is_ok()
                        && let Some(output) = captions::pts(&prefix)
                    {
                        tracks
                            .store(
                                &path,
                                from + (at - anchor) * 90,
                                output,
                                millis,
                            )
                            .await
                    } else {
                        None
                    }
                } else {
                    None
                };
                utc += millis as i64;
                let old = {
                    let mut w = window.write();
                    let serial = w.next();
                    w.direct_position = None;
                    let gap = missing
                        .swap(false, std::sync::atomic::Ordering::Relaxed)
                        || n != position
                        || (position == 0 && serial > 0);
                    w.push(Part {
                        captions,
                        serial,
                        path,
                        millis,
                        bytes,
                        gap,
                        discontinuity: false,
                        at,
                    });
                    w.trim(
                        u64::from(disk.policy.buffer_minutes) * 60000,
                        disk.policy.buffer_limit(),
                    )
                };
                for path in old {
                    let _ = fs::remove_file(path).await;
                }
                position = n + 1;
                last = Instant::now();
            }
        }
        if done {
            break input.unwrap_or(Err(Problem::Signal));
        }
        if last.elapsed() > Duration::from_secs(35) {
            break Err(Problem::Signal);
        }
        if disk.writable() == 0 {
            break Err(Problem::Storage);
        }
        // An input with rare keyframes can keep the first file open
        // indefinitely. Enforce the cap on the unfinished part, too.
        let open = folder.join(format!("{prefix}-{position:010}.ts"));
        if fs::metadata(open)
            .await
            .is_ok_and(|m| m.len() > disk.policy.buffer_limit())
        {
            break Err(Problem::Buffer);
        }
    };
    // An incomplete segment must never appear in a playlist. Discard it
    // even on reconnect, before a new process starts a new generation.
    if child.id().is_some() {
        let _ = child.kill().await;
    }
    if disk.buffers_available() {
        let _ = fs::remove_file(index).await;
        let _ = fs::remove_file(folder.join(format!("{prefix}.csv.tmp"))).await;
        discard_segments(disk, folder, &prefix, position..).await;
    }
    outcome
}

/// A stalled muxer can leave several files beyond the last closed part.
/// Scan the allocated names instead of iterating a possibly corrupt index.
/// Never touch the published prefix, another process's files or capture links.
async fn discard_segments(
    disk: &Disk,
    folder: &Path,
    prefix: &str,
    range: impl std::ops::RangeBounds<u64>,
) {
    if !disk.buffers_available() {
        return;
    }
    let Ok(mut entries) = fs::read_dir(folder).await else {
        return;
    };
    while let Ok(Some(file)) = entries.next_entry().await {
        if file
            .file_name()
            .to_str()
            .and_then(|name| segment_number(name, prefix))
            .is_some_and(|n| range.contains(&n))
            && file.file_type().await.is_ok_and(|kind| kind.is_file())
            && disk.buffers_available()
        {
            let _ = fs::remove_file(file.path()).await;
        }
    }
}

fn segment_number(name: &str, prefix: &str) -> Option<u64> {
    let n = name
        .strip_prefix(prefix)?
        .strip_prefix('-')?
        .strip_suffix(".ts")?;
    if n.len() != 10 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}

fn closed(line: &str, prefix: &str) -> Option<(u64, u64)> {
    let mut row = line.split(',');
    let n = segment_number(row.next()?.trim_matches('"'), prefix)?;
    let start: f64 = row.next()?.parse().ok()?;
    let end: f64 = row.next()?.parse().ok()?;
    let millis = ((end - start) * 1000.).round() as u64;
    (1..=120_000).contains(&millis).then_some((n, millis))
}

#[cfg(test)]
mod tests;
