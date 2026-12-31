//! A tuner may deliver a continuous transport stream or a rolling HLS
//! playlist. Never hand an untrusted playlist to a network-capable decoder.
use super::{
    Accounts, Channel, Problem, Result, Source,
    lineup::{Transport, attrs},
    network::{Document, Endpoint, Network, bytes},
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MANIFEST: usize = 2 << 20;
const SEGMENT: usize = 64 << 20;

/// Open once. Inspect the first part without probing the same tuner twice.
/// A ready-to-play HLS transport segment can go straight to the buffer.
pub(super) enum Feed {
    Account(super::Reader),
    Http(reqwest::Response, Option<Vec<u8>>),
    Hls(Box<Hls>),
}

pub(super) struct Chunk {
    pub data: Vec<u8>,
    pub millis: u64,
    pub target_seconds: u64,
    pub discontinuity: bool,
    pub at: Option<i64>,
    pub continuation: bool,
    pub gap: bool,
    pub position: Option<Position>,
    fragmented: bool,
}
impl std::fmt::Debug for Chunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chunk")
            .field("bytes", &self.data.len())
            .field("millis", &self.millis)
            .finish_non_exhaustive()
    }
}
impl Chunk {
    fn raw(data: Vec<u8>) -> Self {
        Self {
            data,
            millis: 0,
            target_seconds: 0,
            discontinuity: false,
            at: None,
            continuation: false,
            gap: false,
            position: None,
            fragmented: false,
        }
    }
    pub fn transport(&self) -> bool {
        self.millis > 0
            && !self.fragmented
            && self.data.len() >= 376
            && self.data.len().is_multiple_of(188)
            && self
                .data
                .chunks_exact(188)
                .all(|packet| packet[0] == 0x47 && packet[3] & 0xc0 == 0)
    }
}

impl Feed {
    pub fn resume(&mut self, position: Option<Position>) {
        if let Self::Hls(stream) = self {
            stream.previous = position;
        }
    }

    pub fn audio(&self) -> &[Rendition] {
        match self {
            Self::Hls(stream) => &stream.audio,
            _ => &[],
        }
    }

    pub fn subtitles(&self) -> &[Rendition] {
        match self {
            Self::Hls(stream) => &stream.subtitles,
            _ => &[],
        }
    }

    pub async fn read_text(
        net: &Network,
        url: &Endpoint,
        mut accept: impl FnMut(&[u8]),
    ) -> Result<()> {
        let Self::Hls(mut stream) = Self::http(net, url).await? else {
            return Err(Problem::Format);
        };
        stream.text = true;
        while let Some(chunk) = stream.next().await? {
            accept(&chunk.data);
        }
        Ok(())
    }

    pub async fn audio_to<W: AsyncWrite + Unpin>(
        net: &Network,
        track: &Rendition,
        writer: W,
        gap: &std::sync::atomic::AtomicBool,
    ) -> Result<()> {
        let mut stream = Feed::http(net, &track.url).await?;
        let first = stream.next().await?.ok_or(Problem::Signal)?;
        stream.pump(first, writer, gap).await
    }

    pub async fn open(
        source: &Source,
        channel: &Channel,
        accounts: &Accounts,
        audience: &super::Audience,
    ) -> Result<Self> {
        match &channel.transport {
            Transport::Provider(id) => Ok(Self::Account(
                accounts
                    .tune(
                        source.origin().ok_or(Problem::Config)?,
                        *id,
                        audience,
                    )
                    .await?,
            )),
            Transport::LocalManifest => {
                let super::config::Input::Playlist(file @ Document::File(_)) =
                    &source.input
                else {
                    return Err(Problem::Config);
                };
                let (_, body) = source.net.read(file, MANIFEST).await?;
                Ok(Self::Hls(Box::new(Hls::new(
                    source.net.clone(),
                    file.clone(),
                    body,
                ))))
            }
            Transport::Stream(endpoint) => {
                Self::http(&source.net, endpoint).await
            }
        }
    }

