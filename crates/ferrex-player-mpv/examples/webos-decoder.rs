//! Exercise real libmpv against a dynamically loaded bridge and synthetic clips.
//! See scripts/qa/tv-decoder. No connection to a server or device is needed.
#[cfg(target_os = "linux")]
mod check {
    use ferrex_player_mpv::{
        MpvEndFileReason, MpvEvent, MpvFunctionTable, MpvNode, MpvSession,
        MpvSessionConfig,
        webos::{Display, Error, Output, Status},
    };
    use std::{
        error::Error as StdError,
        thread,
        time::{Duration, Instant},
    };

    fn expected(mode: &str) -> Option<Error> {
        match mode {
            "full" | "missing" | "no-release" | "frozen" => {
                Some(Error::Timeout)
            }
            "refused" | "hdr-error" => Some(Error::Load),
            "lost" | "taken" => Some(Error::Interrupted),
            "error" => Some(Error::Feed),
            _ => None,
        }
    }

    // Only the QA executable writes metadata files. Build isolated, static
    // examples using the crate's generator, including an actual MEL RPU.
    fn patterns(root: &str) -> Result<(), Box<dyn StdError>> {
        use dolby_vision::rpu::dovi_rpu::DoviRpu;
        let dir = std::path::Path::new(root);
        let config = Default::default();
        let five = DoviRpu::profile5_config(&config)?;
        let mut base = DoviRpu::profile81_config(&config)?;
        let encode =
            |rpu: &DoviRpu, profile: u8| -> Result<(), Box<dyn StdError>> {
                let nal = rpu.write_hevc_unspec62_nalu()?;
                let check = DoviRpu::parse_unspec62_nalu(&nal)?;
                assert_eq!(check.dovi_profile, profile);
                std::fs::write(dir.join(format!("profile{profile}.bin")), nal)?;
                Ok(())
            };
        encode(&five, 5)?;
        encode(&base, 8)?;
        base.convert_with_mode(1u8)?;
        encode(&base, 7)?;
        Ok(())
    }

