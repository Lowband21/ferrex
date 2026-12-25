//! The ways one player could play the file, and what each would cost.

use super::{
    AudioCodec, AudioForm, AudioTarget, Context, Converter, Plan, Selection,
    Shown, ShownBy, Situation, Stream, Subtitle, SubtitleSource, VideoCodec,
    VideoForm, VideoTarget, above,
    fit::{self, Picture, Range},
    ladder,
};
use crate::subtitles;
use ferrex_model::playback::{
    device::{Player, StreamSupport, SubtitleFormat},
    facts::{AudioTrack, SubtitleForm, Transfer},
    names,
    plan::{
        Attempt, LEAST_BIT_RATE, Limits, Method, Part, Quality, Reason,
        ReasonKind,
    },
};

/// What the viewer loses, and then what it costs the server. Compared field
/// by field from the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Loss {
    /// The viewer asked for the original, and would miss its subtitles.
    incomplete: bool,
    /// Not the quality the viewer asked for.
    unwanted: bool,
    /// How much of the file the player says it cannot play. The viewer wants
    /// the original all the same.
    doubts: usize,
    /// More than the connection carries, so that it stops to load.
    stalls: bool,
    no_subtitles: bool,
    /// Lines missing from an HD picture, if the file and the screen have them.
    hd_lines: u32,
    /// HDR brought down to SDR. The same for every way to play an SDR file.
    sdr: bool,
    /// Lines missing from what the file and the screen have.
    lines: u32,
    /// Interlaced lines on the screen.
    combed: bool,
    encoded: bool,
    /// HDR10 where another way keeps Dolby Vision.
    range: Range,
    fewer_channels: bool,
    sound_encoded: bool,
    /// Styled subtitles shown as plain text.
    plain_subtitles: bool,
    method: Method,
    order: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Candidate {
    pub loss: Loss,
    player: String,
    stream: Option<Stream>,
    subtitle: Option<Shown>,
    /// What the player says it cannot play of the original.
    pub doubts: Vec<Reason>,
    /// Why the server had to settle for a smaller picture.
    settled: Option<ReasonKind>,
}

/// Longest stretch of film a stream may hold in one piece. Players wait for
/// the start of a piece before they can show anything after a seek.
const LONGEST_PIECE_MS: u64 = 30_000;
/// A playlist lists every piece. Nothing real is longer, in seconds.
const LONGEST_FILM: f64 = 100.0 * 3600.0;

