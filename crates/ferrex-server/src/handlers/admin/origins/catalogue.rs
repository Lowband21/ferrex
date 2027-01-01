//! What a source lists, what of it comes in, and why the rest does not.
//!
//! A preview gets its rules with the question. So it says what the server
//! would do, by the same code, and there is nothing to take back afterwards.

use super::{Answer, answer, gone, in_one, said};
use crate::{
    handlers::admin::review::Search,
    infra::{
        app_state::AppState,
        errors::{AppError, AppResult},
        origins::{cover, take},
        review::{self, art},
    },
};
use axum::{
    Extension, Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, NaiveTime, TimeDelta, Utc};
use ferrex_console::{
    origins::{
        About, Asked, AskedPart, Comparison, Decided, Decision, Doubt, Here,
        Language, Likely, Many, Numbers, Offer, Often, Only, Overview, Part,
        Person, Plays, Preview, Rule, Section, Side, Standing, Title, Unsure,
        Waits, Watched, Why,
    },
    review::Candidate,
};
use ferrex_core::{
    database::repositories::origins::{
        self,
        catalogue::{self, Known, Listed, PAGE, Stage},
        offers, overview, rules, taken, titles,
    },
    domain::{
        scan::actors::provider::{
            doubt::{self, Evidence},
            evidence::{ProviderId, Said, Source, Subject, Told},
        },
        server_changes::{Author, Change, Target},
        users::user::User,
    },
    error::MediaError,
    types::LibraryId,
};
use ferrex_sources::{name::language, offer::SectionOf};
use futures::future::join_all;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Days that an overview looks back, today being the last of them.
pub(in crate::handlers::admin) const DAYS: usize = 30;
/// Posters that fill the widest screen.
const SHELF: i64 = 60;
/// Unclear titles that an overview shows.
const GLANCE: usize = 8;

/// Where the reader is.
#[derive(Debug, Deserialize)]
pub struct Place {
    /// Minutes that their clock is ahead of UTC.
    #[serde(default)]
    ahead: i32,
}

impl Place {
    /// When the day began there, and the first of the [`DAYS`].
    pub(in crate::handlers::admin) fn days(
        &self,
        now: DateTime<Utc>,
    ) -> [DateTime<Utc>; 2] {
        let ahead = self.ahead.clamp(-14 * 60, 14 * 60);
        let ahead = TimeDelta::minutes(ahead.into());
        let day = (now + ahead).date_naive();
        let today = day.and_time(NaiveTime::MIN).and_utc() - ahead;
        [today, today - TimeDelta::days(DAYS as i64 - 1)]
    }
}

pub(in crate::handlers::admin) fn watched(all: overview::Watched) -> Watched {
    let titles = all.titles.into_iter().map(|one| Often {
        title: title(one.title),
        times: one.times,
    });
    Watched {
        days: all.days,
        people: all.people,
        titles: titles.collect(),
    }
}

/// What a source brings, and what people watch from it.
pub async fn overview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Query(place): Query<Place>,
) -> Answer<Overview> {
    let pool = state.postgres().pool().clone();
    let (pool, reader) = (&pool, user.id);
    let origin = origins::find(pool, id).await?.ok_or_else(gone)?;
    let [today, since] = place.days(Utc::now());
    let rules = rules::all(pool, id).await?;
    let is_away = !origin.enabled || origin.trouble.is_some();
    let waits = async {
        if !is_away {
            return Ok(None);
        }
        overview::waits(pool, id, reader, SHELF).await.map(Some)
    };
    let (newest, came_today, seen, people, mut unclear, waits, numbers) = tokio::try_join!(
        overview::newest(pool, id, reader, SHELF),
        overview::came_since(pool, id, today),
        overview::watched(pool, id, reader, since, DAYS),
        overview::people(pool, id, reader),
        waiting(pool, id, &rules, None),
        waits,
        catalogue::numbers_of_all(pool, id, &rules),
    )?;
    unclear.truncate(GLANCE);
    let titles = |all: Vec<overview::Title>| all.into_iter().map(title);
    let mut newest: Vec<Title> = titles(newest).collect();
    let mut watched = watched(seen);
    let often = watched.titles.iter_mut().map(|one| &mut one.title);
    let mut both: Vec<_> = newest.iter_mut().chain(often).collect();
    let ids: Vec<Uuid> = both.iter().filter_map(|one| one.id).collect();
    let listed = overview::listed(pool, id, &ids).await?;
    for one in &mut both {
        let name = one.id.and_then(|id| listed.get(&id));
        one.listed = name.filter(|name| **name != one.title).cloned();
    }
    let (now, _) = state.origins().watching(id);
    let now: HashSet<Uuid> = now.into_iter().map(|(user, _)| user).collect();
    let people = people.into_iter().map(|one| Person {
        now: now.contains(&one.id),
        id: one.id,
        name: one.name,
        may: one.may,
        last_at: one.last_at.map(said),
    });
    answer(Overview {
        newest,
        came_today,
        watched,
        people: people.collect(),
        unclear: shown(pool, unclear).await?,
        waits: waits.map(|waits| Waits {
            films: waits.films,
            series: waits.series,
            titles: titles(waits.titles).collect(),
        }),
        films: Some(counted(numbers[0])),
        series: Some(counted(numbers[1])),
    })
}

