//! Compressed output for platforms with a system decoder and its own clock.
//!
//! Each sink belongs to one libmpv core. Callbacks can overlap and run on
//! different threads. Copy retained data into bounded queues and never call
//! back into mpv here. The library joins those threads during termination.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    slice,
    sync::Arc,
};

/// A selected elementary stream.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Stream {
    /// Compressed picture access units.
    Video,
    /// Compressed sound access units.
    Audio,
}
impl Stream {
    fn parse(tag: c_int) -> Option<Self> {
        Some(match tag {
            1 => Self::Video,
            2 => Self::Audio,
            _ => return None,
        })
    }
}

/// Origin and disposition of player state changes.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Event {
    /// Discard queued packets before a seek or discontinuity.
    Reset,
    /// Start or resume the hardware clock.
    Play,
    /// Hold the clock and retain queued data.
    Pause,
    /// The final packet for this stream has been handed off.
    Eof,
    /// The selected track has been removed.
    Stop,
    /// The native filter or output could not continue.
    Error,
}

/// HDR mastering data in the integer units used for HEVC static metadata.
/// Absent container fields are zero. In-band SEI is retained in the stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Mastering {
    /// Red, green and blue xy pairs in steps of 1/50000.
    pub rgb: [[u32; 2]; 3],
    /// White point xy in the same units.
    pub white: [u32; 2],
    /// Minimum and maximum luminance in 1/10000 cd/m².
    pub luminance: [u32; 2],
    /// Maximum content light level and maximum frame average, in cd/m².
    pub light: [u32; 2],
}

/// Container and codec metadata before the first packet.
#[derive(Debug, Clone, Copy)]
pub struct Format<'a> {
    /// FFmpeg codec descriptor name.
    pub codec: &'a str,
    /// Container extradata, including AudioSpecificConfig or hvcC if present.
    pub extra: &'a [u8],
    /// Coded picture dimensions.
    pub size: (u32, u32),
    /// Nominal video rate when known.
    pub fps: f64,
    /// Audio sample rate in Hz.
    pub rate: u32,
    /// Source channel count.
    pub channels: u32,
    /// ISO colour primaries.
    pub primaries: i32,
    /// ISO transfer characteristics.
    pub transfer: i32,
    /// ISO matrix coefficients.
    pub matrix: i32,
    /// Dolby Vision profile and level. Zero denotes absent metadata.
    pub vision: (u8, u8),
    /// Full-range video coding, as opposed to limited range.
    pub full_range: bool,
    /// Optional static metadata from the selected video track.
    pub mastering: Mastering,
}

/// Data supplied in decode order, with seconds on the media timeline.
#[derive(Debug, Clone, Copy)]
pub struct Packet<'a> {
    /// Complete compressed access unit. AVC and HEVC use Annex B.
    pub data: &'a [u8],
    /// Presentation timestamp.
    pub pts: Option<f64>,
    /// Decode timestamp.
    pub dts: Option<f64>,
    /// Duration in seconds if known.
    pub duration: Option<f64>,
    /// Random access point.
    pub key: bool,
}

/// Active subtitle rectangle in the 1920 by 1080 overlay plane.
#[derive(Debug, Clone, Copy)]
pub struct Overlay<'a> {
    /// Left and top position in pixels.
    pub origin: (u32, u32),
    /// Extent in pixels.
    pub size: (u32, u32),
    stride: usize,
    bytes: &'a [u8],
}
impl Overlay<'_> {
    /// Premultiplied BGRA scanlines without the renderer's row padding.
    pub fn rows(&self) -> impl Iterator<Item = &[u8]> {
        self.bytes
            .chunks(self.stride)
            .map(|row| &row[..self.size.0 as usize * 4])
    }
}

