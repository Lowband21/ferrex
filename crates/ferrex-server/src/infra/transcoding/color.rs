//! Preserve H.273 color declarations in coded headers as well as the container.
use super::probe::Description;
use anyhow::{Result, bail};
use ferrex_model::playback_plan::Operation;

pub fn bitstream_filter(
    source: &Description,
    codec: Operation,
) -> Result<Option<String>> {
    // Numeric H.273 values from libavutil/pixfmt.h. FFmpeg's metadata bitstream
    // filters accept numbers, while ffprobe reports these canonical names.
    let primaries = [
        ("bt709", 1),
        ("bt470m", 4),
        ("bt470bg", 5),
        ("smpte170m", 6),
        ("smpte240m", 7),
        ("film", 8),
        ("bt2020", 9),
        ("smpte428", 10),
        ("smpte431", 11),
        ("smpte432", 12),
        ("jedec-p22", 22),
        ("ebu3213", 22),
    ];
    let transfer = [
        ("bt709", 1),
        ("gamma22", 4),
        ("gamma28", 5),
        ("smpte170m", 6),
        ("smpte240m", 7),
        ("linear", 8),
        ("log100", 9),
        ("log316", 10),
        ("iec61966-2-4", 11),
        ("bt1361e", 12),
        ("iec61966-2-1", 13),
        ("bt2020-10", 14),
        ("bt2020-12", 15),
        ("smpte2084", 16),
        ("smpte428", 17),
        ("arib-std-b67", 18),
    ];
    let matrix = [
        ("gbr", 0),
        ("bt709", 1),
        ("fcc", 4),
        ("bt470bg", 5),
        ("smpte170m", 6),
        ("smpte240m", 7),
        ("ycgco", 8),
        ("bt2020nc", 9),
        ("bt2020c", 10),
        ("smpte2085", 11),
        ("chroma-derived-nc", 12),
        ("chroma-derived-c", 13),
        ("ictcp", 14),
        ("ipt-c2", 15),
        ("ycgco-re", 16),
        ("ycgco-ro", 17),
    ];
    let mut fields = Vec::new();
    for (key, value, values) in [
        (
            "colour_primaries",
            &source.color_primaries,
            primaries.as_slice(),
        ),
        (
            "transfer_characteristics",
            &source.color_transfer,
            transfer.as_slice(),
        ),
        (
            "matrix_coefficients",
            &source.color_space,
            matrix.as_slice(),
        ),
        (
            "video_full_range_flag",
            &source.color_range,
            &[("tv", 0), ("pc", 1)][..],
        ),
        (
            "chroma_sample_loc_type",
            &source.chroma_location,
            &[
                ("left", 0),
                ("center", 1),
                ("topleft", 2),
                ("top", 3),
                ("bottomleft", 4),
                ("bottom", 5),
            ][..],
        ),
    ] {
        if let Some(value) = value
            .as_deref()
            .filter(|v| !matches!(*v, "unknown" | "unspecified"))
        {
            let Some((_, number)) =
                values.iter().find(|(name, _)| *name == value)
            else {
                bail!("uncertified color declaration: {key}={value}");
            };
            fields.push(format!("{key}={number}"));
        }
    }
    if fields.is_empty() {
        return Ok(None);
    }
    let name = match codec {
        Operation::H264 => "h264_metadata",
        Operation::Hevc => "hevc_metadata",
        _ => bail!("color rewrite requires a video encoder"),
    };
    Ok(Some(format!("{name}={}", fields.join(":"))))
}
