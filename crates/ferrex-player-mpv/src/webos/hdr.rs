//! Declarations for LG's two HDR inputs. Leave compressed pictures and
//! in-band metadata alone except for dual-layer HEVC profile 7.
use super::Error;
use crate::packet::{Format, Mastering};
use dolby_vision::rpu::{ConversionMode, dovi_rpu::DoviRpu};
use serde_json::{Value, json};
use std::ffi::CString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Signal {
    Standard,
    Vision(u8),
    Transfer {
        code: i32,
        primaries: i32,
        matrix: i32,
        full: bool,
        mastering: Mastering,
    },
}

impl Signal {
    pub fn from(f: Format<'_>) -> Result<Self, Error> {
        Ok(match f.vision.0 {
            5 | 7 | 8 if f.codec == "hevc" => Self::Vision(f.vision.0),
            0 if matches!(f.transfer, 16 | 18) => Self::Transfer {
                code: f.transfer,
                primaries: f.primaries,
                matrix: f.matrix,
                full: f.full_range,
                mastering: f.mastering,
            },
            0 => Self::Standard,
            _ => return Err(Error::Format),
        })
    }

    pub fn with_headers(self, data: &[u8]) -> Self {
        let (known, mastering) = match self {
            Self::Vision(_) => return self,
            Self::Standard => (None, Mastering::default()),
            Self::Transfer {
                code,
                primaries,
                matrix,
                full,
                mastering,
            } => (Some((primaries, code, matrix, full)), mastering),
        };
        let headers = super::sequence::Headers::inspect(data, mastering);
        let Some((primaries, code @ (16 | 18), matrix, full)) =
            known.or(headers.color)
        else {
            return self;
        };
        let (p, _, m, _) = headers.color.unwrap_or((2, code, 2, full));
        Self::Transfer {
            code,
            full,
            primaries: if matches!(primaries, 0 | 2) {
                p
            } else {
                primaries
            },
            matrix: if matrix == 2 { m } else { matrix },
            mastering: headers.mastering,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "SDR",
            Self::Transfer { code: 16, .. } => "HDR10",
            Self::Transfer { .. } => "HLG",
            Self::Vision(5) => "DV5",
            Self::Vision(_) => "DV8",
        }
    }

    pub fn declare(self, contents: &mut Value) {
        if let Self::Vision(input) = self {
            contents["DolbyHdrInfo"] = json!({
                "profileId": if input == 7 { 8 } else { input },
                "trackType": "single",
                "encryptionType": "clear",
            });
        }
    }

    pub fn metadata(self) -> Option<CString> {
        let Self::Transfer {
            code,
            primaries,
            matrix,
            full,
            mastering: m,
        } = self
        else {
            return None;
        };
        let mut sei = json!({});
        if m.rgb.iter().all(|p| *p != [0, 0]) && m.white != [0, 0] {
            for (n, [x, y]) in m.rgb.iter().enumerate() {
                sei[format!("displayPrimariesX{n}")] = json!(x);
                sei[format!("displayPrimariesY{n}")] = json!(y);
            }
            sei["whitePointX"] = json!(m.white[0]);
            sei["whitePointY"] = json!(m.white[1]);
        }
        if m.luminance[1] > m.luminance[0] {
            sei["minDisplayMasteringLuminance"] = json!(m.luminance[0]);
            sei["maxDisplayMasteringLuminance"] = json!(m.luminance[1]);
        }
        if m.light[0] > 0 {
            sei["maxContentLightLevel"] = json!(m.light[0]);
        }
        if m.light[1] > 0 {
            sei["maxPicAverageLightLevel"] = json!(m.light[1]);
        }
        let message = json!({
            "hdrType": if code == 16 { "HDR10" } else { "HLG" },
            "vui": {
                "transferCharacteristics": code,
                "colorPrimaries": primaries,
                "matrixCoeffs": matrix,
                "videoFullRangeFlag": full,
            },
            "sei": sei,
        });
        Some(CString::new(message.to_string()).expect("JSON escapes NUL"))
    }