/// A receiver of compressed media and synchronized subtitle images.
/// Returning false from either input function fails the selected stream.
pub trait PacketSink: Send + Sync + 'static {
    /// Select or replace a track.
    fn configure(&self, stream: Stream, format: Format<'_>) -> bool;
    /// Queue a compressed access unit.
    fn submit(&self, stream: Stream, packet: Packet<'_>) -> bool;
    /// Respond to a discontinuity, playback control, end, or error.
    fn event(&self, stream: Stream, event: Event);
    /// Hardware playback position, in absolute media seconds.
    fn clock(&self) -> Option<f64>;
    /// Replace the visible subtitle image, or clear it.
    fn overlay(&self, image: Option<Overlay<'_>>);
}

#[derive(Clone)]
pub(crate) struct Destination(pub Arc<dyn PacketSink>);
impl fmt::Debug for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PacketSink")
    }
}
impl PartialEq for Destination {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Destination {}

#[repr(C)]
struct Description {
    codec: *const c_char,
    extra: *const u8,
    extra_size: c_int,
    width: c_int,
    height: c_int,
    rate: c_int,
    channels: c_int,
    transfer: c_int,
    primaries: c_int,
    matrix: c_int,
    dv_profile: c_int,
    dv_level: c_int,
    fps: f64,
    full_range: c_int,
    mastering: Mastering,
}

#[repr(C)]
pub(crate) struct Callbacks {
    context: *const c_void,
    configure:
        unsafe extern "C" fn(*const c_void, c_int, *const Description) -> c_int,
    submit: unsafe extern "C" fn(
        *const c_void,
        c_int,
        *const u8,
        c_int,
        f64,
        f64,
        f64,
        c_int,
    ) -> c_int,
    event: unsafe extern "C" fn(*const c_void, c_int, c_int),
    clock: unsafe extern "C" fn(*const c_void) -> f64,
    overlay: unsafe extern "C" fn(
        *const c_void,
        *const u8,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
    ),
    format_size: usize,
}
pub(crate) type Register =
    unsafe extern "C" fn(*mut c_void, usize, *const Callbacks) -> c_int;

#[cfg(ferrex_packet_abi)]
unsafe extern "C" {
    pub(crate) fn mpv_set_packet_sink(
        handle: *mut c_void,
        size: usize,
        api: *const Callbacks,
    ) -> c_int;
}

pub(crate) struct Registration {
    _context: Box<Destination>,
    _callbacks: Box<Callbacks>,
}
impl Registration {
    /// The register function and handle must belong to the same libmpv.
    /// Keep this registration alive until the handle has been destroyed.
    pub(crate) unsafe fn attach(
        handle: *mut c_void,
        register: Register,
        sink: Destination,
    ) -> Result<Self, c_int> {
        let context = Box::new(sink);
        let callbacks = Box::new(Callbacks {
            context: std::ptr::from_ref(context.as_ref()).cast(),
            configure,
            submit,
            event,
            clock,
            overlay,
            format_size: size_of::<Description>(),
        });
        // SAFETY: ABI fields match packet.h. Both boxes have stable addresses
        // and move into the handle's owner on success. Failure borrows neither.
        let code = unsafe {
            register(handle, size_of::<Callbacks>(), callbacks.as_ref())
        };
        if code != 0 {
            return Err(code);
        }
        Ok(Self {
            _context: context,
            _callbacks: callbacks,
        })
    }
}

// SAFETY contract shared by all five trampolines: context is the immutable
// Destination box in the current handle, and libmpv keeps its parameters
// valid until the synchronous callback returns. Never unwind into C.
unsafe fn invoke<R>(
    ctx: *const c_void,
    f: impl FnOnce(&dyn PacketSink) -> Option<R>,
) -> Option<R> {
    if ctx.is_null() {
        return None;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Registration has outlived the call, as required above.
        let slot = unsafe { &*ctx.cast::<Destination>() };
        f(slot.0.as_ref())
    }))
    .ok()
    .flatten()
}

unsafe extern "C" fn configure(
    ctx: *const c_void,
    stream: c_int,
    desc: *const Description,
) -> c_int {
    // SAFETY: packet.c supplies one format and its borrowed string/bytes.
    unsafe {
        invoke(ctx, |s| {
            let d = desc.as_ref()?;
            if d.codec.is_null()
                || !(0..=4 * 1024 * 1024).contains(&d.extra_size)
            {
                return None;
            }
            let extra = if d.extra_size == 0 {
                &[]
            } else if d.extra.is_null() {
                return None;
            } else {
                slice::from_raw_parts(d.extra, d.extra_size as usize)
            };
            let format = Format {
                codec: CStr::from_ptr(d.codec).to_str().ok()?,
                extra,
                size: (d.width.try_into().ok()?, d.height.try_into().ok()?),
                fps: d.fps,
                rate: d.rate.try_into().ok()?,
                channels: d.channels.try_into().ok()?,
                primaries: d.primaries,
                transfer: d.transfer,
                matrix: d.matrix,
                full_range: d.full_range != 0,
                mastering: d.mastering,
                vision: (
                    d.dv_profile.try_into().ok()?,
                    d.dv_level.try_into().ok()?,
                ),
            };
            s.configure(Stream::parse(stream)?, format).then_some(0)
        })
    }
    .unwrap_or(-1)
}

unsafe extern "C" fn submit(
    ctx: *const c_void,
    stream: c_int,
    data: *const u8,
    len: c_int,
    pts: f64,
    dts: f64,
    duration: f64,
    key: c_int,
) -> c_int {
    if data.is_null() || !(1..=32 * 1024 * 1024).contains(&len) {
        return -1;
    }
    // SAFETY: packet.c provides len live bytes for this call.
    unsafe {
        invoke(ctx, |s| {
            let packet = Packet {
                data: slice::from_raw_parts(data, len as usize),
                pts: pts.is_finite().then_some(pts),
                dts: dts.is_finite().then_some(dts),
                duration: (duration.is_finite() && duration > 0.)
                    .then_some(duration),
                key: key != 0,
            };
            s.submit(Stream::parse(stream)?, packet).then_some(0)
        })
    }
    .unwrap_or(-1)
}

