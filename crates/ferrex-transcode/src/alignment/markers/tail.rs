//! A single-title detector. Process all pictures at their native cadence,
//! retaining row and motion descriptors only. Text detection, possible story
//! and permission to suggest a guarded interior are independent decisions.
use super::{
    Credit, Error, Role, Tail,
    decode::{self, Frames, Input},
    interior, theme, window,
};
use crate::{
    alignment::signatures::{PICTURE_BYTES, Picture, SOUND_MS},
    tools::Tools,
};
use std::{fs::File, ops::Range};

#[cfg(test)]
mod tests;

const W: usize = 192;
const H: usize = 108;
const BYTES: usize = W * H * 3 / 2;
const INITIAL: u64 = 600_000;
const EXTENDED: u64 = 900_000;
pub(super) const MAX_PROPOSALS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Lettering,
    Picture,
    Other,
}

struct Description {
    // Horizontal occupancy of short bright strokes, in 16 columns.
    rows: [u16; H],
    // Coarser picture content, including activity outside the text.
    grid: [u8; 12 * 9],
    kind: Kind,
    blank: bool,
    // Generated alongside the credit view on new episodic sources only.
    theme: Option<Picture>,
}

fn describe(data: &[u8; BYTES]) -> Description {
    let (luma, chroma) = data.split_at(W * H);
    let mut rows = [0u16; H];
    let mut grid = [0u16; 12 * 9];
    let mut bright = 0;
    let mut broad = 0;
    let mut bands = 0;
    let mut first = H;
    let mut last = 0;
    // A subtitle or a studio logo seldom occupies several separated lines
    // of many narrow strokes. Paired bars contribute neither strokes nor
    // motion. Also count wide marks, so a small inset can interrupt a roll.
    for (y, line) in luma.chunks_exact(W).enumerate() {
        let mut strokes = 0;
        let mut mask = 0;
        let mut run = 0;
        let mut widest = 0;
        for (x, &pixel) in line.iter().enumerate() {
            grid[y / 12 * 12 + x / 16] += u16::from(pixel);
            if pixel >= 52 {
                run += 1;
                bright += 1;
                widest = widest.max(run);
            } else if run != 0 {
                if run <= 6 {
                    strokes += 1;
                    mask |= 1u16 << ((x - run) / 12);
                }
                run = 0;
            }
        }
        if widest >= 12 {
            broad += 1;
        }
        if strokes >= 5 && mask.count_ones() >= 3 && widest <= 10 {
            rows[y] = mask;
            first = first.min(y);
            last = y;
            if y == 0 || rows[y - 1] == 0 {
                bands += 1;
            }
        }
    }
    let colour = chroma
        .iter()
        .filter(|&&n| n.abs_diff(128) >= 18)
        .take(24)
        .count();
    let image = bright > W * H / 5 || broad >= 2 || colour >= 24;
    let kind = if image {
        Kind::Picture
    } else if bands >= 3 && last >= first + 16 {
        Kind::Lettering
    } else {
        Kind::Other
    };
    Description {
        rows,
        grid: grid.map(|sum| (sum / (16 * 12)) as u8),
        kind,
        blank: !image && bright < 8,
        theme: None,
    }
}

// FFmpeg downsizes the same decoded picture independently for each
// detector using its ordinary area filter. Stack the two products in
// a single packet so every descriptor shares one measured timestamp.
const STACK_BYTES: usize = W * (H + 24) * 3 / 2;

fn stacked(bytes: &[u8; STACK_BYTES]) -> Description {
    let mut sheet = [0; BYTES];
    let mut thumbnail = [0; PICTURE_BYTES];
    let (mut source, mut large, mut small) =
        (&bytes[..], &mut sheet[..], &mut thumbnail[..]);
    for divisor in [1, 2, 2] {
        let width = W / divisor;
        let count = width * (H / divisor);
        let (plane, remaining) = large.split_at_mut(count);
        plane.copy_from_slice(&source[..count]);
        source = &source[count..];
        large = remaining;
        for _ in 0..24 / divisor {
            let (row, remaining) = small.split_at_mut(32 / divisor);
            row.copy_from_slice(&source[..row.len()]);
            small = remaining;
            source = &source[width..];
        }
    }
    Description {
        theme: Some(Picture::read(&thumbnail)),
        ..describe(&sheet)
    }
}

