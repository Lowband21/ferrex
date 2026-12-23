//! The ways this machine can convert a picture.

mod software;

use crate::plan::{Converter, VideoTarget, inside};
use ferrex_model::playback::facts::VideoTrack;
use serde::{Deserialize, Serialize};

/// One way of converting a picture, on one device.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// The processor, with x264 and x265.
    Software,
}

/// The routes that work on this machine, the best first.
#[derive(Debug, Clone, Default)]
pub struct Routes {
    routes: Vec<Route>,
    /// Processor threads.
    threads: usize,
}

/// Sizes to settle for when a machine is too slow for what is wanted.
const SMALLER: [(u32, u32); 3] = [(1920, 1080), (1280, 720), (854, 480)];

impl Routes {
    pub fn new(routes: Vec<Route>) -> Self {
        let threads = std::thread::available_parallelism();
        Self {
            routes,
            threads: threads.map_or(1, usize::from),
        }
    }

    /// The best route that can make `target` from `source`.
    pub fn choose(
        &self,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> Option<Route> {
        let mut routes = self.routes.iter();
        routes.find(|route| route.makes(source, target)).cloned()
    }

    fn keeps_up(&self, source: &VideoTrack, target: &VideoTarget) -> bool {
        match self.choose(source, target) {
            Some(Route::Software) => {
                software::threads(source, target) <= self.threads as f64
            }
            None => false,
        }
    }
}

impl Converter for Routes {
    fn convert(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        if self.keeps_up(source, wanted) {
            return Some(wanted.clone());
        }
        SMALLER
            .into_iter()
            .map(|size| wanted.shrunk(inside(wanted.size(), size)))
            .find(|target| self.keeps_up(source, target))
    }
}

/// FFmpeg's arguments for converting a picture.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Recipe {
    /// Before the input: how to decode it.
    pub input: Vec<String>,
    pub filter: String,
    /// The encoder and its settings.
    pub output: Vec<String>,
}

impl Route {
    fn makes(&self, source: &VideoTrack, target: &VideoTarget) -> bool {
        match self {
            // Dolby Vision's own colours need a graphics device.
            Self::Software => {
                !source.needs_dolby_vision() && target.burn.is_none()
            }
        }
    }

    pub(crate) fn recipe(
        &self,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> Recipe {
        match self {
            Self::Software => software::recipe(source, target),
        }
    }
}

/// Arguments from words, for the parts that never change.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split_whitespace().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::VideoCodec;
    use ferrex_model::playback::facts::Transfer;

    #[test]
    fn a_slow_machine_settles_for_a_smaller_picture() {
        let film = |codec: &str, width: u32, transfer: &str| -> VideoTrack {
            serde_json::from_value(serde_json::json!({
                "index": 0, "codec": codec, "width": width, "height": width * 9 / 16,
                "bit_depth": 10, "chroma": "4:2:0", "pixel_format": "yuv420p10le",
                "transfer": transfer, "frame_rate": [24000, 1001],
            }))
            .unwrap()
        };
        let wanted = |width: u32| VideoTarget {
            codec: VideoCodec::H264,
            width,
            height: width * 9 / 16,
            transfer: Transfer::Sdr,
            bit_depth: 8,
            frame_rate: None,
            bit_rate: 12_000_000,
            burn: None,
        };
        let height = |threads, film: &VideoTrack, width| {
            let routes = Routes {
                routes: vec![Route::Software],
                threads,
            };
            routes.convert(film, &wanted(width)).map(|one| one.height)
        };
        let hd = film("hevc", 1920, "sdr");
        assert_eq!(height(8, &hd, 1920), Some(1080));
        assert_eq!(height(3, &hd, 1920), Some(720));
        let uhd = film("hevc", 3840, "pq");
        assert_eq!(height(32, &uhd, 1920), Some(1080));
        assert_eq!(height(12, &uhd, 1920), Some(720));
        assert_eq!(height(2, &uhd, 1920), None);
    }
}
