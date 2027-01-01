//! The line on the page of a title that names the source that plays it.

use axum::{
    Extension, Json,
    extract::{self, State},
};
use ferrex_core::{
    api::{ApiResponse, types::plays_from::PlaysFrom},
    database::repositories::{
        origins::{self, Origin, viewers},
        title_sources::{self, Watched},
    },
    domain::content_access::AuthorizedCorpus,
    error::Result,
};
use sqlx::PgPool;
use std::collections::HashSet;
use uuid::Uuid;

use crate::infra::{
    app_state::AppState, errors::AppResult, playback::sources::Choosing,
};

/// Nobody asks a source for this. A title that somebody may not see has no
/// line for them, like one that does not exist.
pub async fn of_title(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    extract::Path(title): extract::Path<Uuid>,
) -> AppResult<Json<ApiResponse<PlaysFrom>>> {
    let pool = &state.postgres().pool().clone();
    let origins = origins::all(pool).await?;
    if origins.is_empty() {
        return Ok(Json(ApiResponse::success(PlaysFrom::default())));
    }
    let viewer = corpus.account_id();
    let have = match title_sources::file_of(pool, &corpus, title).await? {
        Some(goes_by) => {
            let plays = who_plays(pool, &origins, viewer, goes_by);
            HashSet::from([plays.await?])
        }
        None => title_sources::have_episodes(pool, &corpus, title).await?,
    };
    let mut sources = Vec::new();
    for origin in origins.iter().filter(|one| have.contains(&Some(one.id))) {
        let may = viewers::may_watch(pool, viewer, origin.id).await?;
        let away = if may { away(origin) } else { Some(Away::Kept) };
        sources.push((origin.name.as_str(), away));
    }
    let is_part = have.contains(&None);
    Ok(Json(ApiResponse::success(line(&sources, is_part))))
}

/// Who has what plays when somebody opens a film or an episode that goes by
/// this file. `None` is this server itself.
async fn who_plays(
    pool: &PgPool,
    origins: &[Origin],
    viewer: Uuid,
    (file, has_it): (Uuid, Option<Uuid>),
) -> Result<Option<Uuid>> {
    let title = title_sources::of_file(pool, file, viewer).await?;
    let Some(title) = title.filter(|title| !title.sources.is_empty()) else {
        // All of it is kept from them.
        return Ok(has_it);
    };
    let watched = match title.sources.len() {
        1 => Watched::default(),
        _ => title_sources::watched(pool, viewer, title.id).await?,
    };
    let choosing = Choosing::new(title, watched, file, None, None);
    let is_away = |id: Uuid| {
        let mut all = origins.iter();
        all.any(|one| one.id == id && away(one).is_some())
    };
    let plays = choosing.source(choosing.opens(is_away));
    Ok(plays.and_then(|one| one.from.as_ref().map(|from| from.id)))
}

/// Why nothing comes from a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Away {
    Silent,
    /// Only an administrator can change that.
    Closed,
    /// It is for other accounts.
    Kept,
}

fn away(origin: &Origin) -> Option<Away> {
    if !origin.enabled {
        return Some(Away::Closed);
    }
    let (code, _) = origin.trouble.as_ref()?;
    match code.as_str() {
        "source-offline" => Some(Away::Silent),
        "source-sign-in" | "source-ended" | "source-waiting" => {
            Some(Away::Closed)
        }
        // Its films can play all the same.
        _ => None,
    }
}

/// What to say about the sources that a title plays from. `is_part` is set if
/// this server has some of its episodes as well.
fn line(sources: &[(&str, Option<Away>)], is_part: bool) -> PlaysFrom {
    let away = sources.iter().find_map(|(_, away)| *away);
    let named = sources.iter().filter(|(_, why)| *why == away);
    let named: Vec<&str> = named.map(|(name, _)| *name).collect();
    let (names, is_one) = match *named {
        [] => return PlaysFrom::default(),
        [one] => (one.to_owned(), true),
        [one, other] => (format!("{one} and {other}"), false),
        _ => (format!("{} sources", named.len()), false),
    };
    let words = match away {
        None if is_part => format!("Some episodes from {names}"),
        None => format!("From {names}"),
        Some(Away::Silent) if is_one => format!("{names} does not answer"),
        Some(Away::Silent) => format!("{names} do not answer"),
        Some(Away::Closed) => format!("No access to {names}"),
        Some(Away::Kept) if is_one => {
            format!("{names} is not for this account")
        }
        Some(Away::Kept) => format!("{names} are not for this account"),
    };
    PlaysFrom {
        words: Some(words),
        is_away: away.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(sources: &[(&str, Option<Away>)], is_part: bool) -> String {
        let line = line(sources, is_part);
        let is_away = sources.iter().any(|(_, away)| away.is_some());
        assert_eq!(line.is_away, is_away);
        line.words.unwrap()
    }

    #[test]
    fn a_page_names_the_sources_of_its_title() {
        let (tv, bob, olive) =
            (("North TV", None), ("Bob", None), ("Olive", None));
        assert_eq!(line(&[], false), PlaysFrom::default());
        assert_eq!(line(&[], true), PlaysFrom::default());
        assert_eq!(said(&[tv], false), "From North TV");
        assert_eq!(said(&[tv], true), "Some episodes from North TV");
        assert_eq!(said(&[tv, bob], false), "From North TV and Bob");
        assert_eq!(
            said(&[tv, bob, olive], true),
            "Some episodes from 3 sources"
        );
    }

    #[test]
    fn a_page_says_from_where_nothing_comes() {
        let (silent, closed) = (Some(Away::Silent), Some(Away::Closed));
        let tv = ("North TV", silent);
        assert_eq!(said(&[tv], false), "North TV does not answer");
        // Those that answer are not what somebody has to know then.
        let bob = ("Bob", None);
        assert_eq!(said(&[bob, tv], true), "North TV does not answer");
        let both = [tv, ("Bob", silent)];
        assert_eq!(said(&both, false), "North TV and Bob do not answer");
        assert_eq!(said(&[("Bob", closed), tv], false), "No access to Bob");
        let kept = ("North TV", Some(Away::Kept));
        assert_eq!(said(&[kept], false), "North TV is not for this account");
    }
}
