//! Files without a title or with a doubtful one, and files that nobody can
//! use, for whoever looks after the server.

pub mod art;
mod search;
mod words;

use crate::infra::{
    app_state::AppState,
    connections::Connections,
    corrections::{Corrections, Refusal, Turn},
};
use anyhow::Context;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ferrex_console::{
    clock::many,
    review::{
        self as wire, Case, Compared, Counted, Decided, Evidence, File, Fits,
        Group, Item, Refused, Review, Verdict,
    },
};
use ferrex_core::{
    api::routes::v1::images,
    database::repositories::{
        match_decisions::MatchDecisions,
        match_hints,
        match_verdicts::{
            self, ChosenTitle, KeptVerdict, MatchVerdicts, Place,
        },
        reviews::{After, Reader, Reviews, Section, Waiting},
    },
    domain::{
        scan::{
            actors::{
                folder::without_ending,
                provider::{
                    choice::{Catalog, How},
                    decision::{Candidate, Decision},
                    evidence::{Fit, Household, Said, Subject},
                },
            },
            orchestration::problem::{ProblemCode, folder_of_links},
        },
        server_changes::{Author, Change, Target},
        users::user::User,
    },
    error,
    infra::media::providers::ProviderError,
};
use futures::{StreamExt, stream};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::HashMap, path::Path};
use uuid::Uuid;

/// How many there are on a page.
const PAGE: usize = 50;
/// TMDB answers so many questions at the same time without a pause.
const AT_ONCE: usize = 4;
const CHOOSE: &str = "library.choose_title";
/// The record of changes names so many files that went along with another one.
const NAMED: usize = 50;
/// So long is a short film at most.
const SHORT: u32 = 40;

/// Everything that is kept about files and their titles.
#[derive(Clone, Debug)]
struct Desk {
    pool: PgPool,
    reviews: Reviews,
    decisions: MatchDecisions,
    verdicts: MatchVerdicts,
    connections: Connections,
}

impl Desk {
    fn of(state: &AppState) -> Self {
        let pool = state.postgres().pool().clone();
        Self {
            reviews: Reviews::new(pool.clone()),
            decisions: MatchDecisions::new(pool.clone()),
            verdicts: MatchVerdicts::new(pool.clone()),
            connections: state.connections().clone(),
            pool,
        }
    }

    /// What has this id, if `account` may see it.
    async fn place(
        &self,
        account: Uuid,
        id: &str,
    ) -> anyhow::Result<Option<Place>> {
        let Ok(id) = Uuid::parse_str(id) else {
            return Ok(None);
        };
        let Some(place) = self.verdicts.place(id).await? else {
            return Ok(None);
        };
        let may_see = self.reviews.may_see(account, &place).await?;
        Ok(may_see.then_some(place))
    }

    /// What people call the program that brought something, if one did.
    async fn brought_by(
        &self,
        place: &Place,
    ) -> anyhow::Result<Option<String>> {
        let path = Path::new(&place.path);
        let hint = match_hints::hinted(&self.pool, path).await?;
        let all = self.connections.now();
        let program = hint.and_then(|hint| all.programs.get(&hint.program));
        Ok(program.map(|program| program.name.clone()))
    }
}

/// A page of what waits in a group, and how much waits in all of them.
pub async fn read(
    state: &AppState,
    reader: Reader,
    group: Group,
    after: Option<&str>,
) -> anyhow::Result<Review> {
    let desk = Desk::of(state);
    let looked = Utc::now();
    let counts = desk.reviews.count(reader).await?;
    let groups = Group::ALL.map(|group| {
        let section = section(group);
        let mut waiting = counts.waiting.iter();
        let waiting = waiting.find(|(one, _)| Some(*one) == section);
        let count = waiting.map_or(counts.decided, |(_, count)| *count);
        Counted { group, count }
    });
    let after = after.and_then(read_cursor);
    let (items, next) = match section(group) {
        Some(section) => desk.waiting(reader, section, after).await?,
        None => desk.decided(reader, after).await?,
    };
    // Whatever came in the meantime was not there to be seen.
    if desk.reviews.looked(reader, looked).await? {
        state.needs().over("match");
    }
    let mut releases: Vec<_> =
        if crate::infra::config::catalog_features(state.config()).anime
            && !crate::infra::demo_mode::is_demo_mode(state)
        {
            desk.reviews
                .anime_waiting(reader)
                .await?
                .into_iter()
                .map(|r| wire::ReleaseCount {
                    library: r.library,
                    name: r.name,
                    pending: r.pending,
                    repairs: r.repairs,
                    moves: 0,
                    music: 0,
                    music_decided: 0,
                })
                .collect()
        } else {
            Vec::new()
        };
    if crate::infra::config::catalog_features(state.config()).music
        && !crate::infra::demo_mode::is_demo_mode(state)
    {
        for (library, name, moves) in
            desk.reviews.recording_moves(reader).await?
        {
            releases.push(wire::ReleaseCount {
                library,
                name,
                moves,
                music: 0,
                music_decided: 0,
                pending: 0,
                repairs: 0,
            });
        }
        for (library, name, music, music_decided) in
            desk.reviews.music_matches(reader).await?
        {
            if let Some(count) =
                releases.iter_mut().find(|r| r.library == library)
            {
                count.music = music;
                count.music_decided = music_decided;
            } else {
                releases.push(wire::ReleaseCount {
                    library,
                    name,
                    music,
                    music_decided,
                    moves: 0,
                    pending: 0,
                    repairs: 0,
                });
            }
        }
    }
    Ok(Review {
        releases,
        groups: groups.into(),
        libraries: counts.libraries,
        items,
        next,
    })
}