pub(in crate::handlers::admin) fn title(one: overview::Title) -> Title {
    let poster = one.poster.as_deref();
    Title {
        id: one.id,
        series: one.is_series,
        poster: poster.and_then(|at| art::address(art::SMALL, at)),
        title: one.name,
        listed: None,
        year: one.year,
    }
}

/// Titles that wait for somebody to say what they are, the newest first. Films
/// come before series, and `after` is the last one of the page before.
async fn waiting(
    pool: &PgPool,
    origin: Uuid,
    rules: &[rules::Rule],
    after: Option<(Uuid, bool)>,
) -> Result<Vec<Listed>, MediaError> {
    let mut all = Vec::new();
    for series in [false, true] {
        let last = after.filter(|(_, kind)| *kind == series);
        if after.is_some_and(|(_, kind)| kind && !series) {
            continue;
        }
        let asked = catalogue::Asked {
            series,
            only: Some(catalogue::Only::Unclear),
            newest: true,
            after: last.map(|(offer, _)| offer),
            ..catalogue::Asked::default()
        };
        all.extend(catalogue::page(pool, origin, rules, &asked).await?);
    }
    Ok(all)
}

/// Titles as consoles show them.
async fn shown(
    pool: &PgPool,
    all: Vec<Listed>,
) -> Result<Vec<Offer>, MediaError> {
    let is_here =
        |one: &&Listed| matches!(one.standing, catalogue::Standing::In(_));
    let here: Vec<Uuid> =
        all.iter().filter(is_here).map(|one| one.id).collect();
    let known = match here.is_empty() {
        true => Vec::new(),
        false => catalogue::known(pool, &here).await?,
    };
    let known: HashMap<Uuid, Known> =
        known.into_iter().map(|one| (one.offer, one)).collect();
    let all = all.into_iter().map(|one| {
        let known = known.get(&one.id);
        offer(one, known)
    });
    Ok(all.collect())
}

fn offer(one: Listed, known: Option<&Known>) -> Offer {
    // The library knows better than a provider what the poster is.
    let poster = known
        .and_then(|known| art::address(art::SMALL, known.poster.as_ref()?));
    let cover = || cover::address(one.origin, one.id, one.cover.as_deref()?);
    let standing = match one.standing {
        catalogue::Standing::In(library) => Standing::In {
            library: library.0,
            beside_own: known.is_some_and(|known| known.is_own),
        },
        catalogue::Standing::Soon => Standing::Soon,
        catalogue::Standing::Unclear => Standing::Unclear,
        catalogue::Standing::LeftOut => Standing::LeftOut,
        catalogue::Standing::Out(stage) => Standing::Out { why: why(stage) },
    };
    Offer {
        cover: poster.or_else(cover),
        id: one.id,
        name: one.name,
        title: one.title,
        year: one.year,
        language: one.language,
        height: one.height,
        hdr: one.hdr,
        adult: one.adult,
        sections: one.sections,
        tmdb_id: one.tmdb_id,
        is_doubtful: standing == Standing::Unclear,
        take: one.take,
        is_taken: matches!(standing, Standing::In { .. }),
        origin: Some(one.origin),
        series: one.is_series,
        standing: Some(standing),
        rule: one.rule,
        doubt: one.evidence.map(doubted),
    }
}