impl Context<'_> {
    /// Playing the file as it is. A viewer who asks for that gets it whatever
    /// the player says about itself, until it has failed once.
    pub(super) fn original(&self) -> Result<Candidate, Vec<Reason>> {
        let Selection {
            video,
            audio,
            subtitle,
        } = self.selection;
        let Situation { facts, request, .. } = self.situation;
        let mut reasons = Vec::new();
        let failed = |one: &Attempt| one.method == Method::Original;
        if self.attempts().any(failed) {
            reasons.push(because(ReasonKind::Failed, None));
        }
        if self.limits.forbids(facts.bit_rate) {
            let rate = facts.bit_rate.map(names::rate);
            reasons.push(because(ReasonKind::DataLimit, rate.as_deref()));
        }
        let insists = request.quality == Quality::Original
            && !request.failed.iter().any(failed);
        let mut containers = self.player.containers.iter();
        if !containers.any(|one| fit::names(one, &facts.container)) {
            reasons.push(because(
                ReasonKind::Container,
                Some(fit::container_label(&facts.container)),
            ));
        }
        let range = fit::shown(self.player, video, false);
        let range = range.unwrap_or_else(|lacking| {
            reasons.push(lacking);
            Range::Standard
        });
        let sound = audio.map_or(Ok(()), |one| fit::sound(self.player, one));
        reasons.extend(sound.err());
        if !reasons.is_empty() && !insists {
            return Err(reasons);
        }
        let shown = subtitle.map(|one| Shown {
            choice: one.choice(),
            by: shown_with_original(self.player, &one),
        });
        Ok(Candidate {
            loss: Loss {
                incomplete: self.is_incomplete(&shown),
                unwanted: self.limits.quality.is_some(),
                doubts: reasons.len(),
                stalls: self.limits.exceeded_by(facts.bit_rate),
                no_subtitles: by(&shown) == Some(ShownBy::Nobody),
                hd_lines: 0,
                sdr: range == Range::Standard,
                lines: 0,
                combed: video.interlaced && !self.player.deinterlaces,
                encoded: false,
                range,
                fewer_channels: false,
                sound_encoded: false,
                plain_subtitles: self.loses_style(&shown, false),
                method: Method::Original,
                order: self.order,
            },
            player: self.player.name.clone(),
            stream: None,
            subtitle: shown,
            doubts: reasons,
            settled: None,
        })
    }

    /// Playing a stream the server makes of it.
    pub(super) fn streams(&self, server: &dyn Converter) -> Vec<Candidate> {
        let Some(support) = &self.player.stream else {
            return Vec::new();
        };
        if !server.works() {
            return Vec::new();
        }
        let duration = self.situation.facts.duration.unwrap_or(0.0);
        if !(duration > 0.0 && duration <= LONGEST_FILM) {
            return Vec::new();
        }
        let mut found = Vec::new();
        let shown = self.selection.subtitle.map(|one| Shown {
            choice: one.choice(),
            by: shown_with_stream(self.player, support, &one),
        });
        // Better without subtitles than not at all.
        let burned = by(&shown) == Some(ShownBy::Picture);
        let bare = shown.clone().map(|one| Shown {
            by: if burned { ShownBy::Nobody } else { one.by },
            ..one
        });
        let affordable = !self.limits.forbids(self.situation.facts.bit_rate);
        if let Some(range) = self.copied_range(support).filter(|_| affordable) {
            let copy = VideoForm::Copy;
            let subtitle = bare.clone();
            found.extend(self.stream(support, copy, range, subtitle, server));
        }
        for shown in burned.then_some(shown).into_iter().chain([bare]) {
            for wanted in self.targets(support, &shown, server) {
                let video = self.selection.video;
                let Some(target) = server.convert(video, &wanted) else {
                    continue;
                };
                if !fit::takes(self.player, Picture::from(&target)) {
                    continue;
                }
                let range = if target.transfer == Transfer::Sdr {
                    Range::Standard
                } else {
                    Range::High
                };
                let settled = (target.height < wanted.height).then(|| {
                    let alone = server.convert_alone(video, &wanted);
                    let more =
                        alone.is_some_and(|one| one.height > target.height);
                    busy_or_slow(more)
                });
                let form = VideoForm::Encode(target);
                let candidate =
                    self.stream(support, form, range, shown.clone(), server);
                found.extend(candidate.map(|one| Candidate { settled, ..one }));
            }
        }
        found
    }

    /// Why the server makes nothing of the film, if the player would take it.
    pub(super) fn waits_for(
        &self,
        server: &dyn Converter,
    ) -> Option<ReasonKind> {
        let support = self.player.stream.as_ref()?;
        let targets = self.targets(support, &None, server);
        if targets.is_empty() {
            return None;
        }
        if !server.works() {
            return Some(ReasonKind::ServerOff);
        }
        let video = self.selection.video;
        if targets
            .iter()
            .any(|one| server.convert(video, one).is_some())
        {
            return None;
        }
        let mut alone =
            targets.iter().map(|one| server.convert_alone(video, one));
        Some(busy_or_slow(alone.any(|one| one.is_some())))
    }

    fn stream(
        &self,
        support: &StreamSupport,
        video: VideoForm,
        range: Range,
        subtitle: Option<Shown>,
        server: &dyn Converter,
    ) -> Option<Candidate> {
        let encoded = matches!(video, VideoForm::Encode(_));
        let ladder = self.ladder(support, &video, server);
        let budget = if encoded {
            self.budget()
        } else {
            // With its own sound it takes no more than the original.
            self.reduced_to().map(|limits| limits.bit_rate)
        };
        let mut audio = Vec::new();
        if let Some(chosen) = self.selection.audio {
            audio.push(self.sound(support, chosen, budget)?);
            if support.audio_tracks {
                let others = self.situation.facts.audio.iter();
                audio.extend(
                    others
                        .filter(|one| one.index != chosen.index)
                        .filter_map(|one| self.sound(support, one, budget)),
                );
            }
        }
        let sound = audio.first();
        let sound_encoded = sound.is_some_and(|one| one.encode.is_some());
        let fewer_channels = sound
            .and_then(|one| one.encode)
            .zip(self.selection.audio)
            .is_some_and(|(target, track)| {
                target.channels < track.channels.min(self.device.audio_channels)
            });
        let method = match (encoded, sound_encoded) {
            (true, _) => Method::VideoConverted,
            (false, true) => Method::AudioConverted,
            (false, false) => Method::Repackaged,
        };
        let (hd_lines, lines) = match &video {
            VideoForm::Copy => (0, 0),
            VideoForm::Encode(target) => {
                let all = self.worthwhile_size(target.burn.is_some());
                let missing = |(_, height): (u32, u32)| {
                    Some(height.saturating_sub(target.height))
                        // Encoders may round a side by a few pixels.
                        .filter(|lost| *lost > 16)
                        .unwrap_or(0)
                };
                (missing(ladder::inside(all, (1920, 1080))), missing(all))
            }
        };
        let rate = self.situation.facts.bit_rate;
        let texts = self.situation.subtitles().filter(|one| one.readable);
        let texts = texts.filter(|_| support.subtitles);
        let texts = texts.map(|one| one.choice()).collect::<Vec<_>>();
        let on = subtitle.as_ref().filter(|one| one.by == ShownBy::Player);
        let on =
            on.and_then(|on| texts.iter().position(|one| *one == on.choice));
        Some(Candidate {
            loss: Loss {
                incomplete: self.is_incomplete(&subtitle),
                unwanted: if encoded {
                    self.situation.request.quality == Quality::Original
                } else {
                    self.limits.quality.is_some()
                },
                doubts: 0,
                stalls: !encoded && self.limits.exceeded_by(rate),
                no_subtitles: by(&subtitle) == Some(ShownBy::Nobody),
                hd_lines,
                sdr: range == Range::Standard,
                lines,
                combed: !encoded
                    && self.selection.video.interlaced
                    && !self.player.deinterlaces,
                encoded,
                range,
                fewer_channels,
                sound_encoded,
                plain_subtitles: self.loses_style(&subtitle, true),
                method,
                order: self.order,
            },
            player: self.player.name.clone(),
            stream: Some(Stream {
                first: ladder.iter().position(|one| *one == video)?,
                video: ladder,
                audio,
                subtitles: texts,
                subtitle: on,
                one_variant: !support.adaptive,
            }),
            subtitle,
            doubts: Vec::new(),
            settled: None,
        })
    }

    fn is_incomplete(&self, subtitle: &Option<Shown>) -> bool {
        self.situation.request.quality == Quality::Original
            && by(subtitle) == Some(ShownBy::Nobody)
    }

    fn attempts(&self) -> impl Iterator<Item = &Attempt> {
        let tried = &self.situation.request.failed;
        tried.iter().filter(|one| one.player == self.player.name)
    }

    /// The colours a copied picture would have, if it can be copied.
    fn copied_range(&self, support: &StreamSupport) -> Option<Range> {
        let video = self.selection.video;
        let failed = self.attempts().any(|one| match one.method {
            Method::Original => one.part == Some(Part::Video),
            Method::Repackaged | Method::AudioConverted => {
                one.part != Some(Part::Audio)
            }
            Method::VideoConverted => false,
        });
        if failed || !support.video.contains(&video.codec) {
            return None;
        }
        let end = self.situation.facts.duration? * 1000.0;
        let keyframes = self.situation.keyframes?;
        if keyframes.longest_gap_ms(end as u64) > LONGEST_PIECE_MS {
            return None;
        }
        fit::shown(self.player, video, true).ok()
    }

    /// Pictures worth asking the server for, the best first.
    fn targets(
        &self,
        support: &StreamSupport,
        shown: &Option<Shown>,
        server: &dyn Converter,
    ) -> Vec<VideoTarget> {
        let video = self.selection.video;
        let failures = self
            .attempts()
            .filter(|one| {
                one.method == Method::VideoConverted
                    && one.part != Some(Part::Audio)
            })
            .count();
        if failures > 1 {
            return Vec::new();
        }
        let plainest = failures == 1;
        let drawn = by(shown) == Some(ShownBy::Picture);
        let takes = |codec: VideoCodec| {
            support.video.iter().any(|name| name == codec.name())
        };
        let size = match self.worthwhile_size(drawn) {
            size if plainest => ladder::inside(size, (1920, 1080)),
            size => size,
        };
        let size = ladder::inside(size, server.largest());
        let frame_rate = video.frame_rate.map(ladder::frame_rate);
        let mut targets = Vec::new();
        let mut add = |codec: VideoCodec, transfer, bit_depth| {
            let fitting = fit::largest(
                self.player,
                codec.name(),
                bit_depth,
                size,
                frame_rate.map(|rate| rate.value()),
            );
            let Some((size, most)) = fitting else {
                return;
            };
            targets.push(VideoTarget {
                codec,
                width: size.0,
                height: size.1,
                transfer,
                bit_depth,
                frame_rate,
                bit_rate: self
                    .rate(codec, size, transfer)
                    .min(most.unwrap_or(u64::MAX)),
                steady: self.budget().is_some(),
                burn: shown
                    .as_ref()
                    .filter(|_| drawn)
                    .map(|one| one.choice.clone()),
            });
        };
        let hevc = takes(VideoCodec::Hevc) && !plainest;
        // Profile 5 becomes HDR10: nothing else can carry its brightness.
        let transfer = if video.needs_dolby_vision() {
            Transfer::Pq
        } else {
            video.transfer
        };
        if hevc && fit::shows_hdr(self.player, transfer) {
            add(VideoCodec::Hevc, transfer, 10);
        }
        let hdr = transfer != Transfer::Sdr;
        if hevc && video.bit_depth > 8 && !hdr {
            add(VideoCodec::Hevc, Transfer::Sdr, 10);
        }
        let large = size.0.max(size.1) > 1920;
        if hevc && large {
            add(VideoCodec::Hevc, Transfer::Sdr, 8);
        }
        if takes(VideoCodec::H264) {
            add(VideoCodec::H264, Transfer::Sdr, 8);
        }
        if hevc && !large {
            add(VideoCodec::Hevc, Transfer::Sdr, 8);
        }
        targets
    }

    fn rate(
        &self,
        codec: VideoCodec,
        size: (u32, u32),
        transfer: Transfer,
    ) -> u64 {
        let file_rate = self.situation.facts.bit_rate;
        let full = ladder::full_rate(
            self.selection.video,
            file_rate,
            codec,
            size,
            transfer,
        );
        match self.budget() {
            Some(total) => full.min(ladder::picture(total)),
            None => full,
        }
    }

    /// The reduced quality in use, if any.
    fn reduced_to(&self) -> Option<Limits> {
        if let Some(quality) = self.limits.quality {
            return quality.limits();
        }
        let facts = self.situation.facts;
        let most = self.limits.bit_rate()?;
        if !self.limits.exceeded_by(facts.bit_rate) {
            return None;
        }
        let size = self.selection.video.display_size();
        let steps = || ladder::steps(size, facts.bit_rate);
        // A connection below every step gets the last one: it may stop to
        // load, but it plays.
        let step = steps().find(|step| step.bit_rate <= most);
        step.or_else(|| steps().last()).or(Some(Limits {
            width: size.0,
            height: size.1,
            bit_rate: most.max(LEAST_BIT_RATE),
        }))
    }

    /// The size of the whole picture, with the room around it that subtitles
    /// need if they are drawn into it.
    fn picture_size(&self, drawn: bool) -> (u32, u32) {
        let size = self.selection.video.display_size();
        match self.selection.subtitle.filter(|_| drawn) {
            Some(one) => subtitles::screen(one.codec, size),
            None => size,
        }
    }

    /// The size to encode when nothing but the screen and the chosen quality
    /// limits it.
    fn worthwhile_size(&self, drawn: bool) -> (u32, u32) {
        let screen =
            ladder::for_screen(self.picture_size(drawn), self.device.screen);
        match self.reduced_to() {
            Some(limits) => {
                ladder::inside(screen, (limits.width, limits.height))
            }
            None => screen,
        }
    }

    /// Bits per second for encoded picture and sound together, when limited.
    /// Where the original fits, it may still take more to encode it well.
    fn budget(&self) -> Option<u64> {
        let reduced = self.reduced_to().map(|limits| limits.bit_rate);
        reduced.or(self.limits.bit_rate())
    }

    /// Every quality the stream offers. Only a player that moves between them
    /// on a slow connection gets more than the one that was chosen.
    fn ladder(
        &self,
        support: &StreamSupport,
        chosen: &VideoForm,
        server: &dyn Converter,
    ) -> Vec<VideoForm> {
        let facts = self.situation.facts;
        let video = self.selection.video;
        let VideoForm::Encode(target) = chosen else {
            return vec![chosen.clone()];
        };
        if !support.adaptive || self.limits.bit_rate().is_none() {
            return vec![chosen.clone()];
        }
        let forbidden = |rate| self.limits.forbids(rate);
        let mut ladder = Vec::new();
        let same_colours = target.transfer == video.transfer
            && target.codec.name() == video.codec;
        if target.burn.is_none()
            && same_colours
            && !forbidden(facts.bit_rate)
            && self.copied_range(support).is_some()
        {
            ladder.push(VideoForm::Copy);
        }
        let picture = self.picture_size(target.burn.is_some());
        let size = ladder::for_screen(picture, self.device.screen);
        let size = ladder::inside(size, server.largest());
        let steps = ladder::steps(video.display_size(), facts.bit_rate);
        let steps = steps.filter(|step| !forbidden(Some(step.bit_rate)));
        let steps = steps.map(|limits| {
            let (width, height) =
                ladder::inside(size, (limits.width, limits.height));
            let full = ladder::full_rate(
                video,
                facts.bit_rate,
                target.codec,
                (width, height),
                target.transfer,
            );
            VideoTarget {
                width,
                height,
                bit_rate: full.min(ladder::picture(limits.bit_rate)),
                steady: true,
                ..target.clone()
            }
        });
        // The player climbs to any of these by itself.
        let possible = steps.filter(|step| {
            server.convert(video, step).as_ref() == Some(step)
                && fit::takes(self.player, Picture::from(step))
        });
        ladder.extend(possible.map(VideoForm::Encode));
        if !ladder.contains(chosen) {
            ladder.push(chosen.clone());
        }
        ladder
    }

    /// How one soundtrack reaches the player. `None` when it cannot.
    fn sound(
        &self,
        support: &StreamSupport,
        track: &AudioTrack,
        budget: Option<u64>,
    ) -> Option<AudioForm> {
        let failed = |one: &&Attempt| one.part == Some(Part::Audio);
        let converted = |one: &&Attempt| {
            matches!(
                one.method,
                Method::AudioConverted | Method::VideoConverted
            )
        };
        let failures = self.attempts().filter(converted).filter(failed).count();
        // A player that could not tell what was wrong gets plainer sound too.
        let doubtful = self
            .attempts()
            .filter(converted)
            .any(|one| !matches!(one.part, Some(Part::Video | Part::Audio)));
        let untouched_failed =
            doubtful || self.attempts().any(|one| failed(&one));
        let affordable = budget.is_none_or(|total| {
            track.bit_rate.is_some_and(|rate| rate <= total / 10)
        });
        if !untouched_failed
            && affordable
            && support.audio.contains(&track.codec)
            && fit::sound(self.player, track).is_ok()
        {
            return Some(AudioForm {
                track: track.index,
                encode: None,
            });
        }
        let takes = |codec: AudioCodec, channels: u16| {
            support.audio.iter().any(|name| name == codec.name())
                && self.player.audio.iter().any(|one| {
                    fit::names(&one.codec, codec.name())
                        && (one.passthrough || channels <= one.max_channels)
                })
        };
        let heard = track.channels.min(self.device.audio_channels).max(1);
        // The encoders do not go beyond 5.1, and decoders do not know every
        // layout below it.
        let surround = (heard > 2).then_some(6);
        let low = budget.is_some_and(|total| total < 3_000_000);
        let plain = AudioTarget {
            codec: AudioCodec::Aac,
            channels: heard.min(2),
            bit_rate: ladder::stereo(budget),
        };
        let mut options = surround
            .filter(|_| !low)
            .into_iter()
            .flat_map(|channels| {
                let rate =
                    |full| if budget.is_some() { full / 2 } else { full };
                [
                    (AudioCodec::Eac3, rate(768_000)),
                    (AudioCodec::Ac3, 640_000),
                    (AudioCodec::Aac, rate(512_000)),
                ]
                .map(|(codec, bit_rate)| AudioTarget {
                    codec,
                    channels,
                    bit_rate,
                })
            })
            .filter(|target| takes(target.codec, target.channels));
        // First as many channels as can be heard, then stereo.
        let options = [
            options.next().filter(|_| !doubtful),
            Some(plain).filter(|one| takes(one.codec, one.channels)),
        ];
        let target = options.into_iter().flatten().nth(failures)?;
        Some(AudioForm {
            track: track.index,
            encode: Some(target),
        })
    }

    /// Whether styled subtitles would come out as plain text.
    fn loses_style(&self, shown: &Option<Shown>, in_stream: bool) -> bool {
        let styled = self.selection.subtitle.filter(Subtitle::styled);
        styled.is_some_and(|one| match by(shown) {
            // Streams carry WebVTT.
            Some(ShownBy::Player) => in_stream,
            Some(ShownBy::File) => {
                file_format(self.player, &one) != Some(SubtitleFormat::Ass)
            }
            Some(ShownBy::Picture | ShownBy::Nobody) | None => false,
        })
    }
}