    pub fn run() -> Result<(), Box<dyn StdError>> {
        let file = std::env::args().nth(1).ok_or("missing fixture")?;
        if file == "--metadata" {
            return patterns(
                &std::env::args().nth(2).ok_or("metadata directory")?,
            );
        }
        let mode = std::env::var("TV_TEST").unwrap_or_default();
        let exercise = mode == "seek";
        let park = mode == "park";
        let soak = mode == "soak";
        let seek_tail = mode == "three-hours";
        let mut interval = 0;
        let mut advanced = (0., Instant::now());
        let mut first_rss = None;
        let display = Display::open()?;
        let sink = Output::open(&display, "org.ferrexmedia.c6.decoder")?;
        let profile =
            MpvSessionConfig::packets(sink.clone()).with_option("cache", "no");
        let mut player =
            MpvSession::create(MpvFunctionTable::linked(), profile)?;
        player.command_async(["loadfile", file.as_str(), "replace"])?;
        let begin = Instant::now();
        let mut hold = Instant::now();
        let mut stage = 0;
        let mut frozen = 0.;
        let mut ended = false;
        let mut video = false;
        let mut audio = false;
        let mut last_load = 0;
        let mut after_seek = false;
        let deadline = if soak { 10980 } else { 25 };
        while begin.elapsed() < Duration::from_secs(deadline) {
            display.place(&sink, [0, 0, 1920, 1080])?;
            let state = sink.status();
            if state.error.is_some() {
                break;
            }
            if state.loads != last_load {
                last_load = state.loads;
                println!("Load {last_load}");
                video = false;
                audio = false;
            }
            video |= state.picture_seen;
            audio |= state.sound_seen;
            let pos = state.position.unwrap_or(-1.);
            if state.loads >= 2 && pos >= 1.85 {
                after_seek = true;
            }
            if soak {
                if pos > advanced.0 + 1. {
                    advanced = (pos, Instant::now());
                } else if advanced.1.elapsed() > Duration::from_secs(12) {
                    return Err(format!(
                        "long input stopped at {pos} with {state:?}"
                    )
                    .into());
                }
            }
            if soak && pos >= f64::from(interval) {
                let rss = resident()?;
                println!(
                    "elapsed={:.2} video={} audio={} queue_peak={} rss_kib={rss}",
                    pos, state.video, state.audio, state.peak_bytes
                );
                if interval >= 60
                    && rss > *first_rss.get_or_insert(rss) + 64 * 1024
                {
                    return Err(
                        "resident memory grew by more than 64 MiB".into()
                    );
                }
                interval = match interval {
                    0 => 10,
                    10 => 60,
                    60 => 600,
                    n => n + 600,
                };
            }
            if seek_tail && state.playing && pos > 0.3 {
                const JUMPS: [&str; 4] = ["3600.25", "7200.25", "10798.25", ""];
                if let Some(&target) = JUMPS.get(stage as usize)
                    && state.loads == stage + 1
                    && (stage == 0
                        || pos >= JUMPS[stage as usize - 1].parse::<f64>()?)
                    && !target.is_empty()
                {
                    player.command_async([
                        "seek",
                        target,
                        "absolute+keyframes",
                    ])?;
                    stage += 1;
                }
            }
            match stage {
                0 if (exercise || park) && state.playing && pos > 0.30 => {
                    player.set_property_async("pause", &MpvNode::Bool(true))?;
                    stage = 1;
                }
                // Sync Play needs the keyframe after a moving target. The
                // fixture has keyframes at 1 and 2 seconds. Stay paused
                // until the room reaches the actual landing at 2 seconds.
                1 if park && !state.playing && pos >= 0. => {
                    let delta = (1.5 - pos).to_string();
                    player.command_async([
                        "seek",
                        &delta,
                        "relative+keyframes",
                    ])?;
                    hold = Instant::now();
                    stage = 2;
                }
                2 if park && state.loads == 2 && pos >= 0. => {
                    if state.playing || (pos - 2.).abs() > 0.05 {
                        return Err("missed the forward keyframe".into());
                    }
                    if hold.elapsed() >= Duration::from_millis(500) {
                        player.set_property_async(
                            "pause",
                            &MpvNode::Bool(false),
                        )?;
                        stage = 3;
                    }
                }
                3 if park && state.playing && pos > 2.3 => stage = 4,
                1 if exercise && !state.playing && pos >= 0. => {
                    hold = Instant::now();
                    frozen = pos;
                    stage = 2;
                }
                2 if exercise
                    && hold.elapsed() >= Duration::from_millis(220) =>
                {
                    if (pos - frozen).abs() > 0.02 || state.playing {
                        return Err("clock ran while paused".into());
                    }
                    player
                        .set_property_async("pause", &MpvNode::Bool(false))?;
                    stage = 3;
                }
                3 if exercise && state.playing && pos > frozen + 0.20 => {
                    player.command_async([
                        "seek",
                        "2.125",
                        "absolute+keyframes",
                    ])?;
                    stage = 4;
                }
                _ => (),
            }
            player.wait_for_wakeup(Duration::from_millis(10));
            for event in player.drain_events()? {
                match event {
                    MpvEvent::AsyncReply(r) if r.result.is_err() => {
                        return Err("mpv command failed".into());
                    }
                    MpvEvent::EndFile(e) => {
                        ended = e.reason == MpvEndFileReason::Eof;
                        break;
                    }
                    _ => (),
                }
            }
            if ended {
                break;
            }
        }
        drop(player);
        sink.close();
        let release = Instant::now();
        while release.elapsed() < Duration::from_secs(4) {
            let s = sink.status();
            if s.loads == s.releases
                || (mode == "no-release" && s.error == Some(Error::Timeout))
            {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let s = sink.status();
        println!(
            "mode={mode} finished={ended} stage={stage} video={video} audio={audio} elapsed={}ms {s:?}",
            begin.elapsed().as_millis()
        );
        if let Some(error) = expected(&mode) {
            if s.error != Some(error)
                || begin.elapsed() > Duration::from_secs(11)
            {
                return Err("wrong error or unbounded wait".into());
            }
            if mode != "no-release" && s.loads != s.releases {
                return Err("decoder leaked".into());
            }
            return Ok(());
        }
        if !ended || !video || !audio || !complete(&s) {
            return Err("incomplete playback".into());
        }
        if soak
            && (s.video != 259200
                || s.audio < 506240
                || s.loads != 1
                || interval < 10800)
        {
            return Err(
                "three-hour playback lost packets or ended early".into()
            );
        }
        if seek_tail && (stage != 3 || s.loads != 4 || s.audio < 88) {
            return Err("three-hour jump did not reach the tail".into());
        }
        if (exercise || park) && (!after_seek || stage != 4 || s.loads != 2) {
            return Err("incomplete jump".into());
        }
        Ok(())
    }

    fn resident() -> Result<u64, Box<dyn StdError>> {
        let data = std::fs::read_to_string("/proc/self/status")?;
        let line = data
            .lines()
            .find(|s| s.starts_with("VmRSS:"))
            .ok_or("no memory sample")?;
        Ok(line
            .split_ascii_whitespace()
            .nth(1)
            .ok_or("bad memory sample")?
            .parse()?)
    }

    fn complete(s: &Status) -> bool {
        s.loads == s.releases
            && s.loads >= 1
            && s.drains == 1
            && s.error.is_none()
            && s.retries >= 3
            && s.peak_bytes <= 24 * 1024 * 1024
            && s.video >= 24
            && s.audio >= 40
    }
}
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    check::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {}
