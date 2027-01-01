//! Trying a route on a short film before a viewer relies on it.
//!
//! Drivers fail in ways that their lists of abilities do not show: a green
//! picture, washed-out colours, an error after the first second, half the
//! speed of the film. So a route does each task once, through the same engine
//! a viewer would use, and what comes out is looked at.

use super::{Pixels, Route, Routes};
use crate::{
    engine::{Asset, Session, Source, count_samples},
    inspect::{Effort, Inspection, inspect},
    plan::{Stream, VideoCodec, VideoForm, VideoTarget},
    tools::{Tools, local_file},
};
use ferrex_model::playback::facts::{Ratio, Transfer};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    pin::pin,
    time::{Duration, Instant},
};
use tokio::time::timeout_at;

/// Something a route is tried at. The stored survey uses these names.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    /// An HD picture to H.264.
    H264,
    /// An HD picture to HEVC.
    Hevc,
    /// A 4K HDR picture to HEVC that is still HDR.
    Hdr,
    /// A 4K HDR picture to an HD one in SDR.
    Sdr,
    /// An interlaced HD picture to H.264.
    Interlaced,
    /// An HD picture in AV1 to H.264.
    Av1,
}

/// Ten seconds each: patches of known colours above a moving bar. They were
/// made by `films/make.py`.
const HD: &[u8] = include_bytes!("films/hd.mkv");
const UHD: &[u8] = include_bytes!("films/uhd.mkv");
const INTERLACED: &[u8] = include_bytes!("films/interlaced.mkv");
const AV1: &[u8] = include_bytes!("films/av1.mkv");

/// A route that takes longer than this is judged by what it made until then.
const LONGEST: Duration = Duration::from_secs(20);

impl Task {
    pub(super) const ALL: [Self; 6] = [
        Self::H264,
        Self::Hevc,
        Self::Hdr,
        Self::Sdr,
        Self::Interlaced,
        Self::Av1,
    ];

    fn film(self) -> (&'static str, &'static [u8]) {
        match self {
            Self::H264 | Self::Hevc => ("hd.mkv", HD),
            Self::Hdr | Self::Sdr => ("uhd.mkv", UHD),
            Self::Interlaced => ("interlaced.mkv", INTERLACED),
            Self::Av1 => ("av1.mkv", AV1),
        }
    }

    fn target(self) -> VideoTarget {
        let hdr = self == Self::Hdr;
        VideoTarget {
            codec: match self {
                Self::Hevc | Self::Hdr => VideoCodec::Hevc,
                _ => VideoCodec::H264,
            },
            width: if hdr { 3840 } else { 1920 },
            height: if hdr { 2160 } else { 1080 },
            transfer: if hdr { Transfer::Pq } else { Transfer::Sdr },
            bit_depth: if hdr { 10 } else { 8 },
            frame_rate: Some(Ratio(self.frames_per_second(), 1)),
            bit_rate: if hdr { 25_000_000 } else { 10_000_000 },
            steady: false,
            burn: None,
        }
    }

    fn frames_per_second(self) -> u32 {
        if self == Self::Interlaced { 25 } else { 24 }
    }

    fn frames(self) -> usize {
        self.frames_per_second() as usize * 10
    }

    /// How much work it is.
    pub(super) fn pixels(self) -> Pixels {
        let (hd, uhd) = (1920.0 * 1080.0 / 1e6, 3840.0 * 2160.0 / 1e6);
        let rate = f64::from(self.frames_per_second());
        let target = self.target();
        let (width, height) = target.size();
        Pixels {
            read: rate * if self.film().0 == "uhd.mkv" { uhd } else { hd },
            written: rate * f64::from(width) * f64::from(height) / 1e6,
            pictures: rate,
            av1: self == Self::Av1,
            codec: target.codec,
            recolours: self == Self::Sdr,
            interlaced: self == Self::Interlaced,
            drawn: false,
            plain: true,
        }
    }
}

/// Where trials put their films and what is made of them.
#[derive(Debug)]
pub(super) struct Bench {
    /// Apart from those of viewers, who must not be put off by failures here.
    routes: Routes,
    directory: PathBuf,
    patience: Duration,
}