/// How subtitles get on the screen while the original plays.
pub(super) fn shown_with_original(
    player: &Player,
    one: &Subtitle<'_>,
) -> ShownBy {
    let inside = matches!(one.source, SubtitleSource::Track(_));
    if inside
        && player
            .subtitles
            .iter()
            .any(|name| fit::names(name, one.codec))
    {
        ShownBy::Player
    } else if file_format(player, one).is_some() {
        ShownBy::File
    } else {
        ShownBy::Nobody
    }
}

/// How they do while a stream plays that is made with them in mind.
pub(super) fn shown_with_stream(
    player: &Player,
    support: &StreamSupport,
    one: &Subtitle<'_>,
) -> ShownBy {
    if one.readable && support.subtitles {
        ShownBy::Player
    } else if file_format(player, one).is_some() {
        ShownBy::File
    } else if one.form == SubtitleForm::Image {
        ShownBy::Picture
    } else {
        ShownBy::Nobody
    }
}

/// The form in which a player takes them beside the picture.
pub(super) fn file_format(
    player: &Player,
    one: &Subtitle<'_>,
) -> Option<SubtitleFormat> {
    let format = subtitles::format(one.codec, &player.subtitle_files);
    format.filter(|_| one.readable)
}

impl Candidate {
    /// Whether this is more than the viewer wants, or than the connection
    /// carries.
    pub(super) fn is_too_much(&self) -> bool {
        self.loss.unwanted || self.loss.stalls
    }

