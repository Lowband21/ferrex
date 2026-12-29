//! Puts decisions about titles into words.

use ferrex_console::{clock::many, health::number};
use ferrex_core::domain::scan::{
    actors::provider::{
        decision::{Candidate, Decision, Reason},
        evidence::{Fit, ProviderId, Said, Source, Subject, Told},
    },
    trailers::{LONGEST, is_likely_extra},
};
use ferrex_transcode::language;

/// `The Fall (2006)`.
pub fn titled(name: &str, year: Option<i32>) -> String {
    match year {
        Some(year) => format!("{name} ({year})"),
        None => name.to_owned(),
    }
}

fn title(candidate: &Candidate) -> String {
    titled(&candidate.title, candidate.year.map(i32::from))
}

/// What one is called, and what several are.
fn noun(subject: Subject) -> (&'static str, &'static str) {
    match subject {
        Subject::Film => ("film", "films"),
        Subject::Series => ("series", "series"),
    }
}

/// How many titles fit the name equally well.
fn fitting(decision: &Decision) -> usize {
    let fits = |one: &&Candidate| {
        matches!(one.fits.title, Fit::Same | Fit::Close)
            && one.fits.year != Fit::Different
    };
    decision.candidates.iter().filter(fits).count().max(2)
}

/// The film that somebody had chosen for another file in its folder.
fn earlier(decision: &Decision) -> Option<String> {
    let mut ids = decision.said.ids.iter();
    let id = ids.find(|id| id.from == Source::Somebody)?;
    let number = decision.said.title_of(&id.value)?;
    let mut candidates = decision.candidates.iter();
    let known = candidates.find(|one| one.tmdb_id == number);
    Some(known.map_or_else(|| "another film".into(), title))
}

/// How long a film file is, and the film that it was taken for.
fn lengths(decision: &Decision) -> Option<(u32, Option<u32>)> {
    let is = decision.said.minutes;
    let is = is.filter(|_| decision.subject == Subject::Film)?;
    Some((is, decision.choice().and_then(minutes)))
}

/// Whether a file is so short that it can be a trailer. Nobody knows of some
/// films how long they are.
pub fn may_be_trailer(decision: &Decision) -> bool {
    lengths(decision).is_some_and(|(is, film)| match film {
        Some(film) => is_likely_extra(is, film),
        None => is <= LONGEST,
    })
}

/// Whether nothing but the length speaks against the title of such a file.
fn is_much_too_short(decision: &Decision) -> bool {
    lengths(decision)
        .and_then(|(is, film)| Some(is_likely_extra(is, film?)))
        .unwrap_or_default()
}

/// Why something waits, in a few words.
pub fn why(decision: &Decision) -> String {
    let Some(reason) = decision.reasons.first() else {
        return "Nobody is sure about it".into();
    };
    let words = match reason {
        Reason::SeveralFit => {
            let (count, (_, many)) =
                (number(fitting(decision)), noun(decision.subject));
            return format!("{count} {many} have this title");
        }
        Reason::IdDiffers | Reason::TitleDiffers | Reason::YearDiffers => {
            if let Some(chosen) = decision.choice() {
                return format!("Listed as {}", title(chosen));
            }
            "Listed as something else"
        }
        Reason::NamesDiffer => "File and folder disagree",
        Reason::NothingFound => "Nothing found",
        Reason::NothingFits => "Nothing fits",
        Reason::NameCutShort => "Name was cut short",
        Reason::NameSaysNothing => "Not a film or episode",
        Reason::NoTitle => "No title in its name",
        Reason::UnknownId => "Its number does not exist",
        Reason::IdsConflict if earlier(decision).is_some() => {
            "Another film was chosen before"
        }
        Reason::IdsConflict => "Its numbers disagree",
        Reason::TitleOnly => "Only the title fits",
        Reason::LengthDiffers if is_much_too_short(decision) => {
            "Looks like a trailer"
        }
        Reason::LengthDiffers => "The length does not fit",
        Reason::SpokenDiffers => "The language does not fit",
        Reason::TitleAndLength | Reason::NearYear | Reason::OtherTitle => {
            "Not everything fits"
        }
    };
    words.into()
}

