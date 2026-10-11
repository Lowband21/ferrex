//! Device-local static backgrounds. Numerical work and filesystem I/O stay off
//! the application thread; handles share their decoded bytes with the worker.
pub mod store;
pub mod view;
pub mod worker;

use ferrex_design::background::{
    self as kernel, MaterialRecipe, TransportedSource,
};
use iced::widget::image::Handle;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

pub fn default_store_path() -> Option<std::path::PathBuf> {
    dirs::data_local_dir().map(|path| path.join("ferrex/background/v1"))
}

pub const DEFAULT_SEED: u32 = 104729;
pub const CPU_LIMIT: usize = 96 * 1024 * 1024;
const NORMAL: &[u8] = include_bytes!("default/normal.png");
const REDUCED: &[u8] = include_bytes!("default/reduced.png");
pub const DEFAULT_MANIFEST: &str = include_str!("default/manifest.json");
// Includes frozen source/tables, encoded defaults and a metadata allowance.
// The pinned upload worker serializes one image and waits for submission.
// Reserve that image plus its4MiB staging belt.
const UPLOAD_STAGING_ALLOWANCE: usize = kernel::RGBA_BYTES + 4 * 1024 * 1024;
// The initial encoded normal image may be decoded by the renderer before
// off-UI restore supplies counted RGBA handles. Keep that transient counted.
// Frozen RGB PNG:4.5MiB RGB +6MiB RGBA conversion +0.5MiB codec scratch.
const DEFAULT_RENDERER_DECODE_ALLOWANCE: usize = 11 * 1024 * 1024;
const SHARED_BYTES: usize = DEFAULT_RENDERER_DECODE_ALLOWANCE
    + UPLOAD_STAGING_ALLOWANCE
    + kernel::RGBA_BYTES
    + 288772
    + NORMAL.len()
    + REDUCED.len()
    + 65536;