/// What keeps a title out. Nothing does with a rule that takes it, but one
/// that was left out can still have that.
fn why(stage: Stage) -> Why {
    match stage {
        Stage::NoRule => Why::NoRule,
        Stage::Section => Why::Section,
        Stage::Adult => Why::Adult,
        Stage::Language => Why::Language,
        Stage::Small => Why::Small,
        Stage::NoLanguage => Why::NoLanguage,
        Stage::NoPicture => Why::NoPicture,
        Stage::Taken => Why::Unknown,
    }
}

/// The other way round, for whoever wants to see those alone.
fn stage(why: Why) -> Stage {
    match why {
        Why::NoRule => Stage::NoRule,
        Why::Section => Stage::Section,
        Why::Adult => Stage::Adult,
        Why::Language => Stage::Language,
        Why::Small => Stage::Small,
        Why::NoLanguage => Stage::NoLanguage,
        Why::NoPicture => Stage::NoPicture,
        // A newer console knows more reasons. Nothing is out for those.
        Why::Unknown => Stage::Taken,
    }
}

fn doubted(known: Evidence) -> Doubt {
    Doubt {
        why: match known.why {
            doubt::Why::Several => Unsure::Several,
            doubt::Why::Nothing => Unsure::Nothing,
            doubt::Why::CutShort => Unsure::CutShort,
            doubt::Why::Length => Unsure::Length,
            doubt::Why::Unknown => Unsure::Unknown,
        },
        namesakes: known.namesakes,
        minutes: known.minutes,
        expected: known.expected,
        likely: known.likely.map(|one| Likely {
            tmdb: one.tmdb_id,
            title: one.title,
            year: one.year,
        }),
    }
}

/// The parts of a catalogue.
pub async fn sections(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer<Vec<Section>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let rules = rules::all(&pool, id).await?;
    let all = catalogue::sections(&pool, id, &rules).await?.into_iter();
    answer(
        all.map(|one| Section {
            key: one.section.key,
            series: one.section.of == SectionOf::Series,
            name: one.section.name,
            titles: one.titles,
            taken: Some(one.taken),
            unclear: one.unclear,
            soon: one.soon,
        })
        .collect(),
    )
}

/// The languages of a catalogue.
pub async fn languages(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer<Vec<Language>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let all = catalogue::languages(&pool, id).await?.into_iter();
    answer(
        all.map(|one| Language {
            code: one.code,
            series: one.is_series,
            titles: one.titles,
        })
        .collect(),
    )
}

fn question(asked: &Asked) -> catalogue::Asked<'_> {
    catalogue::Asked {
        series: asked.series,
        words: asked.words.as_deref(),
        section: asked.section.as_deref(),
        only: asked.only.map(|only| match only {
            Only::Taken => catalogue::Only::Taken,
            Only::Doubtful => catalogue::Only::Unclear,
            Only::Decided => catalogue::Only::Decided,
        }),
        why: asked.why.map(stage),
        newest: asked.newest,
        after: asked.after,
    }
}

/// A page of a catalogue.
pub async fn page(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(asked): Query<Asked>,
) -> Answer<Vec<Offer>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let rules = rules::all(&pool, id).await?;
    let all = catalogue::page(&pool, id, &rules, &question(&asked)).await?;
    answer(shown(&pool, all).await?)
}

/// How many titles somebody can see, in each state.
pub async fn numbers(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(asked): Query<Asked>,
) -> Answer<Numbers> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let rules = rules::all(&pool, id).await?;
    let asked = question(&asked);
    answer(counted(
        catalogue::numbers(&pool, id, &rules, &asked).await?,
    ))
}

fn counted(found: catalogue::Numbers) -> Numbers {
    Numbers {
        all: found.all,
        taken: found.taken,
        unclear: found.unclear,
        decided: found.decided,
        soon: found.soon,
    }
}