impl Bench {
    pub(super) async fn new(
        tools: &Tools,
        directory: PathBuf,
    ) -> std::io::Result<Self> {
        tokio::fs::create_dir_all(&directory).await?;
        Ok(Self {
            routes: Routes::new(tools.clone()),
            directory,
            patience: LONGEST,
        })
    }

    /// How many times faster than the film `route` does `task`, or what is
    /// wrong with what it makes.
    pub(super) async fn run(
        &self,
        task: Task,
        route: &Route,
    ) -> Result<f64, String> {
        let tools = self.routes.tools();
        let (name, bytes) = task.film();
        let path = self.directory.join(name);
        tokio::fs::write(&path, bytes).await.map_err(text)?;
        let film = inspect(tools, &path, Effort::Thorough);
        let film = film.await.map_err(text)?;
        let (media, speed) = self.convert(task, &path, &film, route).await?;
        let file = self.directory.join("made.mp4");
        tokio::fs::write(&file, media).await.map_err(text)?;
        let made = inspect(tools, &file, Effort::Thorough);
        describe(&made.await.map_err(text)?, &task.target())?;
        self.compare(task, &path, &file).await?;
        Ok(speed)
    }

    /// The converted film, or as much as there was time for.
    async fn convert(
        &self,
        task: Task,
        path: &Path,
        film: &Inspection,
        route: &Route,
    ) -> Result<(Vec<u8>, f64), String> {
        const NOTHING: &str = "it made nothing in time";
        let source = Source {
            film: path.into(),
            facts: &film.facts,
            keyframes: film.keyframes.as_ref(),
            files: Vec::new(),
        };
        let stream = Stream {
            video: vec![VideoForm::Encode(task.target())],
            first: 0,
            audio: Vec::new(),
            subtitles: Vec::new(),
            subtitle: None,
            one_variant: false,
        };
        let now = self.routes.now(path).await;
        let routes = vec![Some(route.clone())];
        let session = Session::with_routes(source, stream, routes, &now);
        let session = session.map_err(text)?;
        let end = tokio::time::Instant::now() + self.patience;
        let mut media = Vec::new();
        let mut chunks = Vec::new();
        let names = (0..session.grid().len()).map(|n| format!("v0-{n}.m4s"));
        'pieces: for name in ["v0.mp4".to_owned()].into_iter().chain(names) {
            let asset = session.asset(&name, &|_| String::new());
            let asset = timeout_at(end, asset).await.map_err(|_| NOTHING)?;
            let piece = match asset.map_err(text)? {
                Asset::Piece(piece) => piece,
                Asset::Head(bytes) => {
                    media.extend_from_slice(&bytes);
                    continue;
                }
                Asset::Playlist(_) | Asset::Text(_) => continue,
            };
            let mut parts = pin!(piece.read());
            loop {
                match timeout_at(end, parts.next()).await {
                    Ok(Some(part)) => {
                        media.extend_from_slice(&part.map_err(text)?);
                        chunks.push(Instant::now());
                    }
                    Ok(None) => break,
                    Err(_) => break 'pieces,
                }
            }
        }
        let frames = count_samples(&media).await.map_err(text)?;
        let all = task.frames();
        if tokio::time::Instant::now() < end && frames.abs_diff(all) > 2 {
            return Err(format!("it made {frames} of {all} pictures"));
        }
        // Each part holds half a second. The first also took the start of
        // FFmpeg and its device.
        match &chunks[..] {
            [first, .., last] => {
                let time = last.duration_since(*first).as_secs_f64();
                let film = (chunks.len() - 1) as f64 * 0.5;
                Ok((media, film / time.max(0.001)))
            }
            _ => Err(NOTHING.into()),
        }
    }

    /// Looks at the same moment in both.
    async fn compare(
        &self,
        task: Task,
        film: &Path,
        made: &Path,
    ) -> Result<(), String> {
        let tools = self.routes.tools();
        let [film, made] = [film, made].map(|file| Look { tools, file });
        if task == Task::Sdr {
            return sensible_sdr(&made.patches().await?);
        }
        same_colours(&film.patches().await?, &made.patches().await?)?;
        if task == Task::Interlaced && made.is_combed().await? {
            return Err("the picture still has comb lines".into());
        }
        Ok(())
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Whether the result is what a playlist would have promised.
fn describe(made: &Inspection, target: &VideoTarget) -> Result<(), String> {
    let track = made.facts.main_video().ok_or("there is no picture")?;
    let is = (
        track.codec.as_str(),
        (track.width, track.height),
        track.bit_depth,
        track.transfer,
        track.interlaced,
    );
    let wanted = (
        target.codec.name(),
        target.size(),
        target.bit_depth,
        target.transfer,
        false,
    );
    if is != wanted {
        return Err(format!("it made {is:?} instead of {wanted:?}"));
    }
    Ok(())
}

/// A colour with ten bits for each of Y, Cb and Cr.
type Ycc = [u16; 3];

struct Look<'a> {
    tools: &'a Tools,
    file: &'a Path,
}