#[derive(Debug, Clone)]
pub struct Budget(Arc<Counters>);
#[derive(Debug)]
struct Counters {
    live: AtomicUsize,
    peak: AtomicUsize,
}
#[derive(Debug)]
pub struct Lease {
    budget: Budget,
    bytes: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self(Arc::new(Counters {
            live: AtomicUsize::new(SHARED_BYTES),
            peak: AtomicUsize::new(SHARED_BYTES),
        }))
    }
}
impl Budget {
    pub fn reserve(&self, bytes: usize) -> Result<Lease, String> {
        let live = self
            .0
            .live
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                v.checked_add(bytes).filter(|n| *n <= CPU_LIMIT)
            })
            .map_err(|_| {
                "Background memory budget is busy. Try again.".to_string()
            })?
            + bytes;
        self.0.peak.fetch_max(live, Ordering::Relaxed);
        Ok(Lease {
            budget: self.clone(),
            bytes,
        })
    }
    pub fn live(&self) -> usize {
        self.0.live.load(Ordering::Acquire)
    }
    pub fn peak(&self) -> usize {
        self.0.peak.load(Ordering::Acquire)
    }
}
impl Lease {
    fn split_off(&mut self, bytes: usize) -> Self {
        assert!(bytes <= self.bytes);
        self.bytes -= bytes;
        Self {
            budget: self.budget.clone(),
            bytes,
        }
    }
    pub fn shrink(&mut self, bytes: usize) {
        assert!(bytes <= self.bytes);
        self.budget
            .0
            .live
            .fetch_sub(self.bytes - bytes, Ordering::AcqRel);
        self.bytes = bytes;
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.budget.0.live.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

#[derive(Debug)]
pub struct Source {
    pub pixels: TransportedSource,
    pub(crate) _lease: Lease,
}

#[derive(Clone)]
pub struct Pair {
    pub normal: Handle,
    pub reduced: Handle,
    pub material: MaterialRecipe,
    pub normal_sha256: String,
    pub reduced_sha256: String,
}
impl std::fmt::Debug for Pair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pair")
            .field("material", &self.material)
            .field("normal_sha256", &self.normal_sha256)
            .field("reduced_sha256", &self.reduced_sha256)
            .finish()
    }
}
impl Pair {
    pub fn default_encoded() -> Arc<Self> {
        static PAIR: OnceLock<Arc<Pair>> = OnceLock::new();
        PAIR.get_or_init(|| Arc::new(Pair {
            normal: Handle::from_bytes(NORMAL), reduced: Handle::from_bytes(REDUCED),
            material: MaterialRecipe::new(0),
            normal_sha256: "acae977e1b5f6874689c058af5be6b2106834d1cea209aef14c3e04abe267982".into(),
            reduced_sha256: "ddb55483c9e4995f808c7207c4fbc455e48a2f7788a79e129feb6558381b1d91".into(),
        })).clone()
    }
    pub(crate) fn from_pixels(
        normal: Vec<u8>,
        reduced: Vec<u8>,
        material: MaterialRecipe,
        lease: Lease,
    ) -> Result<Arc<Self>, String> {
        for bytes in [&normal, &reduced] {
            if bytes.len() != kernel::RGBA_BYTES
                || bytes.chunks_exact(4).any(|p| p[3] != 255)
            {
                return Err("Invalid background pixels".into());
            }
        }
        let normal_sha256 = kernel::sha256(&normal);
        let reduced_sha256 = kernel::sha256(&reduced);
        struct Pixels {
            bytes: Vec<u8>,
            _lease: Arc<Lease>,
        }
        impl AsRef<[u8]> for Pixels {
            fn as_ref(&self) -> &[u8] {
                &self.bytes
            }
        }
        let mut lease = lease;
        let reduced_lease = Arc::new(lease.split_off(kernel::RGBA_BYTES));
        let normal_lease = Arc::new(lease);
        // The lease travels with Bytes, including Iced's pending upload/cache
        // clones, rather than ending when the controller drops its Pair.
        let normal =
            iced::advanced::graphics::core::Bytes::from_owner(Pixels {
                bytes: normal,
                _lease: normal_lease,
            });
        let reduced =
            iced::advanced::graphics::core::Bytes::from_owner(Pixels {
                bytes: reduced,
                _lease: reduced_lease,
            });
        Ok(Arc::new(Self {
            normal: Handle::from_rgba(
                kernel::WIDTH as u32,
                kernel::HEIGHT as u32,
                normal,
            ),
            reduced: Handle::from_rgba(
                kernel::WIDTH as u32,
                kernel::HEIGHT as u32,
                reduced,
            ),
            material,
            normal_sha256,
            reduced_sha256,
        }))
    }
    pub(crate) fn decode_default(budget: &Budget) -> Result<Arc<Self>, String> {
        let lease = budget.reserve(3 * kernel::RGBA_BYTES + 2 * 1024 * 1024)?;
        let decode = |encoded: &[u8]| -> Result<Vec<u8>, String> {
            let png = image::load_from_memory_with_format(
                encoded,
                image::ImageFormat::Png,
            )
            .map_err(|e| e.to_string())?;
            if png.width() != kernel::WIDTH as u32
                || png.height() != kernel::HEIGHT as u32
            {
                return Err("Invalid default dimensions".into());
            }
            Ok(png.into_rgba8().into_raw())
        };
        let normal = decode(NORMAL)?;
        let reduced = decode(REDUCED)?;
        let mut lease = lease;
        lease.shrink(2 * kernel::RGBA_BYTES);
        let pair =
            Self::from_pixels(normal, reduced, MaterialRecipe::new(0), lease)?;
        let expected = Self::default_encoded();
        if pair.normal_sha256 != expected.normal_sha256
            || pair.reduced_sha256 != expected.reduced_sha256
        {
            return Err("Default background digest mismatch".into());
        }
        Ok(pair)
    }
    pub(crate) fn bytes(handle: &Handle) -> Result<&[u8], String> {
        match handle {
            Handle::Rgba { pixels, .. } => Ok(pixels.as_ref()),
            _ => Err("Background is not decoded yet".into()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