    pub fn picture(self, unit: &[u8]) -> Result<Vec<u8>, Error> {
        if self != Self::Vision(7) {
            return Ok(unit.to_vec());
        }
        single_layer(unit)
    }
}

// mpv has already run hevc_mp4toannexb. Scan each access unit exactly
// once. A three- or four-byte start code is legal. Never scan RPU payload
// as unescaped RBSP or pass enhancement pictures to a single-layer decoder.
fn single_layer(mut unit: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(unit.len());
    let Some(first) = start(unit) else {
        return Err(Error::Format);
    };
    if unit[..first].iter().any(|&x| x != 0) {
        return Err(Error::Format);
    }
    unit = &unit[first..];
    let mut rpu_seen = false;
    while !unit.is_empty() {
        let prefix = if unit.starts_with(&[0, 0, 0, 1]) {
            4
        } else {
            3
        };
        let payload = unit.get(prefix..).ok_or(Error::Format)?;
        let len = start(payload).unwrap_or(payload.len());
        let nal = &payload[..len];
        if nal.len() < 2 || nal[0] & 0x80 != 0 || nal[1] & 7 == 0 {
            return Err(Error::Format);
        }
        match nal[0] >> 1 {
            63 => (), // enhancement layer
            62 => {
                // Refuse an ambiguous or unbounded metadata record.
                if rpu_seen || nal.len() > 64 * 1024 {
                    return Err(Error::Format);
                }
                rpu_seen = true;
                let mut rpu = DoviRpu::parse_unspec62_nalu(nal)
                    .map_err(|_| Error::Format)?;
                rpu.convert_with_mode(ConversionMode::To81)
                    .map_err(|_| Error::Format)?;
                let data = rpu
                    .write_hevc_unspec62_nalu()
                    .map_err(|_| Error::Format)?;
                out.extend_from_slice(&unit[..prefix]);
                out.extend_from_slice(&data);
            }
            _ => out.extend_from_slice(&unit[..prefix + len]),
        }
        unit = &payload[len..];
    }
    if out.is_empty() {
        return Err(Error::Format);
    }
    Ok(out)
}