fn section(group: Group) -> Option<Section> {
    Some(match group {
        Group::Unmatched | Group::Unknown => Section::Unmatched,
        Group::Doubtful => Section::Doubtful,
        Group::Unreadable => Section::Unreadable,
        Group::Details => Section::Details,
        Group::Decided => return None,
    })
}

fn group(section: Section) -> Group {
    match section {
        Section::Unmatched => Group::Unmatched,
        Section::Doubtful => Group::Doubtful,
        Section::Unreadable => Group::Unreadable,
        Section::Details => Group::Details,
    }
}

type Page = (Vec<Item>, Option<String>);

impl Desk {
    async fn waiting(
        &self,
        reader: Reader,
        section: Section,
        after: After,
    ) -> anyhow::Result<Page> {
        let limit = PAGE as i64 + 1;
        let mut all =
            self.reviews.waiting(reader, section, after, limit).await?;
        let next = next_page(&mut all, |one| (one.since, one.id))?;
        let ids: Vec<_> = all.iter().map(|one| one.id).collect();
        let decisions: HashMap<_, _> = self
            .decisions
            .of(&ids)
            .await?
            .into_iter()
            .map(|one| (one.id, one))
            .collect();
        let posters = self
            .posters(decisions.values().map(|one| &one.decision))
            .await?;
        let items = all.into_iter().map(|one| {
            let kept = decisions.get(&one.id);
            let mut row = item(&one, kept.map(|k| &k.decision), &posters);
            if one.local_review
                && one.section == Section::Unmatched
                && let Some(kept) = kept
                && kept.decision.how == How::Local
                && kept.decision.media_id.is_none()
                && kept.decision.said.local_item.is_some()
            {
                row.local_version = Some(kept.decided_at.timestamp_micros());
                row.local_episode_of = kept.decision.said.local_episode_of;
            }
            row
        });
        Ok((items.collect(), next))
    }

    async fn decided(
        &self,
        reader: Reader,
        after: After,
    ) -> anyhow::Result<Page> {
        let limit = PAGE as i64 + 1;
        let mut all = self.reviews.decided(reader, after, limit).await?;
        let next = next_page(&mut all, |(id, at)| (*at, *id))?;
        let ids: Vec<_> = all.iter().map(|(id, _)| *id).collect();
        let verdicts = self.verdicts.of(&ids).await?;
        let decisions = self.decisions(&ids).await?;
        let posters = self.posters(decisions.values()).await?;
        let accounts: Vec<_> =
            verdicts.iter().filter_map(|said| said.by).collect();
        let names = self.reviews.names(&accounts).await?;
        // The database returns them in any order.
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            let mut verdicts = verdicts.iter();
            if let Some(said) = verdicts.find(|said| said.id == id) {
                let decision = decisions.get(&id);
                items.push(decided_item(said, decision, &posters, &names));
            }
        }
        Ok((items, next))
    }

    async fn decisions(
        &self,
        ids: &[Uuid],
    ) -> anyhow::Result<HashMap<Uuid, Decision>> {
        let kept = self.decisions.of(ids).await?.into_iter();
        Ok(kept.map(|kept| (kept.id, kept.decision)).collect())
    }

    /// Where the posters of titles in the library are.
    async fn posters<'a>(
        &self,
        decisions: impl Iterator<Item = &'a Decision>,
    ) -> anyhow::Result<HashMap<Uuid, String>> {
        let titles: Vec<_> =
            decisions.filter_map(|decision| decision.media_id).collect();
        let posters = self.reviews.posters(&titles).await?.into_iter();
        let posters = posters.map(|(title, poster)| {
            let id = poster.to_string();
            (title, images::IID_ITEM.replace("{iid}", &id))
        });
        Ok(posters.collect())
    }
}