/// What happened, in one or two sentences. `program` is what people call the
/// one that brought the file.
pub fn story(decision: &Decision, program: Option<&str>) -> String {
    let program = program.unwrap_or("A program");
    let sentences = decision.reasons.iter().take(2);
    let sentences =
        sentences.map(|reason| sentence(decision, *reason, program));
    sentences.collect::<Vec<_>>().join(" ")
}

fn sentence(decision: &Decision, reason: Reason, program: &str) -> String {
    let subject = decision.subject;
    let (one, many) = noun(subject);
    let said = decision.said.title().unwrap_or_default();
    let chosen = decision.choice();
    let listed = chosen.map_or_else(|| "this title".into(), title);
    match reason {
        Reason::SeveralFit => {
            let all = match fitting(decision) {
                2 => format!("Both {many} fit"),
                count => format!("{} {many} fit", number(count)),
            };
            format!(
                "{all} the name equally well, so Ferrex asked instead of \
                 guessing."
            )
        }
        Reason::NamesDiffer => {
            format!("The file is named after another {one} than its folder.")
        }
        Reason::NothingFound => {
            format!("TMDB has no {one} with a name like this.")
        }
        Reason::NothingFits => match decision.said.year() {
            Some(year) => format!(
                "TMDB has similar names, but no {one} from {year} with this \
                 title."
            ),
            None => {
                format!("TMDB has similar names, but no {one} with this title.")
            }
        },
        Reason::NameCutShort => {
            let longer = decision.candidates.first().map(title);
            let longer = longer.unwrap_or_else(|| format!("Some {one}"));
            format!(
                "The name seems to end too early. {longer} begins like this."
            )
        }
        Reason::NameSaysNothing => "The name does not say what it is, only \
                                    that it belongs to something else."
            .into(),
        Reason::NoTitle => "There is no title in its name.".into(),
        Reason::UnknownId => {
            "The number given for it does not exist at TMDB.".into()
        }
        Reason::IdsConflict => match earlier(decision) {
            Some(earlier) => format!(
                "{program} brought it as {listed}, but somebody had chosen \
                 {earlier} for this folder."
            ),
            None if chosen.is_some() => format!(
                "{program} brought it as {listed}, but another number given \
                 for it belongs to a different title."
            ),
            None => {
                "The numbers given for it belong to different titles.".into()
            }
        },
        Reason::TitleOnly => format!(
            "The name does not say the year, and other {many} can have the \
             same title."
        ),
        Reason::IdDiffers => format!(
            "The number given for it is of another title than {listed}."
        ),
        Reason::TitleDiffers => {
            format!("The name says {said}, but it is listed as {listed}.")
        }
        Reason::YearDiffers => match decision.said.year() {
            Some(year) => {
                format!("The name says {year}, but it is listed as {listed}.")
            }
            None => format!("The year of {listed} does not fit."),
        },
        Reason::LengthDiffers => {
            let both = decision.said.minutes.zip(chosen.and_then(minutes));
            let Some((is, should)) = both else {
                return format!("The length of {listed} does not fit.");
            };
            let extra = if is_much_too_short(decision) {
                " It is probably a trailer or another extra."
            } else {
                ""
            };
            let is = long(is);
            match subject {
                Subject::Film => format!(
                    "The file is {is} long, but {listed} takes {should}.\
                     {extra}"
                ),
                Subject::Series => format!(
                    "An episode is {is} long, but in {listed} it takes \
                     {should}."
                ),
            }
        }
        Reason::SpokenDiffers => {
            let is = list(&languages(&decision.said.spoken));
            let chosen = chosen.map(spoken).unwrap_or_default();
            format!(
                "People speak {is} in it, but in {listed} they speak {}.",
                list(&chosen)
            )
        }
        Reason::TitleAndLength => {
            "The name does not say the year, but the length fits.".into()
        }
        Reason::NearYear => "The year is one off.".into(),
        Reason::OtherTitle => {
            format!("Elsewhere, {listed} is called {said}.")
        }
    }
}

fn minutes(candidate: &Candidate) -> Option<u32> {
    candidate.minutes.filter(|minutes| *minutes > 0)
}

/// `117 minutes`.
fn long(minutes: u32) -> String {
    match minutes {
        0 => "less than a minute".into(),
        some => many(some.into(), "minute", "minutes"),
    }
}