fn ending_feature(
    duration: u64,
    input: &Input,
    data: &Frames<Description>,
) -> Option<Vec<u8>> {
    let edge = window(duration, Role::Ending, theme::WINDOW).ok()?;
    let i = data.times.partition_point(|&t| u64::from(t) < edge.start);
    let tick = SOUND_MS as u64;
    let first = edge
        .start
        .saturating_sub(u64::from(data.audio_start))
        .div_ceil(tick);
    if i >= data.times.len() || first as usize >= data.sound.len() {
        return None;
    }
    let data = Frames {
        times: data.times[i..].to_vec(),
        video: data.video[i..]
            .iter()
            .map(|v| v.theme)
            .collect::<Option<Vec<_>>>()?,
        video_end: data.video_end,
        audio_start: data.audio_start + (first * tick) as u32,
        sound: data.sound[first as usize..].to_vec(),
    };
    theme::encode(duration, Role::Ending, input, data).ok()
}

/// Score overlap after an upward displacement. A stationary sheet and a
/// rising roll make different predictions about the same rows.
fn similarity(a: &Description, b: &Description, dy: usize) -> u32 {
    let mut mass = 0;
    let mut shared = 0;
    for (&a, &b) in a.rows[dy..].iter().zip(&b.rows) {
        mass += (a | b).count_ones();
        shared += (a & b).count_ones();
    }
    100 * shared / mass.max(1)
}

struct Run {
    indices: Range<usize>,
    span: Range<u64>,
    kind: Kind,
}

fn runs(data: &Frames<Description>) -> Vec<Run> {
    let mut result = Vec::new();
    let mut start = 0;
    while start < data.video.len() {
        let kind = data.video[start].kind;
        let mut end = start + 1;
        while end < data.video.len()
            && data.video[end].kind == kind
            && data.times[end] - data.times[end - 1] <= 150
        {
            end += 1;
        }
        let stop =
            data.times.get(end).copied().map_or(data.video_end, |next| {
                let prior = data.times[end - 1];
                if next - prior <= 150 { next } else { prior + 1 }
            });
        result.push(Run {
            indices: start..end,
            span: u64::from(data.times[start])..u64::from(stop),
            kind,
        });
        start = end;
    }
    result
}

#[derive(PartialEq, Eq)]
enum Pattern {
    Roll,
    Cards,
    SingleCard,
    Unclear,
}

fn text_pattern(data: &Frames<Description>, run: &Run) -> Pattern {
    let mut prior = run.indices.start;
    let mut still = 0;
    let mut rising = 0;
    let mut pairs = 0;
    let mut different = false;
    for i in run.indices.clone() {
        if data.times[i] - data.times[prior] < 300 {
            continue;
        }
        let a = &data.video[prior];
        let b = &data.video[i];
        let stationary = similarity(a, b, 0);
        let best = (1..=12).map(|dy| similarity(a, b, dy)).max().unwrap_or(0);
        if best >= 48 && best > stationary + 12 {
            rising += 1;
        } else if stationary >= 80 {
            still += 1;
        }
        if similarity(&data.video[run.indices.start], b, 0) <= 45 {
            different = true;
        }
        pairs += 1;
        prior = i;
    }
    if pairs >= 6 && rising >= 3 && rising * 3 >= pairs {
        Pattern::Roll
    } else if pairs >= 4 && still * 3 >= pairs * 2 {
        if different {
            Pattern::Cards
        } else {
            Pattern::SingleCard
        }
    } else {
        Pattern::Unclear
    }
}

fn movement(data: &Frames<Description>, run: &Run) -> bool {
    let mut previous = run.indices.start;
    let mut changed = 0;
    for i in run.indices.clone() {
        if data.times[i] - data.times[previous] < 160 {
            continue;
        }
        let a = &data.video[previous].grid;
        let b = &data.video[i].grid;
        let diff = a.iter().zip(b).map(|(&x, &y)| u32::from(x.abs_diff(y)));
        if diff.clone().max().unwrap_or(0) >= 36 || diff.sum::<u32>() >= 140 {
            changed += 1;
        }
        previous = i;
    }
    changed >= 2
}

fn audio_end(data: &Frames<Description>) -> u64 {
    u64::from(data.audio_start) + (data.sound.len() * SOUND_MS) as u64
}

// A burst after a verified quiet interval breaks the visual hypothesis
// even over black. Music continuing across a cut cannot join the two rolls.
fn onsets(data: &Frames<Description>, end: u64) -> Vec<Range<u64>> {
    let tick = SOUND_MS as u64;
    let time =
        |i: usize| (u64::from(data.audio_start) + i as u64 * tick).min(end);
    let mut events = Vec::new();
    let mut quiet = 0;
    let mut start = None;
    let mut last = 0;
    for (i, sample) in data.sound.iter().enumerate() {
        if sample.audible() {
            if quiet >= 800 && start.is_none() {
                start = Some(i);
            }
            quiet = 0;
            last = i + 1;
        } else {
            quiet += tick;
            if quiet >= 500
                && let Some(first) = start.take()
            {
                events.push(time(first)..time(last));
            }
        }
    }
    if let Some(first) = start {
        events.push(time(first)..time(last));
    }
    events
}