    async fn http(net: &Network, initial: &Endpoint) -> Result<Self> {
        let (url, mut response) = net.open(initial).await?;
        let mut prefix = Vec::new();
        while prefix.len() < 10 {
            let chunk = response
                .chunk()
                .await
                .map_err(|_| Problem::Signal)?
                .ok_or(Problem::Signal)?;
            prefix.extend_from_slice(&chunk);
        }
        if !prefix
            .strip_prefix(&[0xef, 0xbb, 0xbf])
            .unwrap_or(&prefix)
            .starts_with(b"#EXTM3U")
        {
            return Ok(Self::Http(response, Some(prefix)));
        }
        if prefix.len() > MANIFEST {
            return Err(Problem::Large);
        }
        prefix.extend_from_slice(
            &bytes(response, MANIFEST - prefix.len()).await?,
        );
        let body = String::from_utf8(prefix).map_err(|_| Problem::Format)?;
        Ok(Self::Hls(Box::new(Hls::new(
            net.clone(),
            Document::Http(url),
            body,
        ))))
    }

    pub async fn next(&mut self) -> Result<Option<Chunk>> {
        match self {
            Self::Account(reader) => {
                let mut data = vec![0; 64 * 1024];
                let n = tokio::time::timeout(
                    Duration::from_secs(20),
                    reader.read(&mut data),
                )
                .await
                .map_err(|_| Problem::Signal)?
                .map_err(|_| Problem::Signal)?;
                if n == 0 {
                    return Err(Problem::Signal);
                }
                data.truncate(n);
                Ok(Some(Chunk::raw(data)))
            }
            Self::Http(response, prefix) => {
                let bytes = if let Some(prefix) = prefix.take() {
                    prefix
                } else {
                    response
                        .chunk()
                        .await
                        .map_err(|_| Problem::Signal)?
                        .ok_or(Problem::Signal)?
                        .to_vec()
                };
                Ok(Some(Chunk::raw(bytes)))
            }
            Self::Hls(stream) => stream.next().await,
        }
    }

