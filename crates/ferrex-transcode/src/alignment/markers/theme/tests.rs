use super::*;
use crate::alignment::signatures::SOUND_BYTES;

mod measure;

fn pulse_bytes(mut seed: u32) -> [u8; SOUND_BYTES] {
    let mut bytes = [0; SOUND_BYTES];
    let stride = (seed % 49 + 2) as usize;
    for i in (0..SOUND_BYTES / 2).step_by(stride) {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        bytes[2 * i..2 * i + 2].copy_from_slice(&(seed as i16).to_le_bytes());
    }
    bytes
}

fn pulse(seed: u32) -> Sound {
    Sound::read(&pulse_bytes(seed))
}

fn sample(role: Role, start: u32, length: u32) -> Features {
    let origin: u32 = if role == Role::Opening { 0 } else { 180_000 };
    let mut sound = vec![Sound::default(); 4_500];
    for n in 0..length / 20 {
        sound[(start / 20 + n) as usize] = pulse(n.wrapping_mul(123_457));
    }
    let times = (origin..origin + 90_000).step_by(100).collect::<Vec<_>>();
    let video = times
        .iter()
        .map(|&at| {
            let mut bytes = [128u8; PICTURE_BYTES];
            let frame = (at - origin).saturating_sub(start) / 500;
            for (i, y) in bytes[..768].iter_mut().enumerate() {
                *y = if (i % 32 / 4 + i / 128 + frame as usize) % 2 == 0 {
                    218
                } else {
                    36
                };
            }
            Picture::read(&bytes)
        })
        .collect();
    Features {
        role,
        duration: 270_000,
        tracks: Tracks {
            video: 0,
            audio: Some(1),
        },
        language: Some("en".into()),
        reliable: true,
        data: Frames {
            video,
            times,
            sound,
            audio_start: origin,
            video_end: origin + 90_000,
        },
    }
}

fn packed(role: Role, start: u32) -> Vec<u8> {
    sample(role, start, 55_000).pack().unwrap()
}

#[tokio::test]
async fn three_distinct_clocks_reach_consensus_on_both_edges() {
    for (role, origin) in [(Role::Opening, 0), (Role::Ending, 180_000)] {
        let target = packed(role, 7_000);
        let peers = vec![vec![0], packed(role, 17_000), packed(role, 9_500)];
        let theme = match_theme(target, peers).await.unwrap().unwrap();
        assert_eq!(theme.witnesses, [1, 2]);
        assert_eq!(theme.observed, origin + 7_000..origin + 62_000);
        let safe = theme.safe.unwrap();
        assert!(safe.start >= origin + 7_800 && safe.end <= origin + 61_200);
        assert!(safe.end - safe.start > 52_000);
        assert_eq!(safe.end % 100, 0);
    }
}

#[tokio::test]
async fn one_insert_or_one_new_sound_vetoes_the_entire_jump() {
    let peers =
        vec![packed(Role::Opening, 17_000), packed(Role::Opening, 9_500)];
    for case in 0..4 {
        let mut target = sample(Role::Opening, 7_000, 55_000);
        match case {
            0 => target.data.video[470] = Picture::read(&[24; PICTURE_BYTES]),
            1 => target.data.sound[1187] = Sound::default(),
            2 => {
                target.data.video.remove(481);
                target.data.times.remove(481);
            }
            _ => target.language = Some("fr".into()),
        }
        let found = match_theme(target.pack().unwrap(), peers.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(found.safe.is_none(), "case {case}: {found:?}");
    }
}

#[tokio::test]
async fn a_different_montage_does_not_erase_two_corroborating_peers() {
    let mut different = sample(Role::Opening, 20_000, 55_000);
    different.data.video[371] = Picture::read(&[25; PICTURE_BYTES]);
    let peers = vec![
        different.pack().unwrap(),
        packed(Role::Opening, 17_000),
        packed(Role::Opening, 9_500),
    ];
    let found = match_theme(packed(Role::Opening, 7_000), peers)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.witnesses, [1, 2]);
    assert!(found.safe.is_some());
}

#[tokio::test]
async fn reviewed_reference_maps_only_its_local_material() {
    let target = packed(Role::Opening, 7_000);
    let reference = packed(Role::Opening, 17_000);
    let review = 18_500..70_500;
    let found = transfer_theme(target.clone(), reference.clone(), review)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.observed, 8_500..60_500);
    let safe = found.safe.unwrap();
    assert!(safe.start >= 9_300 && safe.end <= 59_700);
    assert_eq!(
        transfer_theme(target.clone(), reference.clone(), 1_000..10_000)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        transfer_theme(target, reference, 0..u64::MAX).await,
        Err(Error::Invalid)
    );
}

#[tokio::test]
async fn missing_support_repeated_ident_and_artificial_edges_are_rejected() {
    let target = packed(Role::Opening, 7_000);
    let peer = packed(Role::Opening, 17_000);
    let opposite = packed(Role::Ending, 17_000);
    assert_eq!(
        match_theme(target.clone(), vec![peer, opposite])
            .await
            .unwrap(),
        None
    );
    let clipped = packed(Role::Opening, 35_000);
    assert_eq!(
        match_theme(target.clone(), vec![clipped.clone(), clipped])
            .await
            .unwrap(),
        None
    );
    let ident = sample(Role::Opening, 0, 15_000).pack().unwrap();
    assert_eq!(
        match_theme(ident.clone(), vec![ident.clone(), ident])
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        match_theme(target, vec![vec![]; 9]).await,
        Err(Error::TooLarge)
    );
}

#[test]
fn feature_format_detects_truncation_trailing_bytes_and_bad_checksums() {
    let mut bytes = packed(Role::Ending, 9_500);
    assert!(Features::unpack(&bytes).is_some());
    assert!(Features::unpack(&bytes[..bytes.len() - 1]).is_none());
    bytes.push(0);
    assert!(Features::unpack(&bytes).is_none());
    bytes.pop();
    bytes[8] ^= 64;
    assert!(Features::unpack(&bytes).is_none());
}
