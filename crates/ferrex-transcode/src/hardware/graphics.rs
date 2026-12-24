//! Converting on a graphics device.
//!
//! A picture stays in the device's memory from the decoder to the encoder
//! where it can. Every step that a device or its driver lacks can be done
//! elsewhere, at the price of copying the picture there and back.
//!
//! One shortcut is left out on purpose. Handing a picture from VA-API to
//! Vulkan without a copy hangs AMD graphics, and on a desktop machine that
//! takes the whole screen down.

use super::{
    Pixels, Recipe, burn, colours, curve, devices::Device, rate, recolours,
    software, words,
};
use crate::{
    plan::{VideoCodec, VideoTarget},
    tools::Features,
};
use ferrex_model::playback::facts::{Chroma, Transfer, VideoTrack};
use serde::{Deserialize, Serialize};

/// How a graphics device is used, as its trial settled it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Graphics {
    pub device: Device,
    /// Uses the encoder that works without shaders. Newer Intel graphics have
    /// no other.
    #[serde(default)]
    pub low_power: bool,
    pub colours: Colours,
    /// Whether the device removes interlacing itself.
    pub deinterlaces: bool,
    /// Whether the device decodes AV1. FFmpeg decodes other codecs in memory
    /// by itself when the device cannot, but fails with this one.
    #[serde(default)]
    pub av1: bool,
}

/// What turns HDR into SDR, and Dolby Vision's own colours into any others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Colours {
    /// The filter for this kind of device.
    Device,
    /// OpenCL, in the same memory.
    OpenCl,
    /// Vulkan, on a picture that Vulkan decoded too.
    VulkanDecoded,
    /// Vulkan, on a copy.
    Vulkan,
    /// The processor, on a copy that the device has made smaller first.
    Processor,
}

