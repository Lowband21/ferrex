//! The picture on the screen, reduced while libmpv still owns the original.
//!
//! A 4K picture takes 33 MB, more than an ordinary reply may carry. It is read
//! in place, and only its small copy leaves the owner thread.

use std::{ffi::CStr, fmt};

use crate::raw::{
    FORMAT_BYTE_ARRAY, FORMAT_INT64, FORMAT_NODE_MAP, FORMAT_STRING,
    RawMpvEventCommand, RawMpvNode,
};

mod color;
pub use color::MpvFrameColor;

/// The largest original to read, in bytes. It leaves room for 5K at four bytes
/// a pixel, but not for 8K.
pub const MAX_FRAME_SOURCE_BYTES: usize = 64 * 1024 * 1024;

/// Asks for the picture on the screen, without subtitles or controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpvFrameRequest {
    /// Comes back with the picture.
    pub token: u64,
    /// The copy is no wider than this.
    pub max_width: u32,
    /// The copy is no taller than this.
    pub max_height: u32,
    /// What the picture is made of.
    pub color: MpvFrameColor,
}

/// The one answer to a [`MpvFrameRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpvFrameReply {
    /// Which request this answers.
    pub token: u64,
    /// `None` if there was no picture to be had, whatever the reason.
    pub frame: Option<MpvFrame>,
}

/// A small copy of a picture, in the shape in which it is shown.
#[derive(Clone, PartialEq, Eq)]
pub struct MpvFrame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Opaque sRGB in rows from the top, four bytes a pixel, without padding.
    pub rgba: Vec<u8>,
}

impl fmt::Debug for MpvFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// An original that libmpv still owns.
struct Original<'a> {
    width: usize,
    height: usize,
    stride: usize,
    /// Where red, green and blue are in the four bytes of a pixel.
    order: [usize; 3],
    bytes: &'a [u8],
}

/// Reduce the reply to `screenshot-raw`, or find nothing usable in it.
///
/// # Safety
///
/// `command` and every pointer reachable from it must obey libmpv's `mpv_node`
/// contract for the duration of this call.
pub(crate) unsafe fn reduce_reply(
    command: &RawMpvEventCommand,
    request: MpvFrameRequest,
) -> Option<MpvFrame> {
    // SAFETY: delegated to the caller.
    let original = unsafe { read(&command.result) }?;
    original.reduce(request)
}

/// # Safety
///
/// As for [`reduce_reply`]. The result borrows from the node.
unsafe fn read(node: &RawMpvNode) -> Option<Original<'_>> {
    if node.format != FORMAT_NODE_MAP {
        return None;
    }
    // SAFETY: the active union member follows `format`.
    let list = unsafe { node.value.list.as_ref() }?;
    let count = usize::try_from(list.count).ok()?;
    if list.keys.is_null() || list.values.is_null() {
        return None;
    }

    let (mut width, mut height, mut stride) = (None, None, None);
    let (mut order, mut bytes) = (None, None);
    for index in 0..count {
        // SAFETY: both arrays of a map hold `count` entries.
        let (key, value) =
            unsafe { (*list.keys.add(index), &*list.values.add(index)) };
        if key.is_null() {
            return None;
        }
        // SAFETY: the keys of a map are NUL-terminated strings.
        match unsafe { CStr::from_ptr(key) }.to_bytes() {
            b"w" => width = integer(value),
            b"h" => height = integer(value),
            // Negative for a picture that is stored from the bottom.
            b"stride" => stride = integer(value),
            b"format" if value.format == FORMAT_STRING => {
                // SAFETY: the active union member follows `format`.
                let name = unsafe { value.value.string };
                if name.is_null() {
                    return None;
                }
                // SAFETY: libmpv's strings are NUL-terminated.
                order = match unsafe { CStr::from_ptr(name) }.to_bytes() {
                    b"bgr0" | b"bgra" => Some([2, 1, 0]),
                    b"rgb0" | b"rgba" => Some([0, 1, 2]),
                    _ => None,
                };
            }
            b"data" if value.format == FORMAT_BYTE_ARRAY => {
                // SAFETY: the active union member follows `format`.
                let array = unsafe { value.value.bytes.as_ref() }?;
                if array.data.is_null() || array.size > MAX_FRAME_SOURCE_BYTES {
                    return None;
                }
                // SAFETY: a byte array holds `size` initialized bytes, which
                // live as long as the node.
                bytes = Some(unsafe {
                    std::slice::from_raw_parts(
                        array.data.cast::<u8>(),
                        array.size,
                    )
                });
            }
            _ => {}
        }
    }
    Original::new(width?, height?, stride?, order?, bytes?)
}

