//! Dolby Vision in the forms that a stream has for it.
//!
//! Ultra HD Blu-ray (profile 7) keeps part of its picture in a second layer,
//! which no stream can carry. What it says about each scene also holds for the
//! first layer alone once it is written down as profile 8.1.

use super::fragments::{Head, Sample};
use bytes::{BufMut, Bytes, BytesMut};
use dolby_vision::rpu::{ConversionMode, dovi_rpu::DoviRpu};

/// The HEVC unit that says how to show a picture.
const GUIDANCE: u8 = 62;
/// The one with a part of the second layer.
const SECOND_LAYER: u8 = 63;

/// The configuration box, with its header.
const RECORD: usize = 32;

/// Makes one layer of the two that a disc has, picture by picture.
#[derive(Debug, Default)]
pub(crate) struct OneLayer {
    /// The newest guidance, for pictures that come without any.
    last: Option<Bytes>,
}

impl OneLayer {
    pub(crate) fn convert(&mut self, sample: &mut Sample) {
        let Some(units) = units(&sample.data) else {
            // Its units are written in some other way.
            return;
        };
        let mut out = BytesMut::with_capacity(sample.data.len());
        let mut put = |unit: &[u8]| {
            out.put_u32(unit.len() as u32);
            out.put_slice(unit);
        };
        let mut found = false;
        let mut guided = None;
        for unit in units {
            match kind(unit) {
                Some(GUIDANCE) => {
                    found = true;
                    guided = guided.or_else(|| for_one_layer(unit));
                }
                Some(SECOND_LAYER) => {}
                _ => put(unit),
            }
        }
        // Apple's decoder drops a picture without guidance and all that refer
        // to it. A keyframe without any begins a part that never had it.
        if guided.is_some() || sample.key && !found {
            self.last = guided;
        }
        if let Some(guidance) = &self.last {
            put(guidance);
        }
        sample.data = out.freeze();
    }
}

fn kind(unit: &[u8]) -> Option<u8> {
    unit.first().map(|first| first >> 1 & 0x3f)
}

/// The units of an HEVC picture, each of which has its length in front.
fn units(mut picture: &[u8]) -> Option<Vec<&[u8]>> {
    let mut units = Vec::new();
    while !picture.is_empty() {
        let (size, rest) = picture.split_first_chunk::<4>()?;
        let size = u32::from_be_bytes(*size) as usize;
        let (unit, rest) = rest.split_at_checked(size)?;
        units.push(unit);
        picture = rest;
    }
    Some(units)
}

fn for_one_layer(unit: &[u8]) -> Option<Bytes> {
    let converted = DoviRpu::parse_unspec62_nalu(unit).and_then(|mut one| {
        // Curves made for two layers would be wrong for one.
        one.convert_with_mode(ConversionMode::To81)?;
        one.write_hevc_unspec62_nalu()
    });
    match converted {
        Ok(unit) => Some(unit.into()),
        Err(error) => {
            tracing::debug!(%error, "unreadable Dolby Vision metadata");
            None
        }
    }
}

impl Head {
    /// Describes what [`OneLayer`] makes of a track: profile 8.1.
    pub(crate) fn with_one_layer(self) -> Self {
        self.revised(|_, contents| {
            let at = contents.windows(8).position(|bytes| {
                bytes[..4] == (RECORD as u32).to_be_bytes()
                    && matches!(&bytes[4..], b"dvcC" | b"dvvC")
            });
            let record = at.and_then(|at| contents.get_mut(at..at + RECORD));
            let Some(record) = record else { return };
            // Profiles above 7 have a box of their own.
            record[4..8].copy_from_slice(b"dvvC");
            // Seven bits of profile, six of level, then whether there are
            // guidance, a second layer and a first one.
            let level = u16::from_be_bytes([record[10], record[11]]) & 0x1f8;
            let what = 8 << 9 | level | 0b101;
            record[10..12].copy_from_slice(&u16::to_be_bytes(what));
            // HDR10 without Dolby Vision.
            record[12] = 1 << 4 | record[12] & 0x0f;
        })
    }

    /// Calls AV1 that only Dolby Vision can show by the name it has then.
    /// FFmpeg does not write that one.
    pub(crate) fn only_for_dolby_vision(self) -> Self {
        self.revised(|kind, _| {
            if kind == b"av01" {
                *kind = *b"dav1";
            }
        })
    }

