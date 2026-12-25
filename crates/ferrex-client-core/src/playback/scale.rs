//! The qualities of a film along a line, from few bits a second to many, with
//! what the connection carries. The viewer chooses one there, and sees why
//! the film plays as it does.

use super::FilmQuality;
use ferrex_api_types::types::playback::names;

/// A line of a thousand parts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilmScale {
    /// The original last.
    pub steps: Vec<FilmStep>,
    pub connection: Option<FilmSpeed>,
    /// Auto unless the viewer chose one of them.
    pub chosen: FilmQuality,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmStep {
    pub quality: FilmQuality,
    /// `1080p`, `Original`.
    pub name: String,
    /// What the original is: `4K HDR`.
    pub about: Option<String>,
    /// Megabits a second: `10`. Absent where the file does not say.
    pub rate: Option<String>,
    pub at: u32,
    /// What the viewer sees now is this, or closest to it. A picture made
    /// anew as large as the original is none of them.
    pub plays: bool,
}

/// What the connection carries. Whatever lies beyond it does not get through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmSpeed {
    /// `18 Mb/s`.
    pub rate: String,
    pub at: u32,
    /// Where that can be written without covering the rates of the steps.
    /// Absent beyond all of them, where it does not matter.
    pub label_at: Option<u32>,
}

/// Where the first and the last step are.
const ENDS: [f64; 2] = [110.0, 920.0];
/// Steps closer than this could not be read.
const CLOSEST: f64 = 160.0;
/// As far from a step as its rate and that of the connection need.
const BESIDE: f64 = CLOSEST / 2.0;

/// What a film can be chosen as.
#[derive(Debug, Clone, Default)]
pub(super) struct Offer {
    pub qualities: Vec<FilmQuality>,
    /// What the original is.
    pub original: Option<String>,
    /// Lines of its picture.
    pub height: Option<u32>,
    /// Bits a second of the original.
    pub bit_rate: Option<u64>,
    /// Lines of the picture that the server makes. Absent for the original.
    pub lines: Option<u32>,
}

impl Offer {
    /// `size` is what the player shows, where it moves between qualities by
    /// itself. None where there is nothing to choose.
    pub(super) fn scale(
        &self,
        size: Option<(u32, u32)>,
        speed: Option<u64>,
        chosen: FilmQuality,
    ) -> Option<FilmScale> {
        let mut steps = Vec::new();
        let reduced = self.qualities.iter().rev();
        for (quality, limits) in
            reduced.filter_map(|one| Some((*one, one.limits()?)))
        {
            steps.push((quality, limits.height, limits.bit_rate));
        }
        if steps.is_empty() && self.lines.is_none() {
            return None;
        }
        // It needs the most of all, even if the file does not say how much.
        let most = steps.last().map_or(1, |(.., rate)| rate * 2);
        let original = self.bit_rate.unwrap_or(most).max(1);
        let lines = self.lines.map(|made| size.map_or(made, names::lines));
        let plays = lines.map_or(Some(FilmQuality::Original), |lines| {
            let whole = self.height.map(|own| (FilmQuality::Original, own));
            let reduced = steps.iter().map(|one| (one.0, one.1));
            // Of two alike the first: what is made anew is not the original.
            let nearest = reduced
                .chain(whole)
                .min_by_key(|(_, height)| height.abs_diff(lines))?;
            Some(nearest.0).filter(|one| *one != FilmQuality::Original)
        });

        let mut rates = steps.iter().map(|step| step.2).collect::<Vec<_>>();
        rates.push(original);
        let places = places(&rates);
        let connection = speed.map(|speed| {
            let at = between(&rates, &places, speed);
            let next = places.iter().position(|place| *place > at);
            let label = next.map(|next| {
                let last = next.checked_sub(1).map(|last| places[last]);
                let from = last.map_or(0.0, |last| last + BESIDE);
                at.clamp(from, places[next] - BESIDE)
            });
            FilmSpeed {
                rate: names::rate(speed),
                at: at.round() as u32,
                label_at: label.map(|label| label.round() as u32),
            }
        });
        let megabits = |bits| Some(names::megabits(bits));
        let mut steps = steps
            .into_iter()
            .map(|(quality, height, rate)| FilmStep {
                quality,
                name: names::size(height),
                about: None,
                rate: megabits(rate),
                at: 0,
                plays: plays == Some(quality),
            })
            .collect::<Vec<_>>();
        steps.push(FilmStep {
            quality: FilmQuality::Original,
            name: "Original".into(),
            about: self.original.clone(),
            rate: self.bit_rate.and_then(megabits),
            at: 0,
            plays: plays == Some(FilmQuality::Original),
        });
        for (step, place) in steps.iter_mut().zip(&places) {
            step.at = place.round() as u32;
        }
        Some(FilmScale {
            steps,
            connection,
            chosen,
        })
    }
}

/// The more one needs than the one before, the further it is from it.
fn places(rates: &[u64]) -> Vec<f64> {
    let [first, last] = ENDS;
    let farther =
        |pair: &[u64]| (pair[1] as f64 / pair[0] as f64).max(1.0).ln();
    let all = rates.windows(2).map(farther).sum::<f64>().max(f64::EPSILON);
    let gaps = rates.len() as f64 - 1.0;
    let free = last - first - gaps * CLOSEST;
    let mut place = if gaps > 0.0 { first } else { last };
    let mut places = vec![place];
    for pair in rates.windows(2) {
        place += CLOSEST + free * farther(pair) / all;
        places.push(place);
    }
    places
}