fn integer(node: &RawMpvNode) -> Option<usize> {
    if node.format != FORMAT_INT64 {
        return None;
    }
    // SAFETY: the active union member follows `format`.
    usize::try_from(unsafe { node.value.int64 }).ok()
}

impl<'a> Original<'a> {
    fn new(
        width: usize,
        height: usize,
        stride: usize,
        order: [usize; 3],
        bytes: &'a [u8],
    ) -> Option<Self> {
        let line = width.checked_mul(4)?;
        // The last line may come without its padding.
        let end = stride
            .checked_mul(height.checked_sub(1)?)?
            .checked_add(line)?;
        (width > 0 && stride >= line && bytes.len() >= end).then_some(Self {
            width,
            height,
            stride,
            order,
            bytes,
        })
    }

    /// Every pixel of the copy is the average of the area that it covers.
    fn reduce(&self, request: MpvFrameRequest) -> Option<MpvFrame> {
        let (width, height) = fit(
            (self.width, self.height),
            (request.max_width as usize, request.max_height as usize),
        )?;
        let (columns, across) = covers(self.width, width);
        let (rows, down) = covers(self.height, height);
        let share = 1.0 / f64::from(across * down);

        let mut rgba = Vec::with_capacity(width * height * 4);
        let mut line = vec![0_u32; self.width * 4];
        for row in &rows {
            line.fill(0);
            for (y, weight) in row.parts() {
                let from = &self.bytes[y * self.stride..][..line.len()];
                add(&mut line, from, weight);
            }
            for column in &columns {
                // At most 255 for each pixel of the original, of which there
                // are no more than a quarter of `MAX_FRAME_SOURCE_BYTES`.
                let mut sums = [0_u32; 4];
                for (x, weight) in column.parts() {
                    let pixel = &line[x * 4..][..4];
                    for (sum, value) in sums.iter_mut().zip(pixel) {
                        *sum += value * weight;
                    }
                }
                let average =
                    self.order.map(|at| (f64::from(sums[at]) * share) as f32);
                let [red, green, blue] = request.color.to_srgb(average);
                rgba.extend_from_slice(&[red, green, blue, u8::MAX]);
            }
        }
        Some(MpvFrame {
            width: u32::try_from(width).ok()?,
            height: u32::try_from(height).ok()?,
            rgba,
        })
    }
}

/// Most pictures are reduced by a whole number, and so need no weights.
fn add(line: &mut [u32], from: &[u8], weight: u32) {
    if weight == 1 {
        for (sum, value) in line.iter_mut().zip(from) {
            *sum += u32::from(*value);
        }
    } else {
        for (sum, value) in line.iter_mut().zip(from) {
            *sum += u32::from(*value) * weight;
        }
    }
}

/// The largest size of this shape within `max`, but never more than there is.
fn fit(
    (width, height): (usize, usize),
    (max_width, max_height): (usize, usize),
) -> Option<(usize, usize)> {
    if width == 0 || height == 0 || max_width == 0 || max_height == 0 {
        return None;
    }
    if width <= max_width && height <= max_height {
        return Some((width, height));
    }
    let scaled = |side: usize, to: usize, from: usize| {
        Some((side.checked_mul(to)?.checked_add(from / 2)? / from).max(1))
    };
    let wide =
        width.checked_mul(max_height)? >= height.checked_mul(max_width)?;
    Some(if wide {
        (max_width, scaled(height, max_width, width)?)
    } else {
        (scaled(width, max_height, height)?, max_height)
    })
}

/// What one pixel of the copy covers along one side of the original.
#[derive(Debug, Clone, Copy)]
struct Cover {
    /// Where it starts and ends, in steps.
    start: usize,
    end: usize,
    /// How many steps make a pixel of the original.
    step: usize,
    /// The first pixel of the original in it, and the first after it.
    first: usize,
    after: usize,
}

/// Every pixel of the copy, and how many steps each of them covers. In steps
/// all of them begin and end at whole numbers, whatever the sizes are.
fn covers(from: usize, to: usize) -> (Vec<Cover>, u32) {
    let common = common_divisor(from, to);
    let (length, step) = (from / common, to / common);
    let covers = (0..to)
        .map(|index| {
            let (start, end) = (index * length, (index + 1) * length);
            Cover {
                start,
                end,
                step,
                first: start / step,
                after: end.div_ceil(step),
            }
        })
        .collect();
    (covers, length as u32)
}