fn subject(is_series: bool) -> Subject {
    match is_series {
        true => Subject::Series,
        false => Subject::Film,
    }
}

fn here(title: titles::Here) -> Here {
    let plays = title.plays.into_iter().map(|one| Plays {
        from: one.from.map(|(_, name)| name),
        height: one.height,
        hdr: one.hdr,
        languages: one.languages,
        episodes: one.episodes,
    });
    Here {
        library: title.library.0,
        plays: plays.collect(),
    }
}

/// Everything about one title.
pub async fn about(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((id, offer)): Path<(Uuid, Uuid)>,
) -> Answer<About> {
    let pool = state.postgres().pool().clone();
    let rules = rules::all(&pool, id).await?;
    let one = catalogue::find(&pool, id, &rules, offer).await?;
    let one = one.ok_or_else(gone)?;
    let is_series = one.is_series;
    let number = one.tmdb_id.or(one.claim);
    let known = catalogue::known(&pool, &[offer]).await?.pop();
    let title = match (known, number) {
        (Some(known), _) => Some(known.title),
        (None, Some(number)) => {
            titles::numbered(&pool, is_series, number).await?
        }
        (None, None) => None,
    };
    let title = match title {
        Some(title) => titles::read(&pool, user.id, is_series, title).await?,
        None => None,
    };
    let evidence = one.evidence.clone().unwrap_or_default();
    let mut shown = shown(&pool, vec![one]).await?;
    let mut about = About {
        offer: shown.pop().ok_or_else(gone)?,
        minutes: evidence.minutes,
        by: evidence.by,
        story: evidence.story,
        backdrop: None,
        here: None,
    };
    let wide = |at: &String| art::address(art::WIDE, at);
    if let Some(title) = title {
        let minutes = title.minutes.and_then(|long| u32::try_from(long).ok());
        about.minutes = minutes.or(about.minutes);
        about.by = title.by.clone().or(about.by);
        about.story = title.story.clone().or(about.story);
        about.backdrop = title.backdrop.as_ref().and_then(wide);
        about.here = Some(here(title));
    } else if let Some(number) = number.and_then(|id| u64::try_from(id).ok())
        && let Ok((title, story)) = state
            .metadata_provider()
            .review_title(subject(is_series), number)
            .await
    {
        let by = title.by.join(", ");
        about.minutes = title.minutes.or(about.minutes);
        about.by = Some(by).filter(|by| !by.is_empty()).or(about.by);
        about.story = story.or(about.story);
        about.backdrop = title.title.backdrop_path.as_ref().and_then(wide);
    }
    answer(about)
}

/// The poster that a source has for a title.
pub async fn poster(
    State(state): State<AppState>,
    Path((id, offer)): Path<(Uuid, Uuid)>,
) -> AppResult<Response> {
    let pool = state.postgres().pool().clone();
    let none = || AppError::not_found("There is no such picture");
    let at = offers::cover(&pool, id, offer).await?.ok_or_else(none)?;
    let cache = state.config().cache.review();
    let found = cover::picture(state.origins(), &cache, id, offer, &at).await;
    let found = found.ok_or_else(none)?;
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg"),
        (header::CACHE_CONTROL, "private, max-age=86400"),
    ];
    let headers =
        headers.map(|(name, is)| (name, HeaderValue::from_static(is)));
    Ok((headers, Body::from(found)).into_response())
}

/// Decides about one title, whatever the rules say.
pub async fn decide(
    State(state): State<AppState>,
    Path((id, offer)): Path<(Uuid, Uuid)>,
    Json(Decision { take, tmdb }): Json<Decision>,
) -> Answer<()> {
    let pool = state.postgres().pool().clone();
    let mut both = pool.begin().await?;
    let mut is_there = rules::decide(&mut both, id, &[offer], take).await? > 0;
    if let Some(tmdb) = tmdb {
        is_there &= taken::choose(&mut both, id, offer, tmdb).await?;
    }
    if !is_there {
        return Err(gone());
    }
    both.commit().await?;
    state.origins().picked(id, &[offer]);
    answer(())
}

