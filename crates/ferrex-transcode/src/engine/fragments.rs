//! Reading the fragmented MP4 that FFmpeg writes into a pipe, one track at a
//! time.

use crate::mp4::boxes;
use bytes::{Bytes, BytesMut};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Debug, thiserror::Error)]
pub(crate) enum FragmentError {
    #[error("FFmpeg wrote something unexpected: {0}")]
    Unexpected(&'static str),
    #[error(transparent)]
    Read(#[from] io::Error),
}

type Result<T> = std::result::Result<T, FragmentError>;

/// What a player needs before the first piece.
#[derive(Debug, Clone)]
pub(crate) struct Head {
    /// `ftyp` and `moov`, as FFmpeg wrote them.
    pub bytes: Bytes,
    pub time_scale: u32,
    /// The sample entry's kind and contents.
    pub entry: ([u8; 4], Bytes),
}

impl Head {
    /// A number for everything in it that a piece depends on (FNV-1a). The
    /// rest changes with FFmpeg's version and with the time a run starts at.
    pub(crate) fn mark(&self) -> u64 {
        let scale = self.time_scale.to_be_bytes();
        let (kind, contents) = &self.entry;
        let bytes = scale.iter().chain(kind).chain(contents);
        bytes.fold(0xcbf2_9ce4_8422_2325, |mark, byte| {
            (mark ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
        })
    }
}

/// One coded picture or block of sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sample {
    pub decode: u64,
    /// From decoding to presentation.
    pub offset: i32,
    pub duration: u32,
    pub key: bool,
    pub data: Bytes,
}

impl Sample {
    pub(crate) fn shown(&self) -> u64 {
        self.decode.saturating_add_signed(self.offset.into())
    }
}

#[derive(Debug)]
pub(crate) enum Part {
    Head(Head),
    Samples(Vec<Sample>),
}

/// A fragment holds half a second, so this leaves room for the largest
/// pictures there are.
const BOX_LIMIT: u64 = 256 << 20;
const NOT_A_KEYFRAME: u32 = 0x10000;

#[derive(Debug)]
pub(crate) struct Reader<R> {
    source: R,
    file_type: Bytes,
    /// A `moov` box and the length of its header, until something follows it.
    description: Option<(Bytes, usize)>,
    defaults: Defaults,
    /// Samples waiting for the media that follows them.
    fragment: Option<Fragment>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Defaults {
    duration: u32,
    size: u32,
    flags: u32,
}

#[derive(Debug)]
struct Fragment {
    /// Where the media starts, counted from the start of `moof`.
    media: usize,
    samples: Vec<(usize, u32, Sample)>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub(crate) fn new(source: R) -> Self {
        Self {
            source,
            file_type: Bytes::new(),
            description: None,
            defaults: Defaults::default(),
            fragment: None,
        }
    }

    /// The next part, or `None` at the end of the stream. A stream without
    /// samples has no head either: FFmpeg wrote one without having seen what
    /// it describes.
    pub(crate) async fn next(&mut self) -> Result<Option<Part>> {
        while let Some((kind, bytes, header)) = self.next_box().await? {
            match &kind {
                b"ftyp" => self.file_type = bytes,
                b"moov" => self.description = Some((bytes, header)),
                b"moof" => {
                    let head = self.head()?;
                    let samples = fragment(&bytes[header..], self.defaults);
                    self.fragment = Some(Fragment {
                        media: bytes.len(),
                        samples: samples.ok_or(FragmentError::Unexpected(
                            "a damaged moof box",
                        ))?,
                    });
                    if let Some(head) = head {
                        return Ok(Some(Part::Head(head)));
                    }
                }
                b"mdat" => {
                    let Some(fragment) = self.fragment.take() else {
                        return Err(FragmentError::Unexpected(
                            "media without a description",
                        ));
                    };
                    return fragment.fill(&bytes).map(Part::Samples).map(Some);
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// The head, the first time something follows it.
    fn head(&mut self) -> Result<Option<Head>> {
        let Some((moov, header)) = self.description.take() else {
            return Ok(None);
        };
        let (time_scale, entry, defaults) = describe(&moov[header..])
            .ok_or(FragmentError::Unexpected("a damaged moov box"))?;
        self.defaults = defaults;
        let mut bytes = BytesMut::from(&self.file_type[..]);
        bytes.extend_from_slice(&moov);
        Ok(Some(Head {
            bytes: bytes.freeze(),
            time_scale,
            entry,
        }))
    }

    /// A whole box and the length of its header.
    async fn next_box(&mut self) -> Result<Option<([u8; 4], Bytes, usize)>> {
        let mut start = [0; 8];
        match self.source.read(&mut start).await? {
            0 => return Ok(None),
            read => self.source.read_exact(&mut start[read..]).await?,
        };
        let mut bytes = BytesMut::from(&start[..]);
        let mut size = u64::from(u32::from_be_bytes([
            start[0], start[1], start[2], start[3],
        ]));
        if size == 1 {
            let mut long = [0; 8];
            self.source.read_exact(&mut long).await?;
            bytes.extend_from_slice(&long);
            size = u64::from_be_bytes(long);
        }
        let header = bytes.len();
        let kind = [start[4], start[5], start[6], start[7]];
        if size == 0 {
            // It goes on to the end. FFmpeg leaves this behind when it could
            // not describe a track.
            let mut rest = Vec::new();
            let mut source = (&mut self.source).take(BOX_LIMIT);
            source.read_to_end(&mut rest).await?;
            bytes.extend_from_slice(&rest);
            return Ok(Some((kind, bytes.freeze(), header)));
        }
        if size < header as u64 || size > BOX_LIMIT {
            return Err(FragmentError::Unexpected("a box of an odd size"));
        }
        bytes.resize(size as usize, 0);
        self.source.read_exact(&mut bytes[header..]).await?;
        Ok(Some((kind, bytes.freeze(), header)))
    }
}

/// How many pictures or blocks of sound a stream holds.
pub(crate) async fn count_samples(stream: &[u8]) -> Result<usize> {
    let mut reader = Reader::new(stream);
    let mut count = 0;
    while let Some(part) = reader.next().await? {
        if let Part::Samples(samples) = part {
            count += samples.len();
        }
    }
    Ok(count)
}

impl Fragment {
    fn fill(self, media: &Bytes) -> Result<Vec<Sample>> {
        self.samples
            .into_iter()
            .map(|(at, size, mut sample)| {
                let start = at.checked_sub(self.media);
                let range = start
                    .and_then(|start| {
                        Some(start..start.checked_add(size as usize)?)
                    })
                    .filter(|range| range.end <= media.len())
                    .ok_or(FragmentError::Unexpected(
                        "a sample outside its media",
                    ))?;
                sample.data = media.slice(range);
                Ok(sample)
            })
            .collect()
    }
}

fn child<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(bytes)
        .map_while(std::result::Result::ok)
        .find(|(found, _)| *found == kind)
        .map(|(_, body)| body)
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

type Description = (u32, ([u8; 4], Bytes), Defaults);

fn describe(moov: &[u8]) -> Option<Description> {
    let media = child(child(moov, b"trak")?, b"mdia")?;
    let header = child(media, b"mdhd")?;
    let scale = number(header, if header[0] == 1 { 20 } else { 12 })?;
    let table = child(child(media, b"minf")?, b"stbl")?;
    let (kind, entry) = boxes(child(table, b"stsd")?.get(8..)?).next()?.ok()?;
    let extends = child(child(moov, b"mvex")?, b"trex")?;
    let defaults = Defaults {
        duration: number(extends, 12)?,
        size: number(extends, 16)?,
        flags: number(extends, 20)?,
    };
    (scale > 0)
        .then(|| (scale, (*kind, Bytes::copy_from_slice(entry)), defaults))
}

/// The samples a `moof` announces: where each starts, its size, and all but
/// its data.
fn fragment(
    moof: &[u8],
    mut defaults: Defaults,
) -> Option<Vec<(usize, u32, Sample)>> {
    let traf = child(moof, b"traf")?;
    let header = child(traf, b"tfhd")?;
    let flags = number(header, 0)? & 0xff_ffff;
    let mut at = 8;
    let mut optional = |bit: u32, width: usize| {
        let found = (flags & bit != 0).then_some(at);
        at += if flags & bit != 0 { width } else { 0 };
        found
    };
    // A base offset would be counted from the start of the stream.
    if optional(0x1, 8).is_some() {
        return None;
    }
    optional(0x2, 4);
    if let Some(at) = optional(0x8, 4) {
        defaults.duration = number(header, at)?;
    }
    if let Some(at) = optional(0x10, 4) {
        defaults.size = number(header, at)?;
    }
    if let Some(at) = optional(0x20, 4) {
        defaults.flags = number(header, at)?;
    }
    let time = child(traf, b"tfdt")?;
    let mut decode = if time.first() == Some(&1) {
        u64::from_be_bytes(time.get(4..12)?.try_into().ok()?)
    } else {
        number(time, 4)?.into()
    };
    let mut samples = Vec::new();
    let mut position = 0;
    let runs = boxes(traf).map_while(std::result::Result::ok);
    for (_, run) in runs.filter(|(kind, _)| *kind == b"trun") {
        let flags = number(run, 0)? & 0xff_ffff;
        let count = number(run, 4)?;
        let mut at = 8;
        let mut next = |present: bool| {
            if !present {
                return Some(None);
            }
            at += 4;
            number(run, at - 4).map(Some)
        };
        if let Some(offset) = next(flags & 0x1 != 0)? {
            position = offset as usize;
        }
        let first_flags = next(flags & 0x4 != 0)?;
        for n in 0..count {
            let duration = next(flags & 0x100 != 0)?;
            let size = next(flags & 0x200 != 0)?.unwrap_or(defaults.size);
            let own_flags = next(flags & 0x400 != 0)?;
            let offset = next(flags & 0x800 != 0)?.unwrap_or(0);
            let sample_flags = own_flags
                .or(first_flags.filter(|_| n == 0))
                .unwrap_or(defaults.flags);
            let duration = duration.unwrap_or(defaults.duration);
            samples.push((
                position,
                size,
                Sample {
                    decode,
                    offset: offset as i32,
                    duration,
                    key: sample_flags & NOT_A_KEYFRAME == 0,
                    data: Bytes::new(),
                },
            ));
            position = position.checked_add(size as usize)?;
            decode = decode.checked_add(duration.into())?;
        }
    }
    Some(samples)
}