fn item(
    waiting: &Waiting,
    decision: Option<&Decision>,
    posters: &HashMap<Uuid, String>,
) -> Item {
    let is_about_title =
        matches!(waiting.section, Section::Unmatched | Section::Doubtful);
    let decision = decision.filter(|_| is_about_title);
    let best = decision.and_then(words::best);
    let poster = decision
        .and_then(|decision| posters.get(&decision.media_id?).cloned())
        .or_else(|| art::address(art::POSTER, best?.poster_path.as_ref()?));
    let why = match (decision, waiting.problem) {
        (Some(decision), _) if decision.how == How::Local => {
            format!("Local · {}", file_name(&waiting.path))
        }
        (Some(decision), _) => words::why(decision),
        (None, Some(problem)) => problem.brief().into(),
        (None, None) => ProblemCode::InternalError.brief().into(),
    };
    Item {
        id: waiting.id.to_string(),
        group: group(waiting.section),
        name: name_of(&waiting.path, decision),
        why,
        library: waiting.library_id.to_uuid(),
        poster,
        best: decision.and_then(words::best_name),
        is_short: decision.is_some_and(words::may_be_trailer),
        local_version: None,
        local_episode_of: decision
            .and_then(|value| value.said.local_episode_of),
    }
}

fn decided_item(
    said: &KeptVerdict,
    decision: Option<&Decision>,
    posters: &HashMap<Uuid, String>,
    names: &[(Uuid, String)],
) -> Item {
    let mut names = names.iter();
    let by = names.find(|(id, _)| Some(*id) == said.by);
    let by = by
        .map(|(_, name)| format!(" by {name}"))
        .unwrap_or_default();
    let title = said.title.as_ref().map(|(_, title)| titled(title));
    let title = title.unwrap_or_default();
    let ignored = match folder_of_links(&said.path) {
        Some(_) => "Links ignored",
        None => "Ignored",
    };
    let why = match said.verdict {
        match_verdicts::Verdict::Local => format!("Local title approved{by}"),
        match_verdicts::Verdict::Choose => format!("{title}, chosen{by}"),
        match_verdicts::Verdict::Confirm => format!("{title}, confirmed{by}"),
        match_verdicts::Verdict::Ignore => format!("{ignored}{by}"),
        match_verdicts::Verdict::Trailer if title.is_empty() => {
            format!("Kept as a trailer{by}")
        }
        match_verdicts::Verdict::Trailer => {
            format!("Trailer of {title}, kept{by}")
        }
    };
    let poster =
        decision.and_then(|decision| posters.get(&decision.media_id?).cloned());
    Item {
        id: said.id.to_string(),
        group: Group::Decided,
        name: name_of(&said.path, decision),
        why,
        library: said.library_id.to_uuid(),
        poster,
        best: None,
        is_short: false,
        local_version: None,
        local_episode_of: decision
            .and_then(|value| value.said.local_episode_of),
    }
}

fn titled(title: &ChosenTitle) -> String {
    words::titled(&title.name, title.year.map(i32::from))
}

/// The title that a file says, or else its own name.
fn name_of(path: &str, decision: Option<&Decision>) -> String {
    let said = decision.and_then(|decision| decision.said.title());
    said.map_or_else(|| without_ending(file_name(path)).into(), str::to_owned)
}

/// The file or the folder that people find at a place.
fn shown(path: &str) -> &str {
    folder_of_links(path).unwrap_or(path)
}