/// The same about several titles at once.
pub async fn decide_many(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
    Json(Many { offers, all, take }): Json<Many>,
) -> Answer<Decided> {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    let offers = match &all {
        Some(asked) => {
            let rules = rules::all(&pool, id).await?;
            let asked = question(asked);
            let mut all = catalogue::ids(&pool, id, &rules, &asked).await?;
            let others: HashSet<Uuid> = offers.into_iter().collect();
            all.retain(|one| !others.contains(one));
            all
        }
        None => offers,
    };
    let mut both = pool.begin().await?;
    let titles = rules::decide(&mut both, id, &offers, take).await?;
    if titles == 0 {
        return answer(Decided { titles: 0 });
    }
    let some = match titles {
        1 => "one title".to_owned(),
        some => format!("{some} titles"),
    };
    let name = &origin.name;
    let words = match take {
        Some(true) => format!("Picked {some} of {name}"),
        Some(false) => format!("Left {some} of {name} out"),
        None => format!("Left {some} of {name} to the rules"),
    };
    let target = Target::connection(&id.to_string(), name);
    let change = Change::new("connection.source_titles", target, words)
        .after(json!({ "titles": titles, "take": take, "search": all }));
    author.record(&mut *both, change).await?;
    both.commit().await?;
    match all {
        // That can be thousands, and nobody has looked at each of them.
        Some(_) => state.origins().changed(),
        None => state.origins().picked(id, &offers),
    }
    let titles = i64::try_from(titles).unwrap_or(i64::MAX);
    answer(Decided { titles })
}

/// Which unclear titles somebody wants to see.
#[derive(Debug, Deserialize)]
pub struct Where {
    origin: Option<Uuid>,
    after: Option<Uuid>,
}

/// Titles of every source that somebody has to decide about.
pub async fn unclear(
    State(state): State<AppState>,
    Query(Where { origin, after }): Query<Where>,
) -> Answer<Vec<Offer>> {
    let pool = state.postgres().pool().clone();
    let last = match after {
        Some(after) => taken::offered(&pool, &[after]).await?.pop(),
        None => None,
    };
    let all = origins::all(&pool).await?.into_iter();
    let all = all.filter(|one| origin.is_none_or(|only| only == one.id));
    // The page before ended within one of them.
    let is_over = |one: &origins::Origin| {
        last.as_ref().is_some_and(|l| l.origin != one.id)
    };
    let mut found = Vec::new();
    for one in all.skip_while(is_over) {
        let rules = rules::all(&pool, one.id).await?;
        let after = last.as_ref().filter(|last| last.origin == one.id);
        let after = after.map(|last| (last.id, last.is_series));
        found.extend(waiting(&pool, one.id, &rules, after).await?);
        if found.len() >= PAGE as usize {
            break;
        }
    }
    found.truncate(PAGE as usize);
    answer(shown(&pool, found).await?)
}

/// How to compare a title.
#[derive(Debug, Deserialize)]
pub struct Anew {
    /// Asks its source, although somebody has done that before.
    #[serde(default)]
    again: bool,
}