unsafe extern "C" fn event(ctx: *const c_void, stream: c_int, event: c_int) {
    // SAFETY: only a borrowed context crosses this call.
    unsafe {
        invoke(ctx, |s| {
            let e = match event {
                1 => Event::Reset,
                2 => Event::Play,
                3 => Event::Pause,
                4 => Event::Eof,
                5 => Event::Stop,
                6 => Event::Error,
                _ => return None,
            };
            s.event(Stream::parse(stream)?, e);
            Some(())
        })
    };
}

unsafe extern "C" fn clock(ctx: *const c_void) -> f64 {
    // SAFETY: only a borrowed context crosses this call.
    unsafe { invoke(ctx, |s| s.clock()) }
        .filter(|n| n.is_finite())
        .unwrap_or(f64::NAN)
}

unsafe extern "C" fn overlay(
    ctx: *const c_void,
    data: *const u8,
    stride: c_int,
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
) {
    // SAFETY: packet.c provides a pointer to the first pixel of a rectangle
    // in the live BGRA image. The last row ends at its final active pixel.
    unsafe {
        invoke(ctx, |s| {
            let image = if data.is_null() {
                None
            } else {
                if !(1..=1920).contains(&w)
                    || !(1..=1080).contains(&h)
                    || !(0..=1920 - w).contains(&x)
                    || !(0..=1080 - h).contains(&y)
                    || !(4 * w..=65536).contains(&stride)
                {
                    return None;
                }
                let size = ((h - 1) * stride + 4 * w) as usize;
                Some(Overlay {
                    origin: (x as u32, y as u32),
                    size: (w as u32, h as u32),
                    stride: stride as usize,
                    bytes: slice::from_raw_parts(data, size),
                })
            };
            s.overlay(image);
            Some(())
        })
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Screen(Mutex<Vec<Vec<u8>>>);

    impl PacketSink for Screen {
        fn configure(&self, _: Stream, _: Format<'_>) -> bool {
            false
        }
        fn submit(&self, stream: Stream, packet: Packet<'_>) -> bool {
            stream == Stream::Audio
                && packet.pts.is_none()
                && packet.duration.is_none()
                && packet.dts == Some(2.)
                && packet.data == [11, 12]
        }
        fn event(&self, _: Stream, _: Event) {}
        fn clock(&self) -> Option<f64> {
            Some(f64::INFINITY)
        }
        fn overlay(&self, image: Option<Overlay<'_>>) {
            let mut pixels = self.0.lock().unwrap();
            pixels.clear();
            if let Some(image) = image {
                pixels.extend(image.rows().map(|row| row.to_vec()));
            }
        }
    }

    #[test]
    fn rejects_unknown_streams_empty_payloads_and_bad_times() {
        let dest = Destination(Arc::new(Screen::default()));
        let ctx = std::ptr::from_ref(&dest).cast();
        let bytes = [11, 12];
        let send = |stream, len| {
            // SAFETY: Both inputs live through the call, len is at most two.
            unsafe {
                submit(ctx, stream, bytes.as_ptr(), len, f64::NAN, 2., -0.1, 1)
            }
        };
        assert_eq!(send(2, 2), 0);
        assert_eq!(send(1, 2), -1);
        assert_eq!(send(3, 2), -1);
        assert_eq!(send(2, -1), -1);
        assert_eq!(send(2, 0), -1);
        // SAFETY: Both callbacks borrow dest for the duration of the call.
        unsafe {
            assert!(clock(ctx).is_nan());
            assert_eq!(configure(ctx, 1, std::ptr::null()), -1);
        }
    }

    #[test]
    fn subtitle_rows_exclude_padding_and_cannot_escape_the_plane() {
        let screen = Arc::new(Screen::default());
        let dest = Destination(screen.clone());
        let ctx = std::ptr::from_ref(&dest).cast();
        let pixels = [1, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8];
        // SAFETY: Each valid rectangle fits in pixels. The last scanline
        // deliberately has no trailing padding.
        unsafe {
            overlay(ctx, pixels.as_ptr(), 8, 1919, 1078, 1, 2);
            overlay(ctx, pixels.as_ptr(), 8, 1919, 1079, 1, 2);
            overlay(ctx, pixels.as_ptr(), 2, 0, 0, 1, 2);
            assert_eq!(
                *screen.0.lock().unwrap(),
                [vec![1, 2, 3, 4], vec![5, 6, 7, 8]]
            );
            overlay(ctx, std::ptr::null(), 0, 0, 0, 0, 0);
        }
        assert!(screen.0.lock().unwrap().is_empty());
    }
}