    pub(super) fn into_plan(
        self,
        situation: &Situation<'_>,
        selection: Selection<'_>,
        limits: super::Limits,
        others: &[Self],
        refused: &[(usize, Vec<Reason>)],
    ) -> Plan {
        let mut reasons = self.doubts;
        if self.loss.method != Method::Original {
            if limits.quality.is_some() && !self.loss.unwanted {
                reasons.push(because(ReasonKind::Quality, None));
            }
            let rate = situation.facts.bit_rate;
            let slow = limits.sendable.is_some_and(|most| above(rate, most));
            if slow && !self.loss.stalls {
                let carried = situation.request.connection.map(names::rate);
                let carried = carried.as_deref();
                reasons.push(because(ReasonKind::Connection, carried));
            }
            let originals = || {
                others.iter().filter(|one| {
                    one.loss.method == Method::Original && one.doubts.is_empty()
                })
            };
            if !self.loss.sdr && originals().any(|one| one.loss.sdr) {
                reasons.push(because(ReasonKind::KeepsHdr, None));
            }
            if by(&self.subtitle) == Some(ShownBy::Picture) {
                reasons.push(because(ReasonKind::Subtitles, None));
            }
            if originals().any(|one| one.loss.combed) && !self.loss.combed {
                reasons.push(because(ReasonKind::Interlaced, None));
            }
            let own = refused
                .iter()
                .find(|(order, _)| *order == self.loss.order)
                .map(|(_, reasons)| reasons.as_slice());
            reasons.extend(own.unwrap_or_default().iter().cloned());
            reasons.extend(self.settled.map(|kind| because(kind, None)));
        } else if !reasons.is_empty() {
            reasons.insert(0, because(ReasonKind::Quality, None));
        }
        debug_assert!(situation.request.device.players.len() > self.loss.order);
        Plan {
            player: self.player,
            method: self.loss.method,
            reasons,
            stream: self.stream,
            audio: selection.audio.map(|track| track.index),
            subtitle: self.subtitle,
        }
    }
}

fn by(shown: &Option<Shown>) -> Option<ShownBy> {
    shown.as_ref().map(|one| one.by)
}

/// Whether other films or the server itself are to blame.
fn busy_or_slow(alone_does_better: bool) -> ReasonKind {
    if alone_does_better {
        ReasonKind::ServerBusy
    } else {
        ReasonKind::ServerSpeed
    }
}

fn because(kind: ReasonKind, detail: Option<&str>) -> Reason {
    Reason {
        kind,
        detail: detail.map(str::to_owned),
    }
}