/// What helps somebody to say which title one is.
pub async fn compare(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((id, offer)): Path<(Uuid, Uuid)>,
    Query(Anew { again }): Query<Anew>,
) -> Answer<Comparison> {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    let rules = rules::all(&pool, id).await?;
    let find = async || catalogue::find(&pool, id, &rules, offer).await;
    let mut one = find().await?.ok_or_else(gone)?;
    let offered = taken::offered(&pool, &[offer]).await?.pop();
    let offered = offered.ok_or_else(gone)?;
    let is_unclear = one.standing == catalogue::Standing::Unclear;
    if is_unclear && (again || one.evidence.is_none()) {
        // Somebody waits for it now.
        take::look_at(&state, &offered).await;
        one = find().await?.ok_or_else(gone)?;
    }
    let known = one.evidence.clone().unwrap_or_default();
    let said = Said {
        minutes: known.minutes,
        ..names(&offered)
    };
    let text = match offered.year {
        Some(year) => format!("{} {year}", offered.title),
        None => offered.title.clone(),
    };
    let is_series = offered.is_series;
    let (found, listed) = tokio::join!(
        candidates(&state, user.id, is_series, &text, &said),
        catalogue::sections(&pool, id, &rules),
    );
    let (mut found, listed) = (found?, listed?);
    let of = if is_series {
        SectionOf::Series
    } else {
        SectionOf::Films
    };
    let listed = listed.into_iter().map(|listed| listed.section);
    let listed = listed.filter(|section| {
        section.of == of && one.sections.contains(&section.key)
    });
    let sections = listed.map(|section| section.name).collect();
    // What it counts as now is what people should look at first. As long as
    // nobody can be sure, that is what fits its length.
    let now = one.tmdb_id.and_then(|number| u64::try_from(number).ok());
    let likely = known.likely.as_ref().map(|likely| likely.tmdb_id);
    if let Some(first) = now.or(likely) {
        if !found.iter().any(|one| one.tmdb == first) {
            let number = format!("tmdb {first}");
            let missing =
                candidates(&state, user.id, is_series, &number, &said).await?;
            found.extend(missing);
        }
        found.sort_by_key(|one| one.tmdb != first);
    }
    let claim = take::numbers(&offered.claims).into_iter().next();
    let claim = claim.map(|number| match number {
        ProviderId::Tmdb(number) => format!("TMDB {number}"),
        ProviderId::Tvdb(number) => format!("TVDB {number}"),
        ProviderId::Imdb(number) => format!("IMDb {number}"),
    });
    let mut shown = shown(&pool, vec![one]).await?;
    answer(Comparison {
        offer: shown.pop().ok_or_else(gone)?,
        from: origin.name,
        sections,
        minutes: known.minutes,
        by: known.by,
        story: known.story,
        claim,
        candidates: found,
    })
}

/// What an offer says about itself, for people who compare it.
fn names(offered: &taken::Offered) -> Said {
    let from = Source::Program;
    let ids = take::numbers(&offered.claims).into_iter();
    Said {
        ids: ids.map(|value| Told { value, from }).collect(),
        ..Said::of_names(&offered.names())
    }
}

/// Titles that somebody could have in mind for one.
pub async fn titles(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((id, offer)): Path<(Uuid, Uuid)>,
    Query(Search { text }): Query<Search>,
) -> Answer<Vec<Candidate>> {
    let pool = state.postgres().pool().clone();
    let offered = taken::offered(&pool, &[offer]).await?.pop();
    let is_of_it =
        |one: &taken::Offered| one.origin == id && one.place.is_none();
    let offered = offered.filter(is_of_it).ok_or_else(gone)?;
    let said = names(&offered);
    let is_series = offered.is_series;
    answer(candidates(&state, user.id, is_series, &text, &said).await?)
}

/// Titles for some words, each with what the library has of it.
async fn candidates(
    state: &AppState,
    reader: Uuid,
    is_series: bool,
    text: &str,
    said: &Said,
) -> AppResult<Vec<Candidate>> {
    let pool = state.postgres().pool().clone();
    let found = review::titles(state, subject(is_series), text, said).await;
    let found = found.map_err(|error| {
        AppError::internal_logged("TMDB does not answer", error)
    })?;
    let found = found.into_iter().map(async |mut one| {
        let number = i64::try_from(one.tmdb).unwrap_or(i64::MAX);
        if let Some(id) = titles::numbered(&pool, is_series, number).await? {
            let title = titles::read(&pool, reader, is_series, id).await?;
            one.here = title.map(here);
        }
        Ok::<_, MediaError>(one)
    });
    let found = join_all(found).await.into_iter();
    Ok(found.collect::<Result<_, _>>()?)
}

/// What is taken from an origin by itself.
pub async fn read_rules(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer<Vec<Rule>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let all = rules::all(&pool, id).await?.into_iter();
    answer(
        all.map(|rule| Rule {
            series: rule.series,
            library: rule.library.0,
            sections: rule.sections,
            languages: rule.languages,
            min_height: rule.min_height,
            adult: rule.adult,
            unsure: rule.unsure,
        })
        .collect(),
    )
}