/// The moment that is looked at.
const FRAME: u32 = 30;

impl Look<'_> {
    async fn picture(
        &self,
        filter: &str,
        size: usize,
    ) -> Result<Vec<u16>, String> {
        let mut command = self.tools.ffmpeg();
        command
            .args(["-v", "error", "-i"])
            .arg(local_file(self.file));
        let filter = format!("select=eq(n\\,{FRAME}),{filter}");
        command.args(["-vf", &filter, "-frames:v", "1"]);
        command.args(["-f", "rawvideo", "pipe:1"]);
        let output =
            Tools::output(command, size * 2, Duration::from_secs(20)).await;
        let output = output.map_err(text)?;
        if output.len() != size * 2 {
            return Err("the picture could not be read back".into());
        }
        let values = output.chunks_exact(2);
        Ok(values
            .map(|two| u16::from_le_bytes([two[0], two[1]]))
            .collect())
    }

    /// The two rows of eight patches.
    async fn patches(&self) -> Result<Vec<Ycc>, String> {
        const ALL: usize = 8 * 3;
        let filter = "scale=8:3:flags=area,format=yuv444p10le";
        let values = self.picture(filter, ALL * 3).await?;
        let patch = |n| [values[n], values[ALL + n], values[2 * ALL + n]];
        Ok((0..16).map(patch).collect())
    }

    /// In a picture without interlacing, all lines across the moving bar are
    /// the same.
    async fn is_combed(&self) -> Result<bool, String> {
        const WIDTH: usize = 1920;
        let filter = format!("crop={WIDTH}:64:0:800,format=gray10le");
        let values = self.picture(&filter, WIDTH * 64).await?;
        let lines = values.chunks_exact(WIDTH);
        let combed = lines.clone().zip(lines.skip(1)).flat_map(|(a, b)| {
            a.iter().zip(b).map(|(a, b)| a.abs_diff(*b) > 160)
        });
        let combed = combed.filter(|combed| *combed).count();
        // A field moves the bar by 16 of the 1920 columns, on both edges.
        Ok(combed > values.len() / 300)
    }
}

fn same_colours(film: &[Ycc], made: &[Ycc]) -> Result<(), String> {
    for (n, (film, made)) in film.iter().zip(made).enumerate() {
        let apart = [0, 1, 2].map(|c| film[c].abs_diff(made[c]));
        if apart[0] > 20 || apart[1] > 24 || apart[2] > 24 {
            return Err(format!(
                "colour {n} came out as {made:?} instead of {film:?}"
            ));
        }
    }
    Ok(())
}