fn file_name(path: &str) -> &str {
    let path = shown(path);
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Everything about one of them.
pub async fn case(
    state: &AppState,
    account: Uuid,
    id: &str,
) -> anyhow::Result<Option<(Case, Option<Comparison>)>> {
    let desk = Desk::of(state);
    let Some(place) = desk.place(account, id).await? else {
        return Ok(None);
    };
    let waiting = desk.reviews.waits(place.id).await?;
    let verdict = desk.verdicts.about(&place).await?;
    let decision = desk.decisions.get(place.id).await?;
    let proposal = decision
        .as_ref()
        .filter(|one| {
            one.decision.how == How::Local
                && one.decision.media_id.is_none()
                && one.decision.said.local_item.is_some()
        })
        .map(|one| Verdict::PublishLocal {
            versions: [(one.id.to_string(), one.decided_at.timestamp_micros())]
                .into(),
        });
    let decision = decision.map(|kept| kept.decision);
    let posters = desk.posters(decision.iter()).await?;
    let program = desk.brought_by(&place).await?;
    let program = program.as_deref();
    let mut can = Vec::new();
    let (item, mut story) = match (&waiting, &verdict) {
        (Some(waiting), _) => {
            can.extend([Verdict::LookAgain, Verdict::Ignore]);
            if waiting.section == Section::Doubtful {
                can.push(Verdict::Confirm);
            }
            let item = item(waiting, decision.as_ref(), &posters);
            if waiting.local_review
                && waiting.section == Section::Unmatched
                && let Some(action) = proposal
            {
                can.push(action);
            }
            if item.is_short {
                can.push(Verdict::Trailer);
            }
            let is_about_title = matches!(
                waiting.section,
                Section::Unmatched | Section::Doubtful
            );
            let story = match (&decision, waiting.problem) {
                (Some(decision), _) if decision.how==How::Local && !waiting.local_review => {
                    "Local publication is off for this library. Check its anime matching setting and the server's Anime switch.".into()
                }
                (Some(decision), _) if decision.how==How::Local && is_about_title => {
                    let title=decision.said.title().unwrap_or_default();
                    let subject=if decision.said.local_episode_of.is_some() {"episode"}
                        else if decision.subject==Subject::Film {"film"}else{"series"};
                    if decision.said.local_episode_of.is_some() {
                        format!("Check “{title}” against the file below. Approval covers this release. To correct its numbering, edit the release sidecar and rescan before approving.")
                    } else {
                        format!("Review the {subject} title “{title}” and the location below. Approving publishes it in this library without a TMDB link. You can also choose an online match.")
                    }
                }
                (Some(decision), _) if is_about_title => {
                    words::story(decision, program)
                }
                (_, Some(problem)) => problem.message().into(),
                _ => ProblemCode::InternalError.message().into(),
            };
            (item, story)
        }
        (None, Some(said)) => {
            let accounts: Vec<_> = said.by.into_iter().collect();
            let names = desk.reviews.names(&accounts).await?;
            let item = Item {
                // The decision can be about a copy on another disk.
                id: place.id.to_string(),
                ..decided_item(said, decision.as_ref(), &posters, &names)
            };
            let before = said.decision_before(&place.path);
            let story = before.map(|before| words::story(&before, program));
            let story = story.filter(|story| !story.is_empty());
            (item, story.unwrap_or_else(|| "Scans keep to that.".into()))
        }
        // It solved itself in the meantime.
        (None, None) => return Ok(None),
    };
    let approved = if waiting.is_none()
        && verdict
            .as_ref()
            .is_some_and(|v| v.verdict == match_verdicts::Verdict::Local)
    {
        desk.verdicts.approved_title(place.id).await?
    } else {
        None
    };
    let local_title=approved.map(|v|{
        let tmdb=v.linked.as_ref().map(|m|m.tmdb);
        if let Some(link)=v.linked{
            story=format!("Attached TMDB metadata for “{}” ({}). The approved title, episode order and bookmarks stay with this release.",link.names[0],link.tmdb);
            if v.joined{
                story.push_str(" Some watched marks are shared. Preview separation before removing this metadata.");
            }else{
                can.push(Verdict::Detach{item:v.item,stamp:v.stamp});
            }
        }else{
            story="This title has a local approval. Search for a TMDB title to add its other names, synopsis, release date and artwork. The title and watch histories stay separate.".into();
        }
        wire::LocalTitle{item:v.item,stamp:v.stamp,tmdb}
    });
    if verdict.is_some()
        && !local_title.as_ref().is_some_and(|v| v.tmdb.is_some())
    {
        can.push(Verdict::Undo);
    }

    let now = desk.verdicts.title_now(&place).await?;
    let now = now.map(|title| title.tmdb_id);
    let now = local_title
        .as_ref()
        .and_then(|local| local.tmdb)
        .or(now)
        .or_else(|| film_of_trailer(verdict.as_ref()?));
    let said = decision.as_ref().map(|decision| decision.said.clone());
    let said = said.unwrap_or_default();
    let mut candidates: Vec<_> = decision
        .iter()
        .flat_map(|one| one.candidates.clone())
        .collect();
    let before = verdict.and_then(|said| said.decision_before(&place.path));
    for one in before.into_iter().flat_map(|before| before.candidates) {
        if candidates.iter().all(|known| known.tmdb_id != one.tmdb_id) {
            candidates.push(one);
        }
    }
    let poster = decision.as_ref().and_then(|decision| {
        let poster = posters.get(&decision.media_id?)?;
        Some((decision.chosen?, poster.clone()))
    });
    let candidates = candidates.iter().map(|one| {
        let mut title = candidate(one, &said);
        if let Some((_, poster)) =
            poster.as_ref().filter(|(id, _)| *id == one.tmdb_id)
        {
            title.poster = Some(poster.clone());
        }
        title
    });
    let candidates = candidates.collect();
    let file = desk.file(&place, &said, program).await?;
    let eligible =
        place.subject == Some(Subject::Film) || said.local_episode_of.is_some();
    let compare = can.iter().find_map(|action| match action {
        Verdict::PublishLocal { versions } if eligible => Some(Comparison {
            library: place.library_id.to_uuid(),
            path: place.path.clone(),
            film: said.local_episode_of.is_none(),
            version: *versions.get(&item.id)?,
        }),
        _ => None,
    });
    Ok(Some((
        Case {
            local_title,
            shoko: None,
            hint: decision.as_ref().and_then(words::hint),
            file,
            item,
            story,
            candidates,
            now,
            can,
        },
        compare,
    )))
}

/// A reference to a pending release. It is never accepted from a client.
pub struct Comparison {
    pub library: Uuid,
    pub path: String,
    pub film: bool,
    pub version: i64,
}

impl Desk {
    async fn file(
        &self,
        place: &Place,
        said: &Said,
        program: Option<&str>,
    ) -> anyhow::Result<File> {
        let holds = if place.subject == Some(Subject::Series) {
            let holds = self.reviews.holds(place).await?;
            let episodes = many(holds.episodes, "episode", "episodes");
            match (holds.seasons, holds.episodes) {
                (_, 0) => None,
                (0, _) => Some(episodes),
                (seasons, _) => {
                    let seasons = many(seasons, "season", "seasons");
                    Some(format!("{seasons} with {episodes}"))
                }
            }
        } else {
            None
        };
        Ok(File {
            name: file_name(&place.path).into(),
            place: self.reviews.whereabouts(place).await?.join(" / "),
            path: shown(&place.path).into(),
            holds,
            title: said.title().map(str::to_owned),
            year: said.year().map(i32::from),
            minutes: said.minutes,
            spoken: words::languages(&said.spoken),
            notes: said
                .ids
                .iter()
                .map(|id| words::note(program, said, id))
                .collect(),
        })
    }
}

fn candidate(one: &Candidate, said: &Said) -> wire::Candidate {
    // Other providers have numbers of their own, and not each was looked up.
    let titles = said.ids.iter().filter_map(|id| said.title_of(&id.value));
    let notes = titles.fold(Fit::Unknown, |fit, title| {
        let is_same = title == one.tmdb_id;
        fit.or(if is_same { Fit::Same } else { Fit::Different })
    });
    let fits = [
        (Evidence::Title, one.fits.title),
        (Evidence::Year, one.fits.year),
        (Evidence::Length, one.fits.length),
        (Evidence::Spoken, one.fits.spoken),
        (Evidence::Notes, notes),
    ];
    let fits = fits.map(|(evidence, fit)| Compared {
        evidence,
        fits: match fit {
            Fit::Same => Fits::Same,
            Fit::Close => Fits::Close,
            Fit::Different => Fits::Different,
            Fit::Unknown => Fits::Unknown,
        },
    });
    let is_short = one.minutes.is_some_and(|minutes| minutes <= SHORT);
    let short = is_short.then(|| "Short film".to_owned());
    let picture =
        |size, path: &Option<String>| art::address(size, path.as_ref()?);
    let by: Vec<_> = one.by.iter().take(2).cloned().collect();
    wire::Candidate {
        tmdb: one.tmdb_id,
        title: one.title.clone(),
        year: one.year.map(i32::from),
        note: short.or_else(|| one.original_title.clone()),
        by: (!by.is_empty()).then(|| by.join(", ")),
        minutes: one.minutes,
        spoken: words::spoken(one),
        poster: picture(art::POSTER, &one.poster_path),
        backdrop: picture(art::WIDE, &one.backdrop_path),
        fits: fits.into(),
        story: None,
        here: None,
    }
}

/// The number of the film whose trailer a file is, if somebody said so.
fn film_of_trailer(said: &KeptVerdict) -> Option<u64> {
    let title = said.title.as_ref().map(|(_, title)| title.tmdb_id);
    title.filter(|_| said.verdict == match_verdicts::Verdict::Trailer)
}

/// Titles that somebody could have in mind for it.
pub async fn search(
    state: &AppState,
    account: Uuid,
    id: &str,
    text: &str,
) -> anyhow::Result<Option<Vec<wire::Candidate>>> {
    let desk = Desk::of(state);
    let Some(place) = desk.place(account, id).await? else {
        return Ok(None);
    };
    let Some(subject) = place.subject else {
        return Ok(Some(Vec::new()));
    };
    let decision = desk.decisions.get(place.id).await?;
    let said = decision.map(|kept| kept.decision.said).unwrap_or_default();
    if said.local_episode_of.is_some() {
        return Ok(Some(Vec::new()));
    }
    let household = desk.decisions.household(place.library_id).await?;
    let catalog = &**state.metadata_provider();
    let titles =
        search::titles(catalog, subject, text, &said, &household).await?;
    let titles = titles.iter().map(|(one, _)| candidate(one, &said));
    Ok(Some(titles.collect()))
}

/// The same for something that is not on this server, with what happens in
/// each.
pub async fn titles(
    state: &AppState,
    subject: Subject,
    text: &str,
    said: &Said,
) -> Result<Vec<wire::Candidate>, ProviderError> {
    let catalog = &**state.metadata_provider();
    let nothing = Household::default();
    let found = search::titles(catalog, subject, text, said, &nothing).await?;
    let found = found.into_iter().map(|(one, story)| wire::Candidate {
        story: story.filter(|story| !story.is_empty()),
        ..candidate(&one, said)
    });
    Ok(found.collect())
}

/// What it would change to choose a title.
pub async fn effect(
    state: &AppState,
    account: Uuid,
    id: &str,
    tmdb_id: u64,
) -> anyhow::Result<Option<wire::Effect>> {
    let desk = Desk::of(state);
    let Some(place) = desk.place(account, id).await? else {
        return Ok(None);
    };
    let Some(subject) = place.subject else {
        return Ok(None);
    };
    let said = desk.verdicts.about(&place).await?;
    if said.as_ref().and_then(film_of_trailer) == Some(tmdb_id) {
        // It stays the trailer of that film.
        return Ok(None);
    }
    let decision = desk.decisions.get(place.id).await?;
    if decision
        .as_ref()
        .is_some_and(|entry| entry.decision.said.local_episode_of.is_some())
    {
        return Ok(None);
    }
    if decision.as_ref().is_some_and(|d| {
        d.decision.said.local_item.is_some() && d.decision.media_id.is_some()
    }) {
        return Ok(None);
    }
    let known = decision.map(|kept| kept.decision.candidates);
    let known = known.unwrap_or_default();
    let title = known.iter().find(|one| one.tmdb_id == tmdb_id);
    let (name, year) = match title {
        Some(title) => (title.title.clone(), title.year),
        None => {
            let catalog = state.metadata_provider();
            match catalog.about(subject, tmdb_id).await {
                Ok(about) => (about.title.name, about.title.year),
                Err(ProviderError::NotFound) => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
    };
    let now = desk.verdicts.title_now(&place).await?;
    let now = now.map(|title| title.tmdb_id);
    let effect = desk.reviews.effect(&place, subject, now, tmdb_id).await?;
    let mut folder = words::folder_name(&name, year.map(i32::from));
    let is_shared = known.iter().any(|one| {
        one.tmdb_id != tmdb_id && one.title == name && one.year == year
    });
    if is_shared {
        folder += &format!(" {{tmdb-{tmdb_id}}}");
    }
    let named = |title: (String, Option<i32>)| words::titled(&title.0, title.1);
    Ok(Some(wire::Effect {
        files: effect.files,
        replaces: effect.replaces.map(named),
        joins: effect.joins.map(named),
        people: effect.people,
        folder: Some(folder).filter(|name| *name != own_folder(&place)),
        program: desk.brought_by(&place).await?,
    }))
}

/// The name that says what something is: that of its folder, or of a film's
/// file beside others.
fn own_folder(place: &Place) -> &str {
    let path = Path::new(&place.path);
    let folder = match place.subject {
        Some(Subject::Film) => path.parent().and_then(Path::file_name),
        _ => path.file_name(),
    };
    folder.and_then(|name| name.to_str()).unwrap_or_default()
}

/// Carries out a decision about each of them, and records it as soon as that
/// is done. One that fails does not stop the others. An error says that
/// something was done, but could not be recorded.
pub async fn decide(
    state: &AppState,
    user: &User,
    author: &Author,
    decision: wire::Decision,
) -> error::Result<Decided> {
    let desk = Desk::of(state);
    let corrections = Corrections::of(state);
    let wire::Decision { ids, verdict } = decision;
    let (desk, corrections, verdict) = (&desk, &corrections, &verdict);
    let mut done = stream::iter(ids)
        .map(|id| async move {
            let by = (user, author);
            let result = desk.decide(corrections, by, &id, verdict).await;
            (id, result)
        })
        .buffered(AT_ONCE);
    let (mut decided, mut recorded) = (Decided::default(), Ok(()));
    while let Some((id, result)) = done.next().await {
        match result {
            Ok(added) => {
                decided.done.push(id);
                recorded = recorded.and(added);
            }
            Err(why) => decided.refused.push(Refused {
                id,
                why: why.to_string(),
            }),
        }
    }
    recorded.map(|()| decided)
}

impl Desk {
    /// Carries out a decision about one of them while nobody else decides
    /// about it, and says whether that is on record.
    async fn decide(
        &self,
        corrections: &Corrections,
        (user, author): (&User, &Author),
        id: &str,
        verdict: &Verdict,
    ) -> Result<error::Result<()>, Refusal> {
        let place = self.place(user.id, id).await.map_err(|error| {
            tracing::error!(%error, "a file was not looked up");
            Refusal::Failed
        })?;
        let turn = corrections.turn(place.ok_or(Refusal::Gone)?).await?;
        let place = turn.place();
        let library = Target::find_library(&self.pool, place.library_id);
        let library = library.await?;
        let before = self.state(place).await?;
        let mut along = match verdict {
            Verdict::Ignore
            | Verdict::Trailer
            | Verdict::LookAgain
            | Verdict::PublishLocal { .. }
            | Verdict::Attach { .. }
            | Verdict::Detach { .. }
            | Verdict::Unknown => Vec::new(),
            Verdict::Undo
                if ["ignored", "trailer"]
                    .iter()
                    .any(|state| before["state"] == *state) =>
            {
                Vec::new()
            }
            _ => self.reviews.along(place).await?,
        };
        let done = self.carry_out(corrections, &turn, user.id, verdict);
        let (action, what) = done.await?;
        tracing::info!(by = user.display_name, "{what}");
        let recorded = async {
            let mut after = self.state(place).await.inspect_err(|error| {
                tracing::error!(%error, "a decision was not recorded");
            })?;
            if !along.is_empty() {
                let more = along.len().saturating_sub(NAMED);
                along.truncate(NAMED);
                after["also"] = along.into();
                if more > 0 {
                    after["more"] = more.into();
                }
            }
            let change = Change::new(action, library, what);
            let change = change.before(before).after(after);
            author.record(&self.pool, change).await
        };
        Ok(recorded.await)
    }

    /// What title something has and how sure that is, for the record of
    /// changes. One that somebody chose counts before a scan stores it.
    async fn state(&self, place: &Place) -> error::Result<Value> {
        use Section::{Doubtful, Unmatched};

        let said = self.verdicts.about(place).await?;
        let verdict = said.as_ref().map(|said| said.verdict);
        let title = match said.and_then(|said| said.title) {
            Some((_, title)) => Some((title.tmdb_id, titled(&title))),
            None => self.listed(place).await?,
        };
        let state = match verdict {
            Some(match_verdicts::Verdict::Local) => "approved_local",
            Some(match_verdicts::Verdict::Ignore) => "ignored",
            Some(match_verdicts::Verdict::Trailer) => "trailer",
            Some(_) => "chosen",
            None => {
                let waits = self.reviews.waits(place.id).await?;
                match waits.map(|waiting| waiting.section) {
                    Some(Unmatched | Doubtful) => "doubtful",
                    _ if title.is_none() && place.subject.is_some() => {
                        "doubtful"
                    }
                    _ => "known",
                }
            }
        };
        let (tmdb, title) = title.unzip();
        let mut facts = json!({ "title": title, "tmdb": tmdb, "state": state });
        if verdict == Some(match_verdicts::Verdict::Local)
            && let Some(approved) =
                self.verdicts.approved_title(place.id).await?
        {
            facts["metadata_tmdb"] = json!(approved.linked.map(|a| a.tmdb));
        }
        Ok(facts)
    }

    /// The title that something has in the library, after its number at TMDB.
    async fn listed(
        &self,
        place: &Place,
    ) -> error::Result<Option<(u64, String)>> {
        let now = self.verdicts.title_now(place).await?;
        let Some((subject, now)) = place.subject.zip(now) else {
            return Ok(None);
        };
        let title = self.reviews.title_of(place, subject, now.tmdb_id).await?;
        Ok(title.map(|(name, year)| (now.tmdb_id, words::titled(&name, year))))
    }

    /// Does what somebody decided. Returns the name of that and a sentence
    /// about it, as in `Chose The Fall (2006) for The Fall/film.mkv`.
    async fn carry_out(
        &self,
        corrections: &Corrections,
        turn: &Turn,
        by: Uuid,
        verdict: &Verdict,
    ) -> Result<(&'static str, String), Refusal> {
        let place = turn.place();
        // Its folders in the library say what it is about.
        let folders = self.reviews.whereabouts(place).await?;
        let folders = folders.iter().skip(1).map(String::as_str);
        let name = folders.chain([file_name(&place.path)]);
        let mut name = name.collect::<Vec<_>>().join("/");
        if folder_of_links(&place.path).is_some() {
            name = format!("the links in {name}");
        }
        Ok(match verdict {
            Verdict::PublishLocal { versions } => {
                let version = versions
                    .get(&place.id.to_string())
                    .ok_or(Refusal::LocalChanged)?;
                corrections.publish_local(turn, *version, by).await?;
                (
                    "library.publish_local_title",
                    format!("Approved local title for {name}"),
                )
            }
            Verdict::Attach { tmdb, item, stamp } => {
                corrections
                    .local_metadata(turn, *item, *stamp, Some(*tmdb), by)
                    .await?;
                (
                    "library.attach_metadata",
                    format!("Attached TMDB {tmdb} to {name}"),
                )
            }
            Verdict::Detach { item, stamp } => {
                corrections
                    .local_metadata(turn, *item, *stamp, None, by)
                    .await?;
                (
                    "library.detach_metadata",
                    format!("Removed attached TMDB metadata from {name}"),
                )
            }
            Verdict::Choose { tmdb } => {
                let title = corrections.choose(turn, *tmdb, by).await?;
                (CHOOSE, format!("Chose {} for {name}", titled(&title)))
            }
            Verdict::ChooseBest => {
                let decision = self.decisions.get(place.id).await?;
                let decision = decision.map(|kept| kept.decision);
                let best = decision.as_ref().and_then(words::best);
                let best = best.ok_or(Refusal::NoBest)?.tmdb_id;
                let title = corrections.choose(turn, best, by).await?;
                (CHOOSE, format!("Chose {} for {name}", titled(&title)))
            }
            Verdict::Confirm => {
                let title = corrections.confirm(turn, by).await?;
                let what = format!("Confirmed {} for {name}", titled(&title));
                ("library.confirm_title", what)
            }
            Verdict::Ignore => {
                corrections.ignore(turn, by).await?;
                ("library.ignore_file", format!("Ignored {name}"))
            }
            Verdict::Trailer => {
                let film = corrections.trailer(turn, by).await?;
                let film = film.map(|film| format!(" of {}", titled(&film)));
                let of = film.unwrap_or_default();
                let what = format!("Kept {name} as a trailer{of}");
                ("library.keep_trailer_file", what)
            }
            Verdict::Undo => {
                let said = corrections.undo(turn).await?;
                let title = said.title.map(|(_, title)| titled(&title));
                let title = title.unwrap_or_default();
                let what = match said.verdict {
                    match_verdicts::Verdict::Local => {
                        format!("Withdrew local approval for {name}")
                    }
                    match_verdicts::Verdict::Ignore => {
                        format!("Stopped ignoring {name}")
                    }
                    match_verdicts::Verdict::Trailer => {
                        format!("{name} is no trailer any more")
                    }
                    match_verdicts::Verdict::Choose
                    | match_verdicts::Verdict::Confirm => {
                        format!("Took back {title} for {name}")
                    }
                };
                ("library.undo_title", what)
            }
            Verdict::LookAgain => {
                corrections.look_again(place).await?;
                ("library.look_again", format!("Had {name} looked up again"))
            }
            Verdict::Unknown => return Err(Refusal::Unknown),
        })
    }
}

fn next_page<T>(
    all: &mut Vec<T>,
    position: impl Fn(&T) -> (DateTime<Utc>, Uuid),
) -> anyhow::Result<Option<String>> {
    if all.len() <= PAGE {
        return Ok(None);
    }
    all.truncate(PAGE);
    let last = position(all.last().context("a page has something on it")?);
    Ok(Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&last)?)))
}