fn known(rules: Vec<Rule>) -> Vec<rules::Rule> {
    let lower = |all: Vec<String>| -> Vec<String> {
        let all = all.iter().map(|one| one.trim().to_lowercase());
        all.map(|one| language(&one).to_owned()).collect()
    };
    let rules = rules.into_iter().map(|rule| rules::Rule {
        series: rule.series,
        library: LibraryId(rule.library),
        sections: rule.sections,
        languages: rule.languages.map(lower),
        min_height: rule.min_height.filter(|height| *height > 0),
        adult: rule.adult,
        unsure: rule.unsure,
    });
    rules.collect()
}

/// Replaces the rules of an origin.
pub async fn put_rules(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
    Json(rules): Json<Vec<Rule>>,
) -> Answer<Vec<Rule>> {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    let libraries = rules.iter().map(|rule| LibraryId(rule.library));
    let libraries: Vec<LibraryId> = libraries.collect();
    let words = match rules.len() {
        0 => format!("Takes nothing by itself from {} any more", origin.name),
        _ => format!("Changed what is taken from {}", origin.name),
    };
    let target = Target::connection(&id.to_string(), &origin.name);
    let change = Change::new("connection.source_rules", target, words)
        .after(json!({ "rules": rules }))
        .naming(libraries);
    let rules = known(rules);
    in_one(&state, &author, Some(change), async |connection| {
        rules::replace(connection, id, &rules).await?;
        Ok(true)
    })
    .await?;
    state.origins().changed();
    read_rules(State(state), Path(id)).await
}

/// What rules would do with the catalogue as it is. Nothing is saved.
pub async fn preview(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(rules): Json<Vec<Rule>>,
) -> Answer<Preview> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let rules = known(rules);
    rules::check(&pool, &rules).await?;
    let found = catalogue::effect(&pool, id, &rules).await?;
    let sides = [&found.films, &found.series];
    let out = sides.iter().flat_map(|side| &side.out);
    let untold = out.filter(|(stage, _)| {
        matches!(stage, Stage::NoLanguage | Stage::NoPicture)
    });
    answer(Preview {
        taken: sides.iter().map(|side| side.wanted()).sum(),
        here: found.own,
        doubtful: sides.iter().map(|side| side.unclear).sum(),
        untold: untold.map(|(_, many)| many).sum(),
        films: Some(side(found.films)),
        series: Some(side(found.series)),
        rules: found.rules,
    })
}

fn side(one: catalogue::Side) -> Side {
    let out = one.out.into_iter().map(|(stage, many)| (why(stage), many));
    Side {
        comes: one.comes,
        leaves: one.leaves,
        stays: one.stays,
        unclear: one.unclear,
        picked: one.picked,
        left_out: one.left_out,
        out: out.collect(),
    }
}

/// The titles themselves that such rules bring, keep or lose.
pub async fn preview_titles(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(asked): Query<AskedPart>,
    Json(rules): Json<Vec<Rule>>,
) -> Answer<Vec<Offer>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let rules = known(rules);
    rules::check(&pool, &rules).await?;
    let asked = catalogue::Asked {
        series: asked.series,
        only: Some(match asked.part {
            Part::Comes => catalogue::Only::Comes,
            Part::Leaves => catalogue::Only::Leaves,
            Part::Stays => catalogue::Only::Stays,
            Part::Unclear => catalogue::Only::Unclear,
        }),
        newest: true,
        after: asked.after,
        ..catalogue::Asked::default()
    };
    let all = catalogue::page(&pool, id, &rules, &asked).await?;
    answer(shown(&pool, all).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_begins_where_the_reader_is() {
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let now = at("2027-01-01T06:30:00Z");
        for (ahead, began) in [
            (0, "2027-01-01T00:00:00Z"),
            // In California it is still the day before.
            (-7 * 60, "2026-12-31T07:00:00Z"),
            (60, "2026-12-31T23:00:00Z"),
            (330, "2026-12-31T18:30:00Z"),
        ] {
            let [today, first] = Place { ahead }.days(now);
            assert_eq!(today, at(began), "{ahead}");
            assert_eq!((today - first).num_days(), 29);
        }
    }
}
