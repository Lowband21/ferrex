//! Test-only packet consumer. Run via scripts/qa/tv-packets with generated
//! local fixtures. Captures no media bytes in its log.
use ferrex_player_mpv::{
    MpvEndFileReason, MpvEvent, MpvFunctionTable, MpvLogLevel, MpvNode,
    MpvSession, MpvSessionConfig,
    packet::{Event, Format, Overlay, Packet, PacketSink, Stream},
};
use std::{
    error::Error,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    position: Option<f64>,
    playing: Option<Instant>,
    video: usize,
    audio: usize,
    resets: usize,
    pauses: usize,
    events: Vec<String>,
    failed: bool,
}
impl State {
    fn clock(&self) -> Option<f64> {
        self.position.map(|p| {
            p + self
                .playing
                .map_or(0., |start| start.elapsed().as_secs_f64())
        })
    }
    fn record(&mut self, row: String) {
        if self.events.len() < 5000 {
            self.events.push(row);
        } else {
            self.failed = true;
        }
    }
}
#[derive(Default)]
struct Recorder(Mutex<State>);

fn micros(t: Option<f64>) -> i64 {
    t.map(|n| (n * 1e6).round() as i64).unwrap_or(i64::MIN)
}
impl PacketSink for Recorder {
    fn configure(&self, stream: Stream, f: Format<'_>) -> bool {
        let mut s = self.0.lock().unwrap();
        s.record(format!(
            "config {stream:?} {} {} {} {} {} {} {} {} {} {} {}",
            f.codec,
            f.size.0,
            f.size.1,
            f.rate,
            f.channels,
            f.extra.len(),
            f.primaries,
            f.transfer,
            f.matrix,
            f.vision.0,
            f.vision.1
        ));
        true
    }
    fn submit(&self, stream: Stream, p: Packet<'_>) -> bool {
        let mut s = self.0.lock().unwrap();
        if stream == Stream::Video {
            if s.position.is_none() {
                s.position = p.pts;
                if s.playing.is_some() {
                    s.playing = Some(Instant::now());
                }
            }
            s.video += 1;
        } else {
            s.audio += 1;
        }
        let mark = p.data.iter().fold(0x811c9dc5u32, |a, b| {
            (a ^ u32::from(*b)).wrapping_mul(0x01000193)
        });
        s.record(format!(
            "data {stream:?} {} {} {} {} {} {mark:08x}",
            micros(p.pts),
            micros(p.dts),
            micros(p.duration),
            u8::from(p.key),
            p.data.len()
        ));
        !s.failed
    }
    fn event(&self, stream: Stream, e: Event) {
        let mut s = self.0.lock().unwrap();
        s.record(format!("event {stream:?} {e:?}"));
        match e {
            Event::Pause => {
                s.pauses += 1;
                s.position = s.clock();
                s.playing = None;
            }
            Event::Play => {
                s.playing.get_or_insert_with(Instant::now);
            }
            Event::Reset if stream == Stream::Video => {
                s.resets += 1;
                s.position = None;
            }
            Event::Error => s.failed = true,
            _ => (),
        }
    }
    fn clock(&self) -> Option<f64> {
        self.0.lock().unwrap().clock()
    }
    fn overlay(&self, image: Option<Overlay<'_>>) {
        let mut s = self.0.lock().unwrap();
        if let Some(im) = image {
            let lit = im
                .rows()
                .flat_map(|r| r.chunks_exact(4))
                .filter(|pixel| pixel[3] > 0)
                .count();
            s.record(format!("overlay {} {} {lit}", im.size.0, im.size.1));
        } else {
            s.record("clear".into());
        }
    }
}

fn run(sink: &Arc<Recorder>) -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let file = args.next().ok_or("missing local fixture")?;
    let jump = args.any(|a| a == "--jump");
    let mut config = MpvSessionConfig::packets(sink.clone())
        .with_log_level(MpvLogLevel::Warn)
        .with_option("cache", "no");
    if let Ok(fonts) = std::env::var("FERREX_TV_TEST_FONTS") {
        config = config.with_option("sub-fonts-dir", fonts);
    }
    let mut mpv = MpvSession::create(MpvFunctionTable::linked(), config)?;
    mpv.command_async(["loadfile", file.as_str(), "replace"])?;
    let start = Instant::now();
    let mut step = 0;
    let mut since = Instant::now();
    let mut held = None;
    let mut initial = 0.;
    while start.elapsed() < Duration::from_secs(18) {
        mpv.wait_for_wakeup(Duration::from_millis(10));
        for event in mpv.drain_events()? {
            match event {
                MpvEvent::Log(line) => {
                    eprintln!("{} {}", line.prefix, line.text.trim())
                }
                MpvEvent::AsyncReply(reply) => {
                    if let Err(err) = reply.result {
                        return Err(format!("async operation: {err:?}").into());
                    }
                }
                MpvEvent::Seek => println!("seek"),
                MpvEvent::EndFile(end) => {
                    if end.reason != MpvEndFileReason::Eof {
                        return Err(format!("end {end:?}").into());
                    }
                    let s = sink.0.lock().unwrap();
                    if s.failed
                        || s.video == 0
                        || s.audio == 0
                        || (jump && (step != 5 || s.resets == 0))
                    {
                        return Err(
                            format!("incomplete run at step {step}").into()
                        );
                    }
                    println!("end");
                    return Ok(());
                }
                _ => (),
            }
        }
        if !jump {
            continue;
        }
        let (clock, running, pauses, resets) = {
            let s = sink.0.lock().unwrap();
            (s.clock(), s.playing.is_some(), s.pauses, s.resets)
        };
        let Some(now) = clock else {
            continue;
        };
        match step {
            0 if running => {
                initial = now;
                step = 1;
            }
            1 if now - initial > 0.25 => {
                mpv.set_property_async("pause", &MpvNode::Bool(true))?;
                step = 2;
            }
            2 if pauses > 0 && !running => {
                held = Some(now);
                since = Instant::now();
                step = 3;
            }
            3 if since.elapsed() > Duration::from_millis(120) => {
                if Some(now) != held || running {
                    return Err("clock advanced while paused".into());
                }
                println!("held");
                mpv.set_property_async("pause", &MpvNode::Bool(false))?;
                step = 4;
            }
            4 if running && now - held.unwrap() > 0.14 => {
                println!("resumed");
                mpv.command_async(["seek", "2.125", "absolute+keyframes"])?;
                step = 5;
            }
            5 if resets > 0 && now < 1.75 => {
                return Err(format!("wrong time after jump {now}").into());
            }
            _ => (),
        }
    }
    Err(format!("timeout at step {step}").into())
}

fn main() -> Result<(), Box<dyn Error>> {
    let sink = Arc::new(Recorder::default());
    let result = run(&sink);
    let state = sink.0.lock().unwrap();
    for row in &state.events {
        println!("{row}");
    }
    eprintln!(
        "{} video and {} audio packets, {} seeks",
        state.video, state.audio, state.resets
    );
    result
}