/// One that makes no sense begins with the first page.
fn read_cursor(cursor: &str) -> After {
    let position = URL_SAFE_NO_PAD.decode(cursor).ok()?;
    serde_json::from_slice(&position).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_loses_its_ending_and_nothing_else() {
        for (path, name) in [
            ("/films/holiday_export_final.mp4", "holiday_export_final"),
            ("/films/Dr. Strangelove", "Dr. Strangelove"),
            ("/series/Mr. Robot", "Mr. Robot"),
            ("/series/S.W.A.T", "S.W.A.T"),
            ("/films/Dune.2021", "Dune.2021"),
            ("/films/.hidden", ".hidden"),
        ] {
            assert_eq!(name_of(path, None), name);
        }
    }

    #[test]
    fn notes_settle_it_only_for_the_title_that_they_name() {
        use ferrex_core::domain::scan::actors::provider::evidence::{
            ProviderId, Source, Told,
        };
        let from = Source::Nfo;
        let told = |value| Told { value, from };
        let notes = |ids: Vec<_>, tmdb_id| {
            let said = Said {
                ids,
                ..Said::default()
            };
            let one = Candidate {
                tmdb_id,
                ..Candidate::default()
            };
            let fits = candidate(&one, &said).fits;
            fits.into_iter().find(|one| one.evidence == Evidence::Notes)
        };
        let fits = |ids, tmdb_id| notes(ids, tmdb_id).map(|one| one.fits);
        let named = || vec![told(ProviderId::Tmdb(14784))];
        assert_eq!(fits(named(), 14784), Some(Fits::Same));
        assert_eq!(fits(named(), 7), Some(Fits::Different));
        let elsewhere = vec![told(ProviderId::Imdb("tt0460791".into()))];
        assert_eq!(fits(elsewhere, 7), Some(Fits::Unknown));
        assert_eq!(fits(Vec::new(), 7), Some(Fits::Unknown));
    }
}