    /// Changes the sample entry, whose length has to stay the same.
    fn revised(self, change: impl FnOnce(&mut [u8; 4], &mut [u8])) -> Self {
        let (mut kind, contents) = self.entry.clone();
        let place = self
            .bytes
            .windows(contents.len().max(1))
            .position(|bytes| bytes == contents)
            .and_then(|at| Some(at.checked_sub(4)?..at + contents.len()));
        let Some(place) = place else { return self };
        let mut contents = BytesMut::from(&contents[..]);
        change(&mut kind, &mut contents);
        let mut bytes = BytesMut::from(&self.bytes[..]);
        bytes[place.start..place.start + 4].copy_from_slice(&kind);
        bytes[place.start + 4..place.end].copy_from_slice(&contents);
        Self {
            bytes: bytes.freeze(),
            entry: (kind, contents.freeze()),
            ..self
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Guidance from discs, of a film whose second layer changes the picture
    /// and of one where it does not. Both are from dovi_tool's tests (MIT).
    pub(in crate::engine) const DISCS: [&[u8]; 2] = [
        include_bytes!("dolby/fel.bin"),
        include_bytes!("dolby/mel.bin"),
    ];

    /// As a unit of HEVC.
    pub(in crate::engine) fn guidance(disc: &[u8]) -> Vec<u8> {
        let rpu = DoviRpu::parse_unspec62_nalu(disc).unwrap();
        assert_eq!(rpu.dovi_profile, 7);
        rpu.write_hevc_unspec62_nalu().unwrap()
    }

    pub(in crate::engine) fn joined(units: &[&[u8]]) -> Bytes {
        let mut out = BytesMut::new();
        for unit in units {
            out.put_u32(unit.len() as u32);
            out.put_slice(unit);
        }
        out.freeze()
    }

    fn sample(key: bool, units: &[&[u8]]) -> Sample {
        Sample {
            decode: 0,
            offset: 0,
            duration: 1,
            key,
            data: joined(units),
        }
    }

    const PICTURE: &[u8] = &[1 << 1, 1, 7, 7, 7];
    const SECOND: &[u8] = &[SECOND_LAYER << 1, 1, 9, 9];

    /// The guidance in a picture, which has to come last.
    pub(in crate::engine) fn guided(data: &[u8]) -> Option<DoviRpu> {
        let units = units(data).unwrap();
        assert!(units.iter().all(|unit| kind(unit) != Some(SECOND_LAYER)));
        let (last, others) = units.split_last().unwrap();
        assert!(others.iter().all(|unit| kind(unit) != Some(GUIDANCE)));
        (kind(last) == Some(GUIDANCE))
            .then(|| DoviRpu::parse_unspec62_nalu(last).unwrap())
    }

    #[test]
    fn two_layers_become_one_with_its_guidance() {
        for disc in DISCS {
            let guidance = guidance(disc);
            let mut one = sample(true, &[PICTURE, SECOND, &guidance]);
            OneLayer::default().convert(&mut one);
            assert_eq!(units(&one.data).unwrap()[0], PICTURE);
            let before = DoviRpu::parse_unspec62_nalu(&guidance).unwrap();
            let after = guided(&one.data).unwrap();
            assert_eq!(after.dovi_profile, 8);
            // What it says about the scene is all still there.
            let scene = |rpu: &DoviRpu| {
                let data = rpu.vdr_dm_data.as_ref().unwrap();
                (data.source_min_pq, data.source_max_pq)
            };
            assert_eq!(scene(&after), scene(&before));
        }
    }

    #[test]
    fn a_picture_without_guidance_goes_by_the_one_before() {
        let guidance = guidance(DISCS[0]);
        let broken = [GUIDANCE << 1, 1, 25, 8, 9, 0, 0];
        let mut layer = OneLayer::default();
        let mut has = |key, units: &[&[u8]]| {
            let mut one = sample(key, units);
            layer.convert(&mut one);
            guided(&one.data).is_some()
        };
        assert!(!has(false, &[PICTURE]), "nothing came before");
        assert!(has(true, &[PICTURE, &guidance]));
        assert!(has(false, &[PICTURE]));
        assert!(has(false, &[PICTURE, &broken]));
        assert!(!has(true, &[PICTURE]), "another part of the film");
        assert!(!has(false, &[PICTURE]));
    }

    #[test]
    fn pictures_in_another_form_are_left_alone() {
        let data = Bytes::from_static(&[0, 0, 0, 1, 2, 3, 0, 0, 9]);
        let mut one = sample(true, &[]);
        one.data = data.clone();
        OneLayer::default().convert(&mut one);
        assert_eq!(one.data, data);
    }

    #[test]
    fn a_head_says_what_the_stream_became() {
        let mut contents = vec![0; 78];
        contents.extend([0, 0, 0, 32]);
        contents.extend(b"dvcC");
        // Profile 7, level 6, all three present, Blu-ray HDR10.
        contents.extend([1, 0, 7 << 1, 6 << 3 | 0b111, 6 << 4]);
        contents.extend([0; 19]);
        let head = |kind: &[u8; 4], contents: &[u8]| Head {
            bytes: [b"before", &kind[..], contents, b"after"].concat().into(),
            time_scale: 1,
            entry: (*kind, Bytes::copy_from_slice(contents)),
        };
        let one = head(b"hvc1", &contents).with_one_layer();
        let mut expected = contents.clone();
        expected[82..86].copy_from_slice(b"dvvC");
        expected[88..91].copy_from_slice(&[8 << 1, 6 << 3 | 0b101, 1 << 4]);
        let same = head(b"hvc1", &expected);
        assert_eq!((&one.bytes, &one.entry), (&same.bytes, &same.entry));

        let only = head(b"av01", &contents).only_for_dolby_vision();
        let same = head(b"dav1", &contents);
        assert_eq!((&only.bytes, &only.entry), (&same.bytes, &same.entry));
    }
}