    pub async fn pump<W: AsyncWrite + Unpin>(
        mut self,
        mut chunk: Chunk,
        mut writer: W,
        gap: &std::sync::atomic::AtomicBool,
    ) -> Result<()> {
        loop {
            if chunk.gap {
                gap.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            writer
                .write_all(&chunk.data)
                .await
                .map_err(|_| Problem::Converter)?;
            let Some(next) = self.next().await? else {
                return Ok(());
            };
            chunk = next;
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Rendition {
    pub url: Endpoint,
    pub language: String,
    group: String,
    preferred: bool,
    subtitle: bool,
}

impl Rendition {
    fn parse(master: &Document, info: &str) -> Option<Self> {
        let fields = attrs(info);
        let subtitle = match fields.get("type")?.as_str() {
            "AUDIO" => false,
            "SUBTITLES" => true,
            _ => return None,
        };
        let group = fields.get("group-id")?.clone();
        let uri = fields.get("uri")?;
        let url = master.join(uri)?;
        let lang = fields.get("language").map(String::as_str).unwrap_or("");
        let language = super::languages::transport(lang);
        let preferred = fields.get("default").is_some_and(|s| s == "YES");
        Some(Self {
            url,
            group,
            language,
            preferred,
            subtitle,
        })
    }
}

/// A complete object or one finite, inclusive HTTP byte range. An implicit
/// offset is valid only after a range of the same object.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Resource {
    url: Endpoint,
    range: Option<(u64, u64)>,
}

impl Resource {
    fn parse(
        url: Endpoint,
        spec: Option<&str>,
        previous: Option<&Self>,
        limit: usize,
    ) -> Result<Self> {
        let Some(spec) = spec else {
            return Ok(Self { url, range: None });
        };
        let (length, offset) = match spec.split_once('@') {
            Some((n, at)) => {
                (n, at.parse::<u64>().map_err(|_| Problem::Format)?)
            }
            None => {
                let last = previous
                    .filter(|p| p.url == url)
                    .and_then(|p| p.range)
                    .and_then(|(_, hi)| hi.checked_add(1))
                    .ok_or(Problem::Format)?;
                (spec, last)
            }
        };
        let n = length.parse::<u64>().map_err(|_| Problem::Format)?;
        if n == 0 || n > limit as u64 {
            return Err(Problem::Large);
        }
        let end = offset.checked_add(n - 1).ok_or(Problem::Format)?;
        Ok(Self {
            url,
            range: Some((offset, end)),
        })
    }

    async fn read(&self, net: &Network, limit: usize) -> Result<Vec<u8>> {
        let expected = self.range.map(|(a, b)| (b - a + 1) as usize);
        if expected.is_some_and(|n| n > limit) {
            return Err(Problem::Large);
        }
        let (_, response) = net.fetch(&self.url, self.range).await?;
        let data = bytes(response, expected.unwrap_or(limit)).await?;
        if expected.is_some_and(|n| n != data.len()) {
            return Err(Problem::Signal);
        }
        Ok(data)
    }
}

#[derive(Debug)]
struct Segment {
    resource: Resource,
    init: Option<Resource>,
    at: Option<i64>,
    gap: bool,
    millis: u64,
    discontinuity: bool,
}
#[derive(Debug, Default)]
struct Page {
    sequence: u64,
    target: u64,
    choice: Option<Endpoint>,
    audio: Vec<Rendition>,
    subtitles: Vec<Rendition>,
    segments: Vec<Segment>,
    ended: bool,
}

fn parse(url: &Document, content: &str) -> Result<Page> {
    let mut page = Page::default();
    let mut variant = None;
    let mut group = None;
    let mut text_group = None;
    let mut rate = 0;
    let mut range = None;
    let mut at: Option<i64> = None;
    let mut init = None;
    let mut gap = false;
    let mut millis = 0;
    let mut discontinuity = false;
    if !content
        .trim_start_matches('\u{feff}')
        .starts_with("#EXTM3U")
    {
        return Err(Problem::Format);
    }
    for line in content.lines().map(str::trim) {
        if let Some(p) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let fields = attrs(p);
            variant = Some((
                fields
                    .get("bandwidth")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(1),
                fields.get("audio").cloned(),
                fields.get("subtitles").cloned(),
            ));
        } else if let Some(p) = line.strip_prefix("#EXT-X-MEDIA:") {
            if let Some(track) = Rendition::parse(url, p) {
                if track.subtitle {
                    page.subtitles.push(track)
                } else {
                    page.audio.push(track)
                }
            }
        } else if let Some(p) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            page.sequence = p.trim().parse().map_err(|_| Problem::Format)?;
        } else if let Some(p) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            page.target = p.trim().parse().map_err(|_| Problem::Format)?;
        } else if let Some(p) = line.strip_prefix("#EXT-X-MAP:") {
            let fields = attrs(p);
            let resource = fields
                .get("uri")
                .and_then(|s| url.join(s))
                .ok_or(Problem::Address)?;
            init = Some(Resource::parse(
                resource,
                fields.get("byterange").map(String::as_str),
                init.as_ref(),
                MANIFEST,
            )?);
        } else if let Some(p) = line
            .strip_prefix("#EXT-X-KEY:")
            .or_else(|| line.strip_prefix("#EXT-X-SESSION-KEY:"))
        {
            if attrs(p).get("method").is_none_or(|s| s != "NONE") {
                return Err(Problem::Unsupported);
            }
        } else if let Some(value) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = Some(value.trim());
        } else if let Some(value) =
            line.strip_prefix("#EXT-X-PROGRAM-DATE-TIME:")
        {
            at = chrono::DateTime::parse_from_rfc3339(value.trim())
                .ok()
                .map(|time| time.timestamp_millis());
        } else if let Some(p) = line.strip_prefix("#EXTINF:") {
            let seconds = p
                .split(',')
                .next()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s > 0. && *s <= 120.)
                .ok_or(Problem::Format)?;
            millis = ((seconds * 1000.).round() as u64).max(1);
        } else if line == "#EXT-X-DISCONTINUITY" {
            discontinuity = true;
        } else if line == "#EXT-X-GAP" {
            gap = true;
        } else if line == "#EXT-X-ENDLIST" {
            page.ended = true;
        } else if !line.is_empty()
            && !line.starts_with('#')
            && !line.starts_with('\u{feff}')
        {
            let child = url.join(line).ok_or(Problem::Address)?;
            if let Some((n, audio, subtitles)) = variant.take() {
                if n >= rate {
                    rate = n;
                    group = audio;
                    text_group = subtitles;
                    page.choice = Some(child);
                }
            } else {
                let prior = page.segments.last().map(|s| &s.resource);
                let resource =
                    Resource::parse(child, range.take(), prior, SEGMENT)?;
                if millis == 0 {
                    return Err(Problem::Format);
                }
                page.segments.push(Segment {
                    resource,
                    at,
                    init: init.clone(),
                    gap,
                    millis,
                    discontinuity,
                });
                at = at.map(|t| t.saturating_add(millis as i64));
                gap = false;
                millis = 0;
                discontinuity = false;
            }
        }
    }
    page.audio
        .retain(|track| group.as_deref() == Some(&track.group));
    page.audio.sort_by_key(|track| !track.preferred);
    // Two auxiliary pipes carry the default track and a second language.
    // Any tracks in the selected video stream are mapped as well.
    page.audio.truncate(2);
    page.subtitles
        .retain(|track| text_group.as_deref() == Some(&track.group));
    page.subtitles.sort_by_key(|track| !track.preferred);
    page.subtitles.truncate(2);
    Ok(page)
}