fn quiet(data: &Frames<Description>, span: &Range<u64>) -> bool {
    let start = u64::from(data.audio_start);
    if start > span.start || audio_end(data) < span.end {
        return false;
    }
    let tick = SOUND_MS as u64;
    let first = ((span.start - start) / tick) as usize;
    let last = (span.end - start).div_ceil(tick) as usize;
    data.sound[first..last].iter().all(|s| !s.audible())
}

fn merged(mut spans: Vec<Range<u64>>) -> Vec<Range<u64>> {
    spans.sort_unstable_by_key(|span| span.start);
    let mut result: Vec<Range<u64>> = Vec::new();
    for span in spans {
        if span.is_empty() {
            continue;
        }
        if let Some(last) = result.last_mut()
            && last.end >= span.start
        {
            last.end = last.end.max(span.end);
        } else {
            result.push(span);
        }
    }
    result
}

/// Subtraction is deliberately exact. Even a single unclassified frame or
/// packet remains outside both adjacent proposals, irrespective of duration.
fn gaps(span: Range<u64>, blockers: &[Range<u64>]) -> Vec<Range<u64>> {
    let mut cursor = span.start;
    let mut result = Vec::new();
    for block in blockers {
        if block.end <= cursor {
            continue;
        }
        if block.start >= span.end {
            break;
        }
        if cursor < block.start {
            result.push(cursor..block.start);
        }
        cursor = block.end;
    }
    if cursor < span.end {
        result.push(cursor..span.end);
    }
    result
}

fn assess(
    input: &Input,
    data: &Frames<Description>,
    window: Range<u64>,
    duration: u64,
    named_credits: &[Range<u64>],
) -> Result<Tail, Error> {
    let periods = runs(data);
    let mut lettering = Vec::new();
    let mut card: Option<&Run> = None;
    for run in &periods {
        if run.kind != Kind::Lettering {
            continue;
        }
        match text_pattern(data, run) {
            Pattern::Roll | Pattern::Cards => lettering.push(run.span.clone()),
            Pattern::SingleCard => {
                // A series of different still cards may fade to black between
                // pages. Each page stays a separate block.
                if let Some(previous) = card
                    && run.span.start - previous.span.end <= 1_500
                    && similarity(
                        &data.video[previous.indices.start],
                        &data.video[run.indices.start],
                        0,
                    ) < 50
                {
                    if lettering.last() != Some(&previous.span) {
                        lettering.push(previous.span.clone());
                    }
                    lettering.push(run.span.clone());
                }
                card = Some(run);
            }
            Pattern::Unclear => {}
        }
    }
    lettering.sort_unstable_by_key(|span| span.start);
    let first = lettering.first().map_or(window.end, |span| span.start);
    let mut scenes = Vec::new();
    for run in &periods {
        if run.kind == Kind::Picture
            && run.span.start >= first
            && run.span.end - run.span.start >= 400
            && movement(data, run)
        {
            scenes.push(run.span.clone());
        }
    }
    let events = onsets(data, window.end);
    // A stylized credits chapter can contain a return to the story before
    // the first legible text. A picture or new sound in that unclassified
    // prefix is a veto only. Keep the chapter-only rule in the absence of
    // contrary evidence. Never relabel the preceding story as an extra.
    let mut uncertain = Vec::new();
    for chapter in named_credits {
        let prefix = chapter.start.max(window.start)..chapter.end.min(first);
        if prefix.is_empty() {
            continue;
        }
        let start = periods.partition_point(|p| p.span.end <= prefix.start);
        let picture = periods[start..]
            .iter()
            .take_while(|p| p.span.start < prefix.end)
            .any(|p| p.kind == Kind::Picture);
        let audible = events
            .iter()
            .any(|e| e.start < prefix.end && e.end > prefix.start);
        if picture || audible {
            uncertain.push(prefix);
        }
    }
    for event in &events {
        if event.start < first
            || !(240..=45_000).contains(&(event.end - event.start))
        {
            continue;
        }
        let at = data.times.partition_point(|&t| u64::from(t) < event.start);
        // Speech and effects can precede the first visible picture. A long
        // new song, a dubbing card or a tone alone is at most a veto.
        let blank = data.video.get(at).is_none_or(|v| v.blank);
        let begins_scene = scenes
            .iter()
            .any(|s| event.start <= s.start && s.start <= event.end);
        let tick =
            |t| ((t - u64::from(data.audio_start)) / SOUND_MS as u64) as usize;
        let changing = data.sound[tick(event.start)..tick(event.end)]
            .windows(2)
            .filter(|s| s[0].distance(&s[1]) > 30)
            .take(3)
            .count()
            >= 3;
        if begins_scene || (blank && changing) {
            scenes.push(event.clone());
        }
    }
    let scenes = merged(scenes);
    let mut blockers = events;
    blockers.extend(scenes.iter().cloned());
    let blockers = merged(blockers);
    let mut credits = Vec::new();
    for roll in lettering {
        for observed in gaps(roll, &blockers) {
            if observed.end - observed.start < 1_000 {
                continue;
            }
            let clipped = observed.start <= window.start + 150
                || (window.end < duration && observed.end + 150 >= window.end);
            let safe = interior(&observed, &data.times, 150).filter(|span| {
                !clipped
                    && !input.hdr
                    && input.single_mix
                    && (input.tracks.audio.is_none() || quiet(data, span))
            });
            credits.push(Credit { observed, safe });
        }
    }
    let mut classified = scenes.clone();
    classified.extend(credits.iter().map(|credit| credit.observed.clone()));
    uncertain.extend(gaps(first..window.end, &merged(classified)));
    let video_end = u64::from(data.video_end);
    if video_end < window.end {
        uncertain.push(video_end..window.end);
    }
    if input.tracks.audio.is_some() && audio_end(data) < window.end {
        uncertain.push(audio_end(data).max(window.start)..window.end);
    }
    let uncertain = merged(uncertain);
    if credits.len() + scenes.len() + uncertain.len() > MAX_PROPOSALS {
        return Err(Error::TooLarge);
    }
    Ok(Tail {
        tracks: input.tracks,
        credits,
        scenes,
        uncertain,
        coverage: u64::from(data.times[0])..video_end,
    })
}