impl Cover {
    /// The pixels of the original in it, and how many steps of each.
    fn parts(self) -> impl Iterator<Item = (usize, u32)> {
        (self.first..self.after).map(move |index| {
            let start = self.start.max(index * self.step);
            let end = self.end.min((index + 1) * self.step);
            (index, (end - start) as u32)
        })
    }
}

fn common_divisor(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MpvNode, node::RawNodeArena};

    /// The reply to `screenshot-raw`, laid out as libmpv does.
    fn reply(
        [width, height, stride]: [i64; 3],
        format: &str,
        data: &[u8],
    ) -> Vec<(String, MpvNode)> {
        vec![
            ("w".into(), width.into()),
            ("h".into(), height.into()),
            ("stride".into(), stride.into()),
            ("format".into(), format.into()),
            ("data".into(), MpvNode::Bytes(data.to_vec())),
        ]
    }

    fn reduced(reply: MpvNode, max: (u32, u32)) -> Option<MpvFrame> {
        let mut arena = RawNodeArena::new(&reply).unwrap();
        // SAFETY: the arena owns every pointer reachable from its root.
        unsafe {
            let command = RawMpvEventCommand {
                result: *arena.root_mut(),
            };
            let request = MpvFrameRequest {
                token: 1,
                max_width: max.0,
                max_height: max.1,
                color: MpvFrameColor::Sdr,
            };
            reduce_reply(&command, request)
        }
    }

    #[test]
    fn a_copy_keeps_the_shape_of_the_picture() {
        let within = (960, 540);
        for (original, copy) in [
            ((3840, 2160), (960, 540)),
            ((3840, 1608), (960, 402)),
            ((1920, 800), (960, 400)),
            ((1440, 1080), (720, 540)),
            ((1916, 1076), (960, 539)),
            ((1280, 720), (960, 540)),
            ((480, 2000), (130, 540)),
            // A small one stays as it is.
            ((853, 480), (853, 480)),
            // Neither side is ever nothing.
            ((9000, 1), (960, 1)),
            ((1, 9000), (1, 540)),
        ] {
            assert_eq!(fit(original, within), Some(copy), "{original:?}");
        }
        assert_eq!(fit((0, 1080), within), None);
        assert_eq!(fit((1920, 1080), (0, 540)), None);
    }

    #[test]
    fn a_copy_averages_what_each_pixel_covers() {
        // Two of three pixels each, the middle one shared.
        let grey = |values: [u8; 3]| values.map(|value| [value; 4]).concat();
        let shown = |frame: MpvFrame| {
            let pixels = frame.rgba.chunks(4).map(|pixel| pixel[0]);
            (frame.width, frame.height, pixels.collect::<Vec<_>>())
        };
        let across = reply([3, 1, 12], "rgba", &grey([0, 90, 180]));
        let across = reduced(MpvNode::Map(across), (2, 1)).unwrap();
        assert_eq!(shown(across), (2, 1, vec![30, 150]));
        let down = reply([1, 3, 4], "rgba", &grey([0, 90, 180]));
        let down = reduced(MpvNode::Map(down), (1, 2)).unwrap();
        assert_eq!(shown(down), (1, 2, vec![30, 150]));
        // Halves go up, and all four pixels count.
        let four = [[0_u8; 4], [1; 4], [0; 4], [1; 4]].concat();
        let four = reply([2, 2, 8], "rgba", &four);
        let four = reduced(MpvNode::Map(four), (1, 1)).unwrap();
        assert_eq!(shown(four), (1, 1, vec![1]));
    }

    #[test]
    fn a_copy_is_opaque_rgba_without_padding() {
        // The fourth byte means nothing. The last line ends without padding.
        let lines = [
            [3_u8, 2, 1, 77, 6, 5, 4, 0, 99, 99, 99, 99].as_slice(),
            [9, 8, 7, 12, 12, 11, 10, 255].as_slice(),
        ]
        .concat();
        let expected = [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12];
        for format in ["bgr0", "bgra"] {
            let picture = reply([2, 2, 12], format, &lines);
            let frame = reduced(MpvNode::Map(picture), (960, 540)).unwrap();
            assert_eq!((frame.width, frame.height), (2, 2));
            assert_eq!(frame.rgba[..15], expected);
            assert_eq!(frame.rgba[15..], [255]);
        }
        let picture = reply([1, 1, 4], "rgba", &[1, 2, 3, 0]);
        let frame = reduced(MpvNode::Map(picture), (960, 540)).unwrap();
        assert_eq!(frame.rgba, [1, 2, 3, 255]);
        assert!(!format!("{frame:?}").contains("rgba"));
    }

    #[test]
    fn a_reply_that_makes_no_sense_holds_no_picture() {
        let good = || reply([2, 2, 8], "bgr0", &[0; 16]);
        let max = (960, 540);
        assert!(reduced(MpvNode::Map(good()), max).is_some());
        for (key, value) in [
            ("w", MpvNode::Int(-2)),
            ("w", MpvNode::Int(0)),
            ("w", MpvNode::Int(3)),
            ("w", MpvNode::Int(i64::MAX)),
            ("w", MpvNode::Double(2.0)),
            ("h", MpvNode::Int(0)),
            ("h", MpvNode::Int(3)),
            ("h", MpvNode::Int(i64::MAX)),
            // From the bottom to the top.
            ("stride", MpvNode::Int(-8)),
            ("stride", MpvNode::Int(4)),
            ("stride", MpvNode::Int(i64::MAX)),
            ("format", MpvNode::String("rgba64".into())),
            ("format", MpvNode::Int(1)),
            ("data", MpvNode::Bytes(vec![0; 15])),
            ("data", MpvNode::Bytes(Vec::new())),
            ("data", MpvNode::String("picture".into())),
        ] {
            let mut fields = good();
            let field = fields.iter_mut().find(|(name, _)| name == key);
            field.unwrap().1 = value.clone();
            let frame = reduced(MpvNode::Map(fields), max);
            assert_eq!(frame, None, "{key}: {value:?}");
        }
        for missing in 0..5 {
            let mut fields = good();
            fields.remove(missing);
            assert_eq!(reduced(MpvNode::Map(fields), max), None);
        }
        assert_eq!(reduced(MpvNode::Map(Vec::new()), max), None);
        assert_eq!(reduced(MpvNode::Null, max), None);
        assert_eq!(reduced(MpvNode::Array(vec![MpvNode::Null]), max), None);
    }

    /// Of all originals this one adds up to the most. Its sides are prime, so
    /// that every pixel is weighed.
    #[test]
    fn the_largest_white_picture_stays_white() {
        let (width, height) = (4093, 4099);
        let bytes = vec![255; width * height * 4];
        assert!(bytes.len() > MAX_FRAME_SOURCE_BYTES - 64);
        assert!(bytes.len() <= MAX_FRAME_SOURCE_BYTES);
        let original =
            Original::new(width, height, width * 4, [2, 1, 0], &bytes);
        let request = MpvFrameRequest {
            token: 1,
            max_width: 960,
            max_height: 540,
            color: MpvFrameColor::Sdr,
        };
        let frame = original.unwrap().reduce(request).unwrap();
        assert_eq!((frame.width, frame.height), (539, 540));
        assert!(frame.rgba.iter().all(|value| *value == 255));
    }
}