/// Where a rate belongs that is none of the steps.
fn between(rates: &[u64], places: &[f64], rate: u64) -> f64 {
    let after = rates.partition_point(|one| *one <= rate);
    let share = |from: u64, to: u64| {
        let all = (to as f64 / from as f64).ln().max(f64::EPSILON);
        (rate.max(1) as f64 / from as f64).ln() / all
    };
    if after == 0 {
        return places[0] * rate as f64 / rates[0] as f64;
    }
    let (from, place) = (rates[after - 1], places[after - 1]);
    if after == rates.len() {
        return place + (1000.0 - place) * (1.0 - from as f64 / rate as f64);
    }
    place + (places[after] - place) * share(from, rates[after])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(bit_rate: Option<u64>) -> Offer {
        Offer {
            qualities: vec![
                FilmQuality::Original,
                FilmQuality::P1080,
                FilmQuality::P720,
                FilmQuality::P480,
            ],
            original: Some("4K HDR".into()),
            height: Some(2160),
            bit_rate,
            lines: None,
        }
    }

    fn places(scale: &FilmScale) -> Vec<u32> {
        scale.steps.iter().map(|step| step.at).collect()
    }

    #[test]
    fn a_slow_connection_shows_why_the_film_is_smaller() {
        let mut offer = offer(Some(62_000_000));
        let auto = FilmQuality::Auto;
        let scale = offer.scale(None, None, auto).unwrap();
        let names = scale.steps.iter().map(|step| step.name.as_str());
        let names = names.collect::<Vec<_>>();
        assert_eq!(names, ["480p", "720p", "1080p", "Original"]);
        let rates = scale.steps.iter().map(|step| step.rate.as_deref());
        let rates = rates.map(Option::unwrap).collect::<Vec<_>>();
        assert_eq!(rates, ["1.5", "4", "10", "62"]);
        assert_eq!(scale.connection, None);
        assert!(scale.steps[3].plays);

        offer.lines = Some(1080);
        let speed = Some(18_000_000);
        let scale = offer.scale(None, speed, auto).unwrap();
        let connection = scale.connection.as_ref().unwrap();
        assert_eq!(connection.rate, "18 Mb/s");
        let plays = scale.steps.iter().position(|step| step.plays);
        assert_eq!(plays, Some(2));
        let at = places(&scale);
        assert!(at.is_sorted() && at[0] == 110 && at[3] == 920, "{at:?}");
        assert!(at.windows(2).all(|two| two[1] - two[0] >= 160), "{at:?}");
        assert!((at[2]..at[3]).contains(&connection.at), "{connection:?}");
        assert_eq!(connection.label_at, Some(connection.at));

        // An app that moves between them says where it is.
        let size = Some((1280, 536));
        let chosen = FilmQuality::P1080;
        let scale = offer.scale(size, None, chosen).unwrap();
        assert!(scale.steps[1].plays);
        assert_eq!(scale.chosen, chosen);
    }

    #[test]
    fn a_film_made_anew_in_full_is_shown_as_what_it_is() {
        let auto = FilmQuality::Auto;
        let all = offer(None).qualities;
        // Smaller qualities that would take more than the original are not
        // offered.
        for (height, offered, plays) in
            [(720, 0, None), (720, 1, None), (1080, 3, Some(2))]
        {
            let mut qualities = vec![FilmQuality::Original];
            qualities.extend(&all[all.len() - offered..]);
            let offer = Offer {
                qualities,
                height: Some(height),
                lines: Some(height),
                ..offer(Some(12_000_000))
            };
            let scale = offer.scale(None, None, auto).unwrap();
            assert_eq!(scale.steps.len(), offered + 1);
            let shown = scale.steps.iter().position(|step| step.plays);
            assert_eq!(shown, plays, "{height}: {scale:?}");
        }
    }

    #[test]
    fn a_speed_beyond_every_step_stays_on_the_line() {
        let offer = offer(Some(12_000_000));
        let connection = |speed| {
            let scale = offer.scale(None, Some(speed), FilmQuality::Auto);
            scale.unwrap().connection.unwrap()
        };
        let speeds = [1, 700_000, 20_000_000, 9_000_000_000];
        let ends = speeds.map(connection);
        let at = ends.each_ref().map(|one| one.at);
        assert!(at.is_sorted() && at[1] < 110 && at[2] > 920, "{at:?}");
        assert_eq!((at[0], at[3]), (0, 1000));
        let labels = ends.map(|one| one.label_at);
        assert_eq!(labels, [Some(0), Some(30), None, None]);
    }

    #[test]
    fn the_speed_never_covers_the_rate_of_a_step() {
        let offer = offer(Some(12_000_000));
        for speed in [1_510_000, 3_990_000, 4_010_000, 11_900_000] {
            let scale = offer.scale(None, Some(speed), FilmQuality::Auto);
            let scale = scale.unwrap();
            let label = scale.connection.as_ref().unwrap().label_at.unwrap();
            let near = places(&scale).into_iter().map(|at| at.abs_diff(label));
            assert!(near.min() >= Some(79), "{speed}: {scale:?}");
        }
    }

    #[test]
    fn a_file_that_says_little_can_be_chosen_all_the_same() {
        let auto = FilmQuality::Auto;
        let scale = offer(None).scale(None, None, auto).unwrap();
        assert_eq!(scale.steps[3].rate, None);
        assert_eq!(places(&scale).last(), Some(&920));
        assert_eq!(Offer::default().scale(None, None, auto), None);
    }
}