/// Scan the smaller of ten minutes and the final third, even without peers.
/// If already inside a roll, inspect at most five more minutes before it.
/// Keep an explicit seam between the two independent decoder clocks.
pub(super) async fn analyze_tail(
    tools: &Tools,
    file: &File,
    duration_ms: u64,
    input: &Input,
    signature: bool,
    named_credits: &[Range<u64>],
) -> Result<(Tail, Option<Vec<u8>>), Error> {
    let mut extent = window(duration_ms, Role::Ending, INITIAL)?;
    let length = extent.end - extent.start;
    let signature =
        signature && input.tracks.audio.is_some() && length >= 40_000;
    if signature && length > theme::WINDOW {
        // Match the phase of standalone 20-ms audio records, including
        // files whose final third is a fractional number of seconds.
        extent.start += (length - theme::WINDOW) % SOUND_MS as u64;
    }
    let pass = |interval: Range<u64>, capture: bool| {
        let input = input.clone();
        let named = named_credits.to_vec();
        async move {
            let layout = decode::scale(W, H);
            let data = if capture {
                let small = decode::scale(32, 24);
                let graph = format!(
                    "split[roll][theme];[roll]{layout}[full];\
                [theme]{small},pad={W}:24:0:0[strip];\
                [full][strip]vstack=inputs=2:shortest=1"
                );
                decode::read::<STACK_BYTES, _>(
                    tools,
                    file,
                    input.tracks,
                    &interval,
                    &graph,
                    stacked,
                )
                .await?
            } else {
                decode::read::<BYTES, _>(
                    tools,
                    file,
                    input.tracks,
                    &interval,
                    &layout,
                    describe,
                )
                .await?
            };
            tokio::task::spawn_blocking(move || {
                let tail =
                    assess(&input, &data, interval, duration_ms, &named)?;
                let feature = if capture {
                    ending_feature(duration_ms, &input, &data)
                } else {
                    None
                };
                Ok::<_, Error>((tail, feature))
            })
            .await
            .map_err(|_| Error::Failed)?
        }
    };
    let (tail, feature) = pass(extent.clone(), signature).await?;
    let extended = window(duration_ms, Role::Ending, EXTENDED)?;
    // A fractional-tick adjustment for the shared soundtrack is not
    // evidence of an earlier roll. Don't open a second decoder for it.
    if extended.start + 1_000 >= extent.start
        || tail
            .credits
            .first()
            .is_none_or(|block| block.observed.start > extent.start + 150)
    {
        return Ok((tail, feature));
    }
    let (mut earlier, _) = pass(extended.start..extent.start, false).await?;
    if earlier.coverage.end < tail.coverage.start {
        earlier
            .uncertain
            .push(earlier.coverage.end..tail.coverage.start);
    }
    earlier.coverage.end = tail.coverage.end;
    earlier.credits.extend(tail.credits);
    earlier.scenes.extend(tail.scenes);
    earlier.uncertain.extend(tail.uncertain);
    earlier.uncertain = merged(earlier.uncertain);
    if earlier.credits.len() + earlier.scenes.len() + earlier.uncertain.len()
        > MAX_PROPOSALS
    {
        return Err(Error::TooLarge);
    }
    Ok((earlier, feature))
}