/// What is spoken in a title, or else the language that it was made in.
pub fn spoken(candidate: &Candidate) -> Vec<String> {
    match candidate.spoken.as_slice() {
        [] => languages(candidate.language.as_slice()),
        some => languages(some),
    }
}

/// What people call these languages.
pub fn languages(codes: &[String]) -> Vec<String> {
    let name = |code: &String| {
        language::english(code).unwrap_or_else(|| code.to_uppercase())
    };
    codes.iter().map(name).collect()
}

/// `English, French and German`.
fn list(names: &[String]) -> String {
    match names {
        [] => "something else".into(),
        [only] => only.clone(),
        [some @ .., last] => format!("{} and {last}", some.join(", ")),
    }
}

/// What speaks for one of the titles beside its name.
pub fn hint(decision: &Decision) -> Option<String> {
    let all = &decision.candidates;
    // It has to fit one of them alone.
    let points_to = |fit: fn(&Candidate) -> Fit| {
        let mut same = all.iter().filter(|one| fit(one) == Fit::Same);
        let first = same.next()?;
        same.next().is_none().then_some(first)
    };
    if all.len() < 2 {
        return None;
    }
    let length = points_to(|one| one.fits.length);
    let spoken = points_to(|one| one.fits.spoken);
    let (what, to) = match (length, spoken) {
        (Some(length), Some(spoken)) if length.tmdb_id == spoken.tmdb_id => {
            ("Length and language point", length)
        }
        (Some(length), _) => ("The length points", length),
        (None, Some(spoken)) => ("The language points", spoken),
        (None, None) => return None,
    };
    let same_year = all.iter().filter(|one| one.year == to.year);
    let to = match to.year {
        Some(year) if same_year.count() == 1 => year.to_string(),
        _ => title(to),
    };
    Some(format!("{what} to {to}"))
}

/// The title that can be taken without a closer look, if there is one.
pub fn best(decision: &Decision) -> Option<&Candidate> {
    // If two names disagree, each title fits one of them, and only the length
    // can tell which one is right.
    let disagree = decision.reasons.contains(&Reason::NamesDiffer);
    let mut all = decision.candidates.iter().filter(|one| {
        let fits = one.fits;
        let year = if disagree { Fit::Unknown } else { fits.year };
        let may_be = matches!(fits.title, Fit::Same | Fit::Close)
            && [year, fits.length, fits.spoken]
                .iter()
                .all(|fit| *fit != Fit::Different);
        let is_told_apart = fits.length == Fit::Same
            || fits.title == Fit::Same && year == Fit::Same;
        may_be && is_told_apart
    });
    let first = all.next()?;
    all.next().is_none().then_some(first)
}

/// The name of [`best`].
pub fn best_name(decision: &Decision) -> Option<String> {
    best(decision).map(title)
}

/// `TMDB 14784 in the NFO file`. `program` is what people call the one that
/// brought the file.
pub fn note(
    program: Option<&str>,
    said: &Said,
    id: &Told<ProviderId>,
) -> String {
    let number = match &id.value {
        ProviderId::Tmdb(number) => format!("TMDB {number}"),
        ProviderId::Imdb(number) => format!("IMDb {number}"),
        ProviderId::Tvdb(number) => format!("TVDB {number}"),
    };
    let place = match id.from {
        Source::Name => "the name of the file",
        Source::Folder => "the name of the folder",
        Source::Nfo => "the NFO file",
        Source::Ferrex => "the .ferrex.json file",
        Source::Plexmatch => ".plexmatch",
        Source::Program => program.unwrap_or("the program that brought it"),
        Source::Somebody => "an earlier choice",
    };
    let unknown = if said.is_unknown(&id.value) {
        " (unknown to TMDB)"
    } else {
        ""
    };
    format!("{number} in {place}{unknown}")
}