impl Graphics {
    pub(super) fn makes(
        &self,
        features: &Features,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> bool {
        if !recolours(source, target) {
            return true;
        }
        self.colours_for(source) != Colours::Processor
            || software::makes(features, source, target)
    }

    /// The trials do this with HDR10 alone, and filters differ in what else
    /// they know.
    fn colours_for(&self, source: &VideoTrack) -> Colours {
        // Intel's own filter goes by metadata that not every film has.
        let complete =
            source.mastering.is_some() && !source.needs_dolby_vision();
        match (self.colours, &self.device) {
            (Colours::Vulkan | Colours::VulkanDecoded, _) => self.colours,
            _ if source.transfer == Transfer::Hlg => Colours::Processor,
            (Colours::Device, Device::Vaapi(_)) if !complete => {
                Colours::Processor
            }
            (colours, _) => colours,
        }
    }

    /// Whether the processor changes the colours of a film, though the device
    /// showed in its trial that it can.
    pub(super) fn hands_over(
        &self,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> bool {
        recolours(source, target) && self.colours_for(source) != self.colours
    }

    /// Seconds that each picture takes longer than one in a trial, whatever
    /// its size. Measured on Intel's UHD 630.
    pub(super) fn delay(&self, source: &VideoTrack) -> f64 {
        let dolby = source.needs_dolby_vision();
        if self.colours == Colours::OpenCl && dolby {
            0.014
        } else {
            0.0
        }
    }

    /// Threads of the processor that do for a film what the device cannot.
    pub(super) fn leaves(
        &self,
        features: &Features,
        source: &VideoTrack,
        work: Pixels,
    ) -> f64 {
        if is_unusual(source) {
            software::threads_to_read(work)
                + software::threads_to_filter(features, work)
        } else if self.decodes(source) {
            0.0
        } else {
            software::threads_to_read(work)
        }
    }

    fn decodes(&self, source: &VideoTrack) -> bool {
        source.codec != "av1" || self.av1
    }

    pub(super) fn recipe(
        &self,
        features: &Features,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> Recipe {
        let device = &self.device;
        let recolours = recolours(source, target);
        let vulkan = recolours
            && matches!(self.colours, Colours::Vulkan | Colours::VulkanDecoded);
        let mut input = device.open(vulkan);
        let last = memory_format(target.bit_depth);
        let size = burn::film_size(source, target);
        let mut steps = Vec::new();
        // The form of the picture in the device's memory, while it is there.
        let mut held = None;
        if is_unusual(source) || source.interlaced && !self.deinterlaces {
            // Everything but the encoder is the processor's.
            steps.push(software::filters(features, source, target));
        } else if recolours
            && self.colours == Colours::VulkanDecoded
            && source.codec != "av1"
        {
            input.extend(words(
                "-hwaccel vulkan -hwaccel_device vk -hwaccel_output_format vulkan",
            ));
            steps.push(libplacebo(Some(size), target));
            steps.push(format!("hwdownload,format={last}"));
        } else {
            if self.decodes(source) {
                input.extend(device.decode());
            }
            // A codec the device does not know is decoded in memory.
            steps.push(format!(
                "format=nv12|p010le|{},{}",
                device.frames(),
                device.upload()
            ));
            if source.interlaced {
                steps.push(device.deinterlace(features).into());
            }
            let between = if recolours { "p010le" } else { last };
            steps.push(device.scale(size, between));
            held = Some(match device {
                Device::Apple => memory_format(source.bit_depth),
                _ => between,
            });
            if recolours {
                let (filter, stays) = self.recolour(features, source, target);
                steps.push(filter);
                held = stays.then_some(last);
            }
        }
        let upload = format!("format={last},{}", device.upload());
        let last = if target.burn.is_some() {
            steps.extend(held.map(|held| format!("hwdownload,format={held}")));
            let planar = software::planar(target.bit_depth);
            steps.push(format!("format={planar}"));
            steps.extend(burn::room(source, target));
            Some(upload)
        } else {
            steps.extend(held.is_none().then_some(upload));
            None
        };
        steps.push("setsar=1".into());
        steps.extend(colours::labels(source, target));
        let mut output = device.encoder(target, self.low_power);
        output.extend(rate(target));
        output.extend(words("-g 600"));
        Recipe {
            input,
            filter: steps.join(","),
            last,
            output,
        }
    }

    /// Changes the colours of a picture of the final size in the device's
    /// memory, and says whether it stays there.
    fn recolour(
        &self,
        features: &Features,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> (String, bool) {
        let last = memory_format(target.bit_depth);
        let copied = |filter: String| {
            (format!("hwdownload,format=p010le,{filter}"), false)
        };
        let filter = match self.colours_for(source) {
            Colours::Processor => {
                return copied(software::recolour(features, source, target));
            }
            Colours::Vulkan | Colours::VulkanDecoded => {
                return copied(format!(
                    "{},hwdownload,format={last}",
                    libplacebo(None, target)
                ));
            }
            Colours::OpenCl => format!(
                "hwmap=derive_device=opencl:mode=read,\
                 tonemap_opencl=format={last}:{},\
                 hwmap=derive_device=vaapi:mode=write:reverse=1,format=vaapi",
                curve(target)
            ),
            Colours::Device => match &self.device {
                Device::Vaapi(_) => {
                    "tonemap_vaapi=format=nv12:p=bt709:t=bt709:m=bt709".into()
                }
                Device::Nvidia(_) => {
                    format!("tonemap_cuda=format={last}:{}", curve(target))
                }
                Device::Apple => {
                    format!(
                        "tonemap_videotoolbox=format={last}:{}",
                        curve(target)
                    )
                }
            },
        };
        (filter, true)
    }
}

/// Pictures that only the processor converts correctly everywhere. All of
/// them are rare and small.
fn is_unusual(source: &VideoTrack) -> bool {
    source.rotation != 0
        || source.chroma != Chroma::C420
        || source.bit_depth > 10
        || software::is_full_range(source)
}

fn memory_format(bit_depth: u8) -> &'static str {
    if bit_depth > 8 { "p010le" } else { "nv12" }
}

/// Leaves the picture in Vulkan's memory.
fn libplacebo(size: Option<(u32, u32)>, target: &VideoTarget) -> String {
    let size = size
        .map(|(width, height)| format!("w={width}:h={height}:"))
        .unwrap_or_default();
    let colours = if target.transfer == Transfer::Sdr {
        "tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709"
    } else {
        "colorspace=bt2020nc:color_primaries=bt2020:color_trc=smpte2084"
    };
    let format = memory_format(target.bit_depth);
    format!("libplacebo={size}{colours}:range=tv:format={format}")
}

impl Device {
    /// Opens the device as `gpu`. For Vulkan its own view of the same device
    /// is opened too, and is what filters use by default.
    fn open(&self, vulkan: bool) -> Vec<String> {
        let kind = self.kind();
        let mut open = vec!["-init_hw_device".to_owned()];
        open.push(match self {
            Self::Vaapi(node) => format!("vaapi=gpu:{}", node.display()),
            Self::Nvidia(number) => format!("{kind}=gpu:{number}"),
            Self::Apple => format!("{kind}=gpu"),
        });
        if vulkan {
            open.extend(words("-init_hw_device vulkan=vk@gpu"));
        }
        let default = if vulkan { "vk" } else { "gpu" };
        open.extend(["-filter_hw_device".into(), default.into()]);
        open
    }

    /// FFmpeg's name for this kind of device.
    fn kind(&self) -> &'static str {
        match self {
            Self::Vaapi(_) => "vaapi",
            Self::Nvidia(_) => "cuda",
            Self::Apple => "videotoolbox",
        }
    }

    /// FFmpeg's name for a picture in this device's memory.
    fn frames(&self) -> &'static str {
        match self {
            Self::Apple => "videotoolbox_vld",
            other => other.kind(),
        }
    }

    fn decode(&self) -> Vec<String> {
        ["-hwaccel", self.kind(), "-hwaccel_device", "gpu"]
            .into_iter()
            .chain(["-hwaccel_output_format", self.frames()])
            .map(String::from)
            .collect()
    }

    /// Does nothing to a picture that is in the device's memory already.
    fn upload(&self) -> String {
        format!("hwupload=derive_device={}", self.kind())
    }

    fn scale(&self, (width, height): (u32, u32), format: &str) -> String {
        match self {
            Self::Vaapi(_) => {
                format!("scale_vaapi=w={width}:h={height}:format={format}")
            }
            Self::Nvidia(_) => format!(
                "scale_cuda=w={width}:h={height}:format={format}:\
                 interp_algo=bicubic"
            ),
            // Its encoder takes either depth.
            Self::Apple => format!("scale_vt=w={width}:h={height}"),
        }
    }

    fn deinterlace(&self, features: &Features) -> &'static str {
        match self {
            Self::Vaapi(_) => "deinterlace_vaapi",
            Self::Nvidia(_) if features.has("bwdif_cuda") => {
                "bwdif_cuda=mode=send_frame:deint=all"
            }
            Self::Nvidia(_) => "yadif_cuda=mode=send_frame:deint=all",
            Self::Apple => "yadif_videotoolbox=mode=send_frame:deint=all",
        }
    }

    fn encoder(&self, target: &VideoTarget, low_power: bool) -> Vec<String> {
        let hevc = target.codec == VideoCodec::Hevc;
        let (codec, profile) = match (hevc, target.bit_depth) {
            (false, _) => ("h264", "high"),
            (true, 8) => ("hevc", "main"),
            (true, _) => ("hevc", "main10"),
        };
        let kind = match self {
            Self::Nvidia(_) => "nvenc",
            other => other.kind(),
        };
        let mut output = vec!["-c:v".into(), format!("{codec}_{kind}")];
        output.extend(["-profile:v".into(), profile.into()]);
        if *self != Self::Apple {
            output.extend(["-level".into(), target.level().to_string()]);
        }
        output.extend(words(match self {
            Self::Vaapi(_) => "-rc_mode VBR",
            Self::Nvidia(_) => {
                "-preset p4 -tune hq -rc vbr -spatial-aq 1 -forced-idr 1"
            }
            // Never falls back to the processor in silence.
            Self::Apple => "-allow_sw 0 -realtime 0",
        }));
        if low_power {
            output.extend(words("-low_power 1"));
        }
        if hevc {
            output.extend(words("-tag:v hvc1"));
        }
        output
    }
}
