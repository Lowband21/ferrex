//! RFC 6381 codec names, which playlists carry so that a player can tell
//! before it starts whether it can decode a stream.

use std::fmt::Write;

/// From the decoder configuration a container stores next to the stream
/// (`avcC`, `hvcC` or `av1C`; Matroska's `CodecPrivate` holds the same bytes).
pub fn from_config(codec: &str, config: &[u8]) -> Option<String> {
    match codec {
        "h264" => match config {
            [1, profile, constraints, level, ..] => {
                Some(format!("avc1.{profile:02X}{constraints:02X}{level:02X}"))
            }
            _ => None,
        },
        "hevc" => hevc(config),
        "av1" => match config {
            [0x81, sequence, format, ..] => {
                let tier = if format & 0x80 == 0 { 'M' } else { 'H' };
                let depth = match (format & 0x40 != 0, format & 0x20 != 0) {
                    (false, _) => 8,
                    (true, false) => 10,
                    (true, true) => 12,
                };
                Some(format!(
                    "av01.{}.{:02}{tier}.{depth:02}",
                    sequence >> 5,
                    sequence & 31
                ))
            }
            _ => None,
        },
        _ => None,
    }
}

fn hevc(config: &[u8]) -> Option<String> {
    if config.len() < 13 || config[0] != 1 {
        return None;
    }
    let space = ["", "A", "B", "C"][usize::from(config[1] >> 6)];
    let tier = if config[1] & 0x20 == 0 { 'L' } else { 'H' };
    // The compatibility flags are written with the first profile lowest.
    let compatibility =
        u32::from_be_bytes(config[2..6].try_into().ok()?).reverse_bits();
    let mut name = format!(
        "hvc1.{space}{}.{compatibility:X}.{tier}{}",
        config[1] & 31,
        config[12]
    );
    let constraints = &config[6..12];
    let used = constraints
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |last| last + 1);
    for byte in &constraints[..used] {
        let _ = write!(name, ".{byte:X}");
    }
    Some(name)
}

/// The usual name for a profile and level, for containers that keep the
/// decoder configuration inside the stream.
pub fn from_profile(
    codec: &str,
    profile: Option<&str>,
    level: Option<u32>,
    bit_depth: u8,
) -> Option<String> {
    let profile = profile?;
    let level = level?;
    match codec {
        "h264" => {
            let profile = match profile {
                "Constrained Baseline" => "42E0",
                "Baseline" => "4200",
                "Main" => "4D40",
                "High" => "6400",
                "High 10" => "6E00",
                "High 4:2:2" => "7A00",
                "High 4:4:4 Predictive" => "F400",
                _ => return None,
            };
            Some(format!("avc1.{profile}{level:02X}"))
        }
        "hevc" => match profile {
            "Main" => Some(format!("hvc1.1.6.L{level}.B0")),
            "Main 10" => Some(format!("hvc1.2.4.L{level}.B0")),
            _ => None,
        },
        "av1" => {
            let profile = match profile {
                "Main" => 0,
                "High" => 1,
                "Professional" => 2,
                _ => return None,
            };
            Some(format!("av01.{profile}.{level:02}M.{bit_depth:02}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_the_stored_configuration() {
        assert_eq!(
            from_config("h264", &[1, 100, 0, 40, 0xff]).unwrap(),
            "avc1.640028"
        );
        // Main, level 3.1, as Apple's specification writes it.
        assert_eq!(
            from_config(
                "hevc",
                &[1, 1, 0x60, 0, 0, 0, 0xb0, 0, 0, 0, 0, 0, 93]
            )
            .unwrap(),
            "hvc1.1.6.L93.B0"
        );
        // Main 10, high tier, level 5.1: an Ultra HD Blu-ray film.
        assert_eq!(
            from_config(
                "hevc",
                &[1, 0x22, 0x20, 0, 0, 0, 0xb0, 0, 0, 0, 0, 0, 153]
            )
            .unwrap(),
            "hvc1.2.4.H153.B0"
        );
        // Main, level 4.0, 10 bits.
        assert_eq!(
            from_config("av1", &[0x81, 0x08, 0x4c, 0]).unwrap(),
            "av01.0.08M.10"
        );
        assert_eq!(from_config("h264", &[]), None);
        assert_eq!(from_config("hevc", &[1, 1]), None);
        assert_eq!(from_config("vp9", &[1; 20]), None);
    }

    #[test]
    fn usual_names_match_their_profile() {
        assert_eq!(
            from_profile("h264", Some("High"), Some(41), 8).unwrap(),
            "avc1.640029"
        );
        assert_eq!(
            from_profile("hevc", Some("Main 10"), Some(150), 10).unwrap(),
            "hvc1.2.4.L150.B0"
        );
        assert_eq!(from_profile("hevc", Some("Rext"), Some(150), 10), None);
        assert_eq!(from_profile("h264", None, Some(41), 8), None);
    }
}