/// These films are the ones that conversions are tried on. Their upper two
/// thirds are two rows of eight patches in known colors.
#[cfg(all(test, feature = "linked"))]
mod linked_tests {
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::{
        MpvEvent, MpvFormat, MpvFunctionTable, MpvSessionConfig, MpvWorker,
        MpvWorkerConfig,
    };

    /// Decodes for nobody. Like the player's own output this one leaves the
    /// copy to mpv's core.
    fn mpv() -> MpvWorker {
        let quiet = [
            ("vo", "null"),
            ("ao", "null"),
            ("force-window", "no"),
            ("hwdec", "no"),
            ("idle", "yes"),
            ("pause", "yes"),
        ];
        let config = quiet.into_iter().fold(
            MpvSessionConfig::native_window(),
            |config, (name, value)| config.with_option(name, value),
        );
        let mpv = MpvWorker::spawn(
            MpvFunctionTable::linked(),
            config,
            MpvWorkerConfig::default(),
        )
        .unwrap();
        until(&mpv, |event| matches!(event, MpvEvent::Idle));
        settle(&mpv);
        mpv
    }

    /// What mpv still has to say does not belong to what comes next.
    fn settle(mpv: &MpvWorker) {
        while mpv.recv_event_timeout(Duration::from_millis(150)).is_ok() {}
    }