pub(super) fn start(data: &[u8]) -> Option<usize> {
    let i = data.windows(3).position(|p| p == [0, 0, 1])?;
    Some(if i > 0 && data[i - 1] == 0 { i - 1 } else { i })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webos::wire::{Picture, Sound, load};

    fn fmt(profile: u8, transfer: i32) -> Format<'static> {
        Format {
            codec: "hevc",
            extra: &[],
            size: (3840, 2160),
            fps: 24.,
            rate: 48000,
            channels: 6,
            primaries: 9,
            transfer,
            matrix: 9,
            vision: (profile, 6),
            full_range: false,
            mastering: Mastering {
                rgb: [[34000, 16000], [13250, 34500], [7500, 3000]],
                white: [15635, 16450],
                luminance: [1, 10_000_000],
                light: [1000, 400],
            },
        }
    }

    fn contents(f: Format<'_>) -> Value {
        let picture = Picture::from(f).unwrap();
        let audio = Sound::from(Format { codec: "eac3", ..f }).unwrap();
        let args = load("app", "display", Some(picture), Some(audio)).unwrap();
        let data: Value = serde_json::from_slice(args.as_bytes()).unwrap();
        data["args"][0]["option"]["externalStreamingInfo"]["contents"].clone()
    }

    #[test]
    fn vision_takes_priority_over_the_base_layer() {
        for (profile, expected) in [(5, 5), (8, 8), (7, 8)] {
            let f = fmt(profile, 16);
            let c = contents(f);
            let signal = Signal::from(f).unwrap();
            assert!(signal.metadata().is_none());
            assert_eq!(c["codec"], json!({"video":"H265","audio":"AC3 PLUS"}));
            assert_eq!(
                c["DolbyHdrInfo"],
                json!({"trackType":"single","profileId":expected,"encryptionType":"clear"})
            );
            println!("Dolby Vision input={profile} output={c}");
        }
        assert_eq!(Signal::from(fmt(4, 16)), Err(Error::Format));
        assert_eq!(
            Signal::from(Format {
                codec: "vp9",
                ..fmt(5, 16)
            }),
            Err(Error::Format)
        );
    }

    #[test]
    fn static_metadata_keeps_rgb_order_and_wide_luminance() {
        for (trc, label) in [(16, "HDR10"), (18, "HLG")] {
            let f = fmt(0, trc);
            assert!(contents(f).get("DolbyHdrInfo").is_none());
            let data = Signal::from(f).unwrap().metadata().unwrap();
            let m: Value = serde_json::from_slice(data.as_bytes()).unwrap();
            assert_eq!(m["hdrType"], label);
            assert_eq!(
                m["vui"],
                json!({"colorPrimaries":9,"matrixCoeffs":9,"transferCharacteristics":trc,"videoFullRangeFlag":false})
            );
            assert_eq!(m["sei"]["displayPrimariesX0"], 34000);
            assert_eq!(m["sei"]["displayPrimariesY2"], 3000);
            assert_eq!(m["sei"]["maxDisplayMasteringLuminance"], 10_000_000);
            assert_eq!(m["sei"]["maxPicAverageLightLevel"], 400);
            println!("HDR {m}");
        }
        let f = Format {
            full_range: true,
            mastering: Mastering::default(),
            ..fmt(0, 18)
        };
        let data = Signal::from(f).unwrap().metadata().unwrap();
        let m: Value = serde_json::from_slice(data.as_bytes()).unwrap();
        assert_eq!(m["sei"], json!({}));
        assert_eq!(m["vui"]["videoFullRangeFlag"], true);
        assert_eq!(Signal::from(fmt(0, 1)), Ok(Signal::Standard));
    }

    #[test]
    fn dual_layer_access_units_keep_base_picture_and_convert_rpu() {
        let mut rpu = DoviRpu::profile81_config(&Default::default()).unwrap();
        rpu.convert_with_mode(1u8).unwrap();
        let mel = rpu.write_hevc_unspec62_nalu().unwrap();
        let source = DoviRpu::parse_unspec62_nalu(&mel).unwrap();
        assert_eq!(source.dovi_profile, 7);
        let picture = [0, 0, 0, 1, 38, 1, 0x80, 0, 0, 3, 1, 0xa0];
        let layer = [0, 0, 1, 126, 1, 0x80, 0xe1];
        let suffix = [0, 0, 1, 80, 1, 8, 0x80];
        let prefix = [0, 0, 0, 1];
        let data = [&picture[..], &layer, &prefix, &mel, &suffix].concat();
        let converted = Signal::Vision(7).picture(&data).unwrap();
        assert!(converted.starts_with(&[&picture[..], &prefix].concat()));
        assert!(converted.ends_with(&suffix));
        let updated = &converted
            [picture.len() + prefix.len()..converted.len() - suffix.len()];
        let output = DoviRpu::parse_unspec62_nalu(updated).unwrap();
        assert_eq!(output.dovi_profile, 8);
        assert_eq!(start(updated), None);
        assert_eq!(updated[..2], [124, 1]);
        assert_ne!(mel, updated);
        for signal in [Signal::Vision(5), Signal::Vision(8), Signal::Standard] {
            assert_eq!(signal.picture(&data).unwrap(), data);
        }
        let sound = Sound::from(Format {
            codec: "eac3",
            ..fmt(0, 1)
        })
        .unwrap();
        assert_eq!(sound.frame(&data).unwrap(), data);
    }

    #[test]
    fn malformed_layer_is_rejected_before_feed() {
        for bad in [
            &[0, 0, 1, 124, 1, 0xff][..],
            &[0, 0, 1, 126, 1, 3],
            &[0, 0, 1],
            &[2, 0, 0, 1, 36, 1],
            &[0, 0, 1, 35, 0],
            &[],
        ] {
            assert_eq!(single_layer(bad), Err(Error::Format));
        }
    }
}