/// Position of the last closed transport segment published to this tune.
/// These private addresses never leave memory. Sequence numbers alone can
/// repeat after a receiver or encoder restarts.
#[derive(Debug, Clone)]
pub(super) struct Position {
    sequence: u64,
    resource: Resource,
    until: Option<i64>,
}

impl Position {
    fn matches(&self, page: &Page) -> bool {
        let Some(index) = self
            .sequence
            .checked_sub(page.sequence)
            .and_then(|v| usize::try_from(v).ok())
        else {
            return false;
        };
        page.segments.get(index).is_some_and(|part| {
            let new = &part.resource;
            let prior = &self.resource;
            new.range == prior.range && new.url.0.path() == prior.url.0.path()
                && !matches!((self.until, part.at), (Some(end), Some(at))
                    if end.abs_diff(at.saturating_add(part.millis as i64)) > 1000
                    && at.abs_diff(chrono::Utc::now().timestamp_millis()) < 120_000)
        })
    }
}

/// A media sequence is consumed once, including over manifest reloads.
/// Restrict the initial read to the recent edge of a live presentation.
pub(super) struct Hls {
    audio: Vec<Rendition>,
    subtitles: Vec<Rendition>,
    net: Network,
    url: Document,
    first: Option<String>,
    pending: std::collections::VecDeque<Segment>,
    target_seconds: u64,
    text: bool,
    text_header: Vec<u8>,
    previous: Option<Position>,
    continuation: bool,
    next: Option<u64>,
    at: Option<i64>,
    last_map: Option<Resource>,
    depth: u8,
    stale: u8,
    ended: bool,
    delay: Option<Duration>,
}

impl Hls {
    fn new(net: Network, url: Document, first: String) -> Self {
        Self {
            audio: Vec::new(),
            subtitles: Vec::new(),
            text: false,
            text_header: Vec::new(),
            net,
            url,
            first: Some(first),
            pending: Default::default(),
            target_seconds: 0,
            previous: None,
            continuation: false,
            next: None,
            at: None,
            last_map: None,
            depth: 0,
            stale: 0,
            ended: false,
            delay: None,
        }
    }

    async fn refill(&mut self) -> Result<()> {
        if let Some(delay) = self.delay.take() {
            tokio::time::sleep(delay).await;
        }
        let data = if let Some(first) = self.first.take() {
            first
        } else {
            let (base, text) = self.net.read(&self.url, MANIFEST).await?;
            if let Some(base) = base {
                self.url = Document::Http(base);
            }
            text
        };
        let page = parse(&self.url, &data)?;
        if let Some(variant) = page.choice {
            self.audio = page.audio;
            self.subtitles = page.subtitles;
            self.depth += 1;
            if self.depth > 3 || self.next.is_some() {
                return Err(Problem::Format);
            }
            self.url = Document::Http(variant);
            return Ok(());
        }
        // Pass the advertised bound to the new presentation before its
        // first segment. A rolling playlist can start on a short part.
        self.target_seconds = page.target.min(120);
        if self.next.is_some_and(|n| n < page.sequence) {
            return Err(Problem::Signal);
        }
        let first = self.next.is_none();
        // An upstream read can fail while the playlist still contains all
        // missed parts. Resume *after* the last published part, even when
        // more than the usual three initial live segments are waiting.
        if first
            && let Some(position) = self.previous.take()
            && position.matches(&page)
        {
            self.next =
                Some(position.sequence.checked_add(1).ok_or(Problem::Format)?);
            self.at = position.until;
            self.continuation = true;
        }
        let mut start = self.next.unwrap_or_else(|| {
            if page.ended {
                page.sequence
            } else {
                page.sequence.saturating_add(
                        page.segments.len().saturating_sub(3) as u64,
                    )
            }
        });
        for (i, item) in page.segments.into_iter().enumerate() {
            let index =
                page.sequence.checked_add(i as u64).ok_or(Problem::Format)?;
            if index < start {
                continue;
            }
            self.pending.push_back(item);
            start = index.checked_add(1).ok_or(Problem::Format)?;
        }
        if first && !page.ended && self.at.is_none() {
            // The playlist's last closed segment is the edge. Anchoring the
            // oldest segment at 'now' would shift every recording backwards.
            let span =
                self.pending.iter().map(|s| s.millis as i64).sum::<i64>();
            self.at = Some(chrono::Utc::now().timestamp_millis() - span);
        }
        self.stale = if self.pending.is_empty() {
            self.stale + 1
        } else {
            0
        };
        if self.stale > 8 {
            return Err(Problem::Signal);
        }
        self.next = Some(start);
        self.ended = page.ended;
        self.delay =
            Some(Duration::from_millis(page.target.clamp(1, 10) * 500));
        Ok(())
    }

