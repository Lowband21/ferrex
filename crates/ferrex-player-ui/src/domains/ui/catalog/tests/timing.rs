//! Accelerated playback contracts. Report display timer quantization and
//! processor time separately. Neither includes a real screen or audio device.
use ferrex_client_core::catalog::{CatalogNotes, LyricLine, LyricWord, Lyrics};
use ferrex_presentation::spectrum::bands;
use std::time::Instant;

#[test]
#[ignore = "one hour of synthetic 30 Hz spectrum input and 50 ms lyric samples"]
fn catalog_display_hour() {
    let mut costs = Vec::with_capacity(108_000);
    let mut frame = [0.0; 1024];
    for i in 0..108_000 {
        let bin = 384 + i % 256;
        let silent = i % 37 == 0;
        frame[bin] = if silent { 0.0 } else { 1.0 };
        let rate = [44_100, 48_000, 96_000][i / 36_000];
        let start = Instant::now();
        let levels = bands(&frame, rate);
        costs.push(start.elapsed().as_nanos());
        assert_eq!(levels.len(), 32);
        assert!(levels.iter().all(|v| (0.0..=1.0).contains(v)));
        assert_eq!(levels.iter().all(|v| *v == 0.0), silent);
        frame[bin] = 0.0;
    }
    costs.sort_unstable();
    eprintln!(
        "Spectrum at 30 frames per second for one simulated hour, {} windows, {} ms in analyzer, p95 {} us, slowest {} us",
        costs.len(),
        costs.iter().sum::<u128>() / 1_000_000,
        costs[costs.len() * 95 / 100] / 1000,
        costs.last().unwrap() / 1000
    );
    let sheet = Lyrics {
        offset_ms: 43,
        lines: (0..1800u64)
            .map(|line| {
                let at = 301 + line * 1999;
                LyricLine {
                    text: "A 海 Z".into(),
                    at_ms: Some(at),
                    words: vec![
                        LyricWord {
                            at_ms: at,
                            start: 0,
                            end: 1,
                        },
                        LyricWord {
                            at_ms: at + 497,
                            start: 2,
                            end: 5,
                        },
                        LyricWord {
                            at_ms: at + 1251,
                            start: 6,
                            end: 7,
                        },
                    ],
                }
            })
            .collect(),
    };
    assert!(sheet.valid());
    let notes = CatalogNotes {
        lyrics: Some(sheet),
        ..Default::default()
    };
    // Positive sheet offset and negative user adjustment put the first
    // authored cue at source time 365 ms. Use an independent reference.
    let user = -107;
    let mut lag = Vec::new();
    let mut last = None;
    for tick in 0..72_000u64 {
        let clock = tick * 50;
        let cue = notes.cue_for(clock, user, 0);
        if clock < 365 {
            assert_eq!(cue.line, None);
            continue;
        }
        let line = ((clock - 365) / 1999).min(1799);
        let first = 365 + 1999 * line;
        let (word, start) = match clock - first {
            0..497 => ("A", first),
            497..1251 => ("海", first + 497),
            _ => ("Z", first + 1251),
        };
        assert_eq!(cue.line, Some(line as u32));
        assert_eq!(cue.word, word);
        assert_eq!(format!("{}{}{}", cue.prior, cue.word, cue.rest), "A 海 Z");
        if last.replace(start) != Some(start) {
            lag.push(clock - start);
        }
        if tick % 331 == 0 {
            // Frozen decoder clock, a discontinuous seek in the opposite
            // direction and a return to the exact position.
            assert_eq!(notes.cue(clock, user), cue);
            let other = (1799 - line) as usize;
            let seek =
                notes.lyric_sheet(0).unwrap().seek_to(other, user).unwrap();
            assert_eq!(seek, 365 + 1999 * other as u64);
            assert_eq!(notes.cue(seek, user).line, Some(other as u32));
            assert_eq!(notes.cue(seek, user).word, "A");
            assert_eq!(notes.cue(clock, user), cue);
        }
    }
    assert_eq!(lag.len(), 5400);
    lag.sort_unstable();
    assert!(*lag.last().unwrap() < 50);
    eprintln!(
        "Lyric timer, 72000 samples, {} word transitions, p95 {} ms, worst {} ms",
        lag.len(),
        lag[lag.len() * 95 / 100],
        lag.last().unwrap()
    );
}