    fn open(mpv: &MpvWorker, film: &str) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ferrex-transcode/src/hardware/films")
            .join(film);
        assert!(path.is_file(), "{}", path.display());
        mpv.command_async(["loadfile", path.to_str().unwrap()])
            .unwrap();
        until(mpv, |event| matches!(event, MpvEvent::PlaybackRestart));
        settle(mpv);
    }

    /// Everything up to the event that is waited for.
    fn until(
        mpv: &MpvWorker,
        last: impl Fn(&MpvEvent) -> bool,
    ) -> Vec<MpvEvent> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut events = Vec::new();
        while !events.last().is_some_and(&last) {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = mpv.recv_event_timeout(left);
            events.push(event.expect("mpv never got there"));
        }
        events
    }

    /// Makes a copy, and makes sure that mpv says nothing else about it.
    fn copy(
        mpv: &MpvWorker,
        token: u64,
        color: MpvFrameColor,
    ) -> Option<MpvFrame> {
        mpv.capture_frame(MpvFrameRequest {
            token,
            max_width: 960,
            max_height: 540,
            color,
        })
        .unwrap();
        let mut events =
            until(mpv, |event| matches!(event, MpvEvent::Frame(_)));
        let Some(MpvEvent::Frame(reply)) = events.pop() else {
            unreachable!()
        };
        assert_eq!(reply.token, token);
        // Lines for the log come after everything else.
        let said = mpv.recv_event_timeout(Duration::from_millis(100));
        events.extend(said);
        assert!(events.is_empty(), "{events:?}");
        reply.frame
    }

    /// Compares the middle of the patches in one of the two rows.
    fn assert_row(
        frame: &MpvFrame,
        row: usize,
        within: u8,
        expected: [[u8; 3]; 8],
    ) {
        assert_eq!((frame.width, frame.height), (960, 540));
        assert_eq!(frame.rgba.len(), 960 * 540 * 4);
        let shown = std::array::from_fn(|column| {
            let at = ((90 + row * 180) * 960 + 60 + column * 120) * 4;
            assert_eq!(frame.rgba[at + 3], 255);
            std::array::from_fn(|channel| frame.rgba[at + channel])
        });
        let shown: [[u8; 3]; 8] = shown;
        let mut values = shown.iter().flatten().zip(expected.iter().flatten());
        assert!(
            values.all(|(shown, value)| shown.abs_diff(*value) <= within),
            "row {row} shows {shown:?}, not {expected:?}"
        );
    }

    #[test]
    fn mpv_hands_over_the_picture_it_shows() {
        let mut mpv = mpv();
        let nothing = copy(&mpv, 1, MpvFrameColor::Sdr);
        assert_eq!(nothing, None, "nothing plays yet");

        open(&mpv, "hd.mkv");
        let frame = copy(&mpv, 2, MpvFrameColor::Sdr).expect("a picture");
        let [low, high] = [0, 191];
        assert_row(
            &frame,
            0,
            4,
            [
                [high; 3],
                [high, high, low],
                [low, high, high],
                [low, high, low],
                [high, low, high],
                [high, low, low],
                [low, low, high],
                [64; 3],
            ],
        );
        assert_row(
            &frame,
            1,
            4,
            [
                [0; 3],
                [26; 3],
                [128; 3],
                [255; 3],
                [204, 153, 128],
                [102, 64, 51],
                [51, 102, 77],
                [77, 77, 153],
            ],
        );

        // This one takes 33 MB, twice what any other reply may.
        open(&mpv, "uhd.mkv");
        let frame = copy(&mpv, 3, MpvFrameColor::Hdr10).expect("a picture");
        // From half a candela to 1000. White is 203.
        let grey = [8, 43, 88, 136, 186, 231, 248, 251];
        assert_row(&frame, 0, 5, grey.map(|value| [value; 3]));
        // mpv rounds the signal to 8 bits. What that adds shows most where there
        // should be no light at all.
        let [low, high] = [0, 186];
        assert_row(
            &frame,
            1,
            26,
            [
                [high, low, low],
                [low, high, low],
                [low, low, high],
                [high, high, low],
                [low, high, high],
                [high, low, high],
                [231, 183, 161],
                [148, 107, 88],
            ],
        );
        // mpv converts everything else as it did before.
        for (name, before) in [
            ("sws-allow-zimg", "yes"),
            ("sws-fast", "no"),
            ("sws-scaler", "lanczos"),
        ] {
            let ask = mpv.get_property_async(name, MpvFormat::String).unwrap();
            let events = until(
                &mpv,
                |event| matches!(event, MpvEvent::AsyncReply(reply) if reply.id == ask),
            );
            let Some(MpvEvent::AsyncReply(reply)) = events.last() else {
                unreachable!()
            };
            assert_eq!(reply.result, Ok(Some(before.into())), "{name}");
        }
        mpv.shutdown().unwrap();
    }
}