    async fn next(&mut self) -> Result<Option<Chunk>> {
        let mut missed = false;
        let (item, index) = loop {
            while self.pending.is_empty() {
                if self.ended {
                    return Ok(None);
                }
                self.refill().await?;
            }
            let index = self
                .next
                .and_then(|n| n.checked_sub(self.pending.len() as u64))
                .ok_or(Problem::Format)?;
            let item = self.pending.pop_front().ok_or(Problem::Format)?;
            if !item.gap {
                break (item, index);
            }
            // The provider already declared that this part is missing.
            // Do not keep reconnecting to request a file that cannot exist.
            self.at = self.at.map(|t| t.saturating_add(item.millis as i64));
            self.continuation = false;
            missed = true;
        };
        let mut data = Vec::new();
        let fragmented = item.init.is_some();
        if let Some(init) = item.init
            && (item.discontinuity || self.last_map.as_ref() != Some(&init))
        {
            data = init
                .read(&self.net, if self.text { 65536 } else { MANIFEST })
                .await?;
            if self.text {
                self.text_header = data.clone();
            }
            self.last_map = Some(init);
        } else if self.text && fragmented {
            data = self.text_header.clone();
        }
        let body = item
            .resource
            .read(&self.net, if self.text { 256 * 1024 } else { SEGMENT })
            .await?;
        if body.is_empty() {
            return Err(Problem::Signal);
        }
        if data.is_empty() {
            data = body
        } else {
            data.extend_from_slice(&body)
        }
        // Respect a broadcast clock close to the presentation. Some
        // repeaters leave an old air date on sessions replayed as live.
        let at = match (self.at, item.at) {
            (Some(estimate), Some(stamp))
                if stamp.abs_diff(estimate) <= 120_000 =>
            {
                Some(stamp)
            }
            (estimate, _) => estimate,
        };
        self.at = at.map(|t| t.saturating_add(item.millis as i64));
        Ok(Some(Chunk {
            data,
            millis: item.millis,
            target_seconds: self.target_seconds,
            discontinuity: item.discontinuity,
            at,
            continuation: std::mem::take(&mut self.continuation),
            gap: missed,
            position: Some(Position {
                sequence: index,
                resource: item.resource,
                until: self.at,
            }),
            fragmented,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::broadcast::tests::serve;
    use axum::{Router, routing::get};

    #[tokio::test]
    async fn a_declared_gap_does_not_prevent_delivery_of_the_rest_of_a_broadcast()
     {
        let base = serve(
            Router::new()
                .route("/1", get(|| async { "first" }))
                .route("/3", get(|| async { "last" })),
        )
        .await;
        let url = Endpoint::parse(&base).unwrap();
        let mut net = Network::new().unwrap();
        net.allow(&url);
        let mut stream=Hls::new(net,Document::Http(url),
            "#EXTM3U\n#EXTINF:4,\n1\n#EXTINF:5,\n#EXT-X-GAP\nmissing\n#EXTINF:6,\n3\n#EXT-X-ENDLIST\n".into());
        let first = stream.next().await.unwrap().unwrap();
        let last = stream.next().await.unwrap().unwrap();
        assert_eq!(first.data, b"first");
        assert!(!first.gap);
        assert!(last.gap);
        assert_eq!(last.data, b"last");
        assert_eq!(last.position.unwrap().sequence, 2);
        assert!(stream.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn byte_ranges_are_bounded_and_only_continue_on_the_same_resource() {
        use axum::http::{HeaderMap, StatusCode, header::*};
        let base = serve(
            Router::new()
                .route(
                    "/video",
                    get(|headers: HeaderMap| async move {
                        let range =
                            headers.get(RANGE).unwrap().to_str().unwrap();
                        let (a, b) = range
                            .strip_prefix("bytes=")
                            .unwrap()
                            .split_once('-')
                            .unwrap();
                        let (a, b) = (
                            a.parse::<usize>().unwrap(),
                            b.parse::<usize>().unwrap(),
                        );
                        let bytes = b"HEADaaaabbbb";
                        (
                            StatusCode::PARTIAL_CONTENT,
                            [(
                                CONTENT_RANGE,
                                format!("bytes {a}-{b}/{}", bytes.len()),
                            )],
                            bytes[a..=b].to_owned(),
                        )
                    }),
                )
                .route("/ignores", get(|| async { "entire file" })),
        )
        .await;
        let url = Endpoint::parse(&format!("{base}/index")).unwrap();
        let mut net = Network::new().unwrap();
        net.allow(&url);
        let url = Document::Http(url);
        let now = chrono::Utc::now() - chrono::Duration::seconds(7);
        let manifest = format!(
            "#EXTM3U\n#EXT-X-MAP:URI=\"video\",BYTERANGE=\"4@0\"\n#EXT-X-PROGRAM-DATE-TIME:{}\n#EXTINF:2,\n#EXT-X-BYTERANGE:4@4\nvideo\n#EXTINF:2,\n#EXT-X-BYTERANGE:4\nvideo\n",
            now.to_rfc3339()
        );
        let mut stream = Hls::new(net.clone(), url.clone(), manifest.clone());
        let start = stream.next().await.unwrap().unwrap();
        assert_eq!(start.data, b"HEADaaaa");
        assert_eq!(start.at, Some(now.timestamp_millis()));
        let next = stream.next().await.unwrap().unwrap();
        assert_eq!(next.data, b"bbbb");
        assert_eq!(next.at, Some(now.timestamp_millis() + 2000));
        let mut resumed = Hls::new(net.clone(), url.clone(), manifest.clone());
        resumed.previous = start.position;
        let continued = resumed.next().await.unwrap().unwrap();
        assert_eq!(continued.data, b"HEADbbbb");
        assert_eq!(continued.at, next.at);
        assert!(continued.continuation);
        assert!(parse(&url, &manifest.replace("4@4", "4")).is_err());
        assert!(
            parse(&url, &manifest.replace("4@4", "4@18446744073709551615"))
                .is_err()
        );
        assert!(
            parse(&url, &manifest.replace("4@4\nvideo", "4@4\nother")).is_err()
        );
        let mut stream =
            Hls::new(net, url, manifest.replace("video", "ignores"));
        assert_eq!(stream.next().await.unwrap_err(), Problem::Format);
    }

    #[tokio::test]
    async fn hls_follows_variants_and_limits_every_child_origin() {
        let addr=serve(Router::new()
            .route("/a/master",get(||async{"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=90\n../b/index.m3u8"}))
            .route("/b/index.m3u8",get(||async{"#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:2,\none\n#EXTINF:3,\ntwo\n#EXT-X-ENDLIST\n"}))
            .route("/b/init.mp4",get(||async{"header"}))
            .route("/b/one",get(||async{"part one"}))
            .route("/b/two",get(||async{"part two"}))).await;
        let url = Endpoint::parse(&format!("{addr}/a/master")).unwrap();
        let mut net = Network::new().unwrap();
        net.allow(&url);
        let mut out = vec![];
        let mut feed = Feed::http(&net, &url).await.unwrap();
        let first = feed.next().await.unwrap().unwrap();
        assert_eq!(first.millis, 2000);
        assert!(!first.transport());
        feed.pump(first, &mut out, &std::sync::atomic::AtomicBool::new(false))
            .await
            .unwrap();
        assert_eq!(out, b"headerpart onepart two");
        let url = Document::Http(url);
        let bad = "#EXTM3U\n#EXTINF:2,\nhttp://other.invalid/video.ts\n#EXT-X-ENDLIST";
        assert_eq!(
            Hls::new(net, url.clone(), bad.into())
                .next()
                .await
                .unwrap_err(),
            Problem::Origin
        );
        assert_eq!(
            parse(&url, "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES\n").unwrap_err(),
            Problem::Unsupported
        );
    }
}