/// Tone mapping is a matter of taste, within limits. The first row holds greys
/// of 0.5 to 1000 cd/m², the second pure colours of 100.
fn sensible_sdr(patches: &[Ycc]) -> Result<(), String> {
    let colours = patches.iter().map(|patch| rgb(*patch)).collect::<Vec<_>>();
    let greys = colours[..8].iter().map(|[r, g, b]| (r + g + b) / 3.0);
    let greys = greys.collect::<Vec<_>>();
    let neutral = colours[..8].iter().all(|colour| {
        let [r, g, b] = *colour;
        r.max(g).max(b) - r.min(g).min(b) <= 16.0
    });
    let rising = greys.windows(2).all(|pair| pair[1] >= pair[0]);
    let bright = (50.0..=140.0).contains(&greys[2])
        && (150.0..=245.0).contains(&greys[5])
        && greys[7] >= 200.0;
    if !(neutral && rising && bright) {
        return Err(format!("greys came out as {:?}", &colours[..8]));
    }
    // Which of red, green and blue each colour is made of.
    let made_of = [
        [true, false, false],
        [false, true, false],
        [false, false, true],
        [true, true, false],
        [false, true, true],
        [true, false, true],
    ];
    for (colour, parts) in colours[8..14].iter().zip(made_of) {
        let pick = |wanted: bool| {
            let parts = colour.iter().zip(parts);
            parts
                .filter(move |(_, part)| *part == wanted)
                .map(|one| *one.0)
        };
        let lowest = pick(true).fold(f64::MAX, f64::min);
        let highest = pick(false).fold(0.0, f64::max);
        if lowest - highest < 70.0 {
            return Err(format!("{parts:?} came out as {colour:?}"));
        }
    }
    Ok(())
}

/// From BT.709 to red, green and blue of 0 to 255.
fn rgb([y, cb, cr]: Ycc) -> [f64; 3] {
    let y = (f64::from(y) / 4.0 - 16.0) / 219.0;
    let [cb, cr] = [cb, cr].map(|c| (f64::from(c) / 4.0 - 128.0) / 224.0);
    let (red, blue) = (y + 1.5748 * cr, y + 1.8556 * cb);
    let green = (y - 0.2126 * red - 0.0722 * blue) / 0.7152;
    [red, green, blue].map(|part| (part * 255.0).round().clamp(0.0, 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn bench() -> (tempfile::TempDir, Bench) {
        let directory = tempfile::tempdir().unwrap();
        let tools = Tools::new("ffmpeg", "ffprobe");
        let place = directory.path().join("trial");
        let mut bench = Bench::new(&tools, place).await.unwrap();
        // All other tests run at the same time.
        bench.patience = Duration::from_secs(300);
        (directory, bench)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_processor_passes_every_trial() {
        let _turn = crate::TRANSCODING.write().await;
        let (_directory, bench) = bench().await;
        for task in Task::ALL.into_iter().filter(|one| *one != Task::Hdr) {
            let speed = bench.run(task, &Route::Software).await;
            let speed = speed.unwrap_or_else(|why| panic!("{task:?}: {why}"));
            assert!(speed > 0.0);
        }
    }

    /// Faults that real drivers have shown.
    #[tokio::test]
    async fn wrong_pictures_are_noticed() {
        let _turn = crate::TRANSCODING.write().await;
        let (_directory, bench) = bench().await;
        let cases = [
            (Task::H264, "null", None),
            (
                Task::H264,
                "scale=out_range=pc,setparams=range=tv",
                Some("colour"),
            ),
            (Task::H264, "lutyuv=u=0:v=0", Some("colour")),
            (Task::H264, "swapuv", Some("colour")),
            // HDR that only had its label changed.
            (Task::Sdr, "setparams=color_trc=bt709", Some("came out as")),
            (Task::Interlaced, "null", Some("comb lines")),
        ];
        for (task, filter, fault) in cases {
            let (name, bytes) = task.film();
            let film = bench.directory.join(name);
            let made = bench.directory.join("wrong.mkv");
            std::fs::write(&film, bytes).unwrap();
            let filter = format!("{filter},format=yuv420p");
            let status = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-t", "2", "-i"])
                .arg(&film)
                .args(["-vf", &filter, "-c:v", "libx264", "-crf", "12"])
                .args(["-preset", "ultrafast"])
                .arg(&made)
                .status()
                .unwrap();
            assert!(status.success());
            let found = bench.compare(task, &film, &made).await.err();
            match (fault, &found) {
                (None, None) => {}
                (Some(fault), Some(found)) if found.contains(fault) => {}
                _ => panic!("{task:?} with {filter}: {found:?}"),
            }
        }
    }
}