/// A name that any disk can have, and that a scan reads as this title.
pub fn folder_name(name: &str, year: Option<i32>) -> String {
    let mut safe = String::with_capacity(name.len());
    for letter in name.chars() {
        match letter {
            ':' => safe.push_str(" -"),
            '/' | '\\' | '|' => safe.push('-'),
            '"' | '<' | '>' | '?' | '*' => {}
            letter if letter.is_control() => {}
            letter => safe.push(letter),
        }
    }
    let safe = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    titled(safe.trim_end_matches(['.', ' ']), year)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::{
        domain::scan::actors::provider::{
            choice::How,
            decision::{Fits, Grade},
        },
        types::LibraryId,
    };

    #[test]
    fn catalog_profile_review_names_local_release_evidence() {
        let id = Told {
            from: Source::Ferrex,
            value: ProviderId::Tmdb(17),
        };
        assert_eq!(
            note(None, &Said::default(), &id),
            "TMDB 17 in the .ferrex.json file"
        );
    }

    fn film(tmdb_id: u64, year: u16, minutes: u32, length: Fit) -> Candidate {
        Candidate {
            tmdb_id,
            title: "The Fall".into(),
            year: Some(year),
            minutes: Some(minutes),
            language: Some("en".into()),
            fits: Fits {
                title: Fit::Same,
                length,
                ..Fits::default()
            },
            ..Candidate::default()
        }
    }

    fn decision(reasons: &[Reason], candidates: Vec<Candidate>) -> Decision {
        let from = Source::Folder;
        Decision {
            library_id: LibraryId::new(),
            subject: Subject::Film,
            path: "/films/The Fall/film.mkv".into(),
            media_id: None,
            said: Said {
                title: Some(Told {
                    value: "The Fall".into(),
                    from,
                }),
                minutes: Some(117),
                spoken: vec!["fr".into()],
                ..Said::default()
            },
            chosen: None,
            how: How::Tie,
            grade: Grade::Unmatched,
            reasons: reasons.to_vec(),
            candidates,
            measured: true,
            compared: true,
        }
    }

    #[test]
    fn a_tie_is_told_with_what_speaks_for_one_of_them() {
        let films = vec![
            film(14784, 2006, 117, Fit::Same),
            film(621191, 2019, 7, Fit::Different),
        ];
        let mut tie = decision(&[Reason::SeveralFit], films);
        assert_eq!(why(&tie), "Two films have this title");
        assert_eq!(
            story(&tie, None),
            "Both films fit the name equally well, so Ferrex asked instead \
             of guessing."
        );
        let hint_of = |tie: &Decision| hint(tie).unwrap_or_default();
        assert_eq!(hint_of(&tie), "The length points to 2006");
        assert_eq!(best_name(&tie).as_deref(), Some("The Fall (2006)"));

        tie.candidates[1].year = Some(2006);
        assert_eq!(hint_of(&tie), "The length points to The Fall (2006)");
        tie.candidates[1].fits.length = Fit::Same;
        assert_eq!((hint(&tie), best_name(&tie)), (None, None));
        tie.candidates.push(film(3, 1999, 90, Fit::Different));
        assert_eq!(why(&tie), "Three films have this title");
    }

    #[test]
    fn the_length_tells_which_of_two_names_is_right() {
        // The folder says 2006 and the file 2019.
        let films = |older, newer| {
            let mut films = vec![
                film(14784, 2006, 117, older),
                film(621191, 2019, 7, newer),
            ];
            films[0].fits.year = Fit::Same;
            films[1].fits.year = Fit::Different;
            films
        };
        let unknown = films(Fit::Unknown, Fit::Unknown);
        let mut tie = decision(&[Reason::NamesDiffer], unknown);
        assert_eq!(why(&tie), "File and folder disagree");
        assert_eq!(
            story(&tie, None),
            "The file is named after another film than its folder."
        );
        assert_eq!(best_name(&tie), None);
        for (older, newer, expected) in [
            (Fit::Same, Fit::Different, "The Fall (2006)"),
            (Fit::Different, Fit::Same, "The Fall (2019)"),
        ] {
            tie.candidates = films(older, newer);
            assert_eq!(best_name(&tie).as_deref(), Some(expected));
        }
    }

    #[test]
    fn a_doubt_names_what_does_not_fit() {
        use Reason::*;
        let short = vec![film(621191, 2019, 7, Fit::Different)];
        for (reason, few, sentence) in [
            (
                LengthDiffers,
                "The length does not fit",
                "The file is 117 minutes long, but The Fall (2019) takes 7.",
            ),
            (
                SpokenDiffers,
                "The language does not fit",
                "People speak French in it, but in The Fall (2019) they \
                 speak English.",
            ),
            (
                TitleDiffers,
                "Listed as The Fall (2019)",
                "The name says The Fall, but it is listed as The Fall (2019).",
            ),
            (
                TitleOnly,
                "Only the title fits",
                "The name does not say the year, and other films can have \
                 the same title.",
            ),
            (
                IdsConflict,
                "Its numbers disagree",
                "A program brought it as The Fall (2019), but another \
                 number given for it belongs to a different title.",
            ),
        ] {
            let mut doubt = decision(&[reason], short.clone());
            doubt.chosen = Some(621191);
            assert_eq!(
                (why(&doubt).as_str(), story(&doubt, None)),
                (few, sentence.to_owned())
            );
            assert_eq!(best(&doubt), None);
        }
    }

    #[test]
    fn a_file_that_is_much_too_short_looks_like_a_trailer() {
        let whole = film(14784, 2006, 117, Fit::Different);
        let mut doubt = decision(&[Reason::LengthDiffers], vec![whole]);
        doubt.chosen = Some(14784);
        let extra = " It is probably a trailer or another extra.";
        for (minutes, long, few, extra) in [
            (0, "less than a minute", "Looks like a trailer", extra),
            (1, "1 minute", "Looks like a trailer", extra),
            (60, "60 minutes", "The length does not fit", ""),
        ] {
            doubt.said.minutes = Some(minutes);
            assert_eq!(why(&doubt), few);
            let sentence = format!(
                "The file is {long} long, but The Fall (2006) takes 117.{extra}"
            );
            assert_eq!(story(&doubt, None), sentence);
            assert_eq!(may_be_trailer(&doubt), minutes < 60);
        }
        // Nobody knows which film it belongs to, or how long that is.
        doubt.chosen = None;
        for (minutes, expected) in [(None, false), (Some(4), true)] {
            doubt.said.minutes = minutes;
            assert_eq!(may_be_trailer(&doubt), expected);
        }
        doubt.subject = Subject::Series;
        assert!(!may_be_trailer(&doubt));
    }

    #[test]
    fn an_earlier_choice_has_a_name_once_somebody_has_asked_for_it() {
        let brought = film(621191, 2019, 7, Fit::Unknown);
        let mut doubt = decision(&[Reason::IdsConflict], vec![brought]);
        doubt.chosen = Some(621191);
        let (value, from) = (ProviderId::Tmdb(14784), Source::Somebody);
        doubt.said.ids.push(Told { value, from });
        assert_eq!(why(&doubt), "Another film was chosen before");
        assert_eq!(
            story(&doubt, Some("Film finder")),
            "Film finder brought it as The Fall (2019), but somebody had \
             chosen another film for this folder."
        );
        doubt.candidates.push(film(14784, 2006, 117, Fit::Unknown));
        assert_eq!(
            story(&doubt, Some("Film finder")),
            "Film finder brought it as The Fall (2019), but somebody had \
             chosen The Fall (2006) for this folder."
        );
    }

    #[test]
    fn a_number_is_noted_with_who_gave_it() {
        let gone = ProviderId::Tmdb(5);
        let mut said = Said::default();
        said.add_hint(vec![gone.clone(), ProviderId::Tvdb(78107)]);
        said.looked_up = vec![(gone, None)];
        let by = Some("Series finder");
        let notes = said.ids.iter().map(|id| note(by, &said, id));
        assert_eq!(
            notes.collect::<Vec<_>>(),
            [
                "TMDB 5 in Series finder (unknown to TMDB)",
                "TVDB 78107 in Series finder"
            ]
        );
        // Nobody knows any more which one it was.
        assert_eq!(
            note(None, &said, &said.ids[1]),
            "TVDB 78107 in the program that brought it"
        );
    }

    #[test]
    fn a_folder_can_have_the_name_on_every_disk() {
        for (name, folder) in [
            ("The Fall", "The Fall (2017)"),
            ("Alien: Covenant", "Alien - Covenant (2017)"),
            ("Face/Off", "Face-Off (2017)"),
            ("What If...?", "What If (2017)"),
        ] {
            assert_eq!(folder_name(name, Some(2017)), folder);
        }
    }
}
