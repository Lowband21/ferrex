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
            "full" | "missing" | "no-release" => Some(Error::Timeout),
            "refused" | "hdr-error" => Some(Error::Load),
            "lost" => Some(Error::Interrupted),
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
        while begin.elapsed() < Duration::from_secs(15) {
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
            match stage {
                0 if exercise && state.playing && pos > 0.30 => {
                    player.set_property_async("pause", &MpvNode::Bool(true))?;
                    stage = 1;
                }
                1 if !state.playing && pos >= 0. => {
                    hold = Instant::now();
                    frozen = pos;
                    stage = 2;
                }
                2 if hold.elapsed() >= Duration::from_millis(220) => {
                    if (pos - frozen).abs() > 0.02 || state.playing {
                        return Err("clock ran while paused".into());
                    }
                    player
                        .set_property_async("pause", &MpvNode::Bool(false))?;
                    stage = 3;
                }
                3 if state.playing && pos > frozen + 0.20 => {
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
        if exercise && (!after_seek || stage != 4 || s.loads != 2) {
            return Err("incomplete jump".into());
        }
        Ok(())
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
