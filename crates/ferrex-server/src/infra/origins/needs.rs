//! What an administrator hears on the overview about sources, and about
//! servers that wait for an answer.

use super::sentence;
use crate::infra::{
    app_state::AppState,
    needs::{Found, stored},
};
use chrono::{DateTime, TimeDelta, Utc};
use ferrex_console::health::{Remedy, Weight};
use ferrex_core::database::repositories::{
    origins::{self, Kind, Origin},
    shares::{self, Share, Stage},
};

/// Whoever is away often comes back without any help.
const PATIENCE: TimeDelta = TimeDelta::minutes(30);
/// So long before access ends, somebody can still renew it in time.
const WARNING: TimeDelta = TimeDelta::days(7);

/// What needs somebody, if the database answers.
pub(crate) async fn needs(state: &AppState) -> Option<Vec<Found>> {
    let database = state.postgres();
    let origins = stored(origins::all(database.pool())).await?;
    let shares = stored(shares::all(database.pool())).await?;
    let now = Utc::now();
    let troubles = origins.iter().filter_map(|one| about(one, now));
    Some(troubles.chain(shares.iter().filter_map(asks)).collect())
}

fn about(origin: &Origin, now: DateTime<Utc>) -> Option<Found> {
    if !origin.enabled {
        return None;
    }
    let name = &origin.name;
    let found = |weight, title, detail| Found {
        key: format!("source:{}", origin.id),
        weight,
        title,
        detail,
        remedy: Some(Remedy::OpenSources {
            one: Some(origin.id),
            share: false,
        }),
        unnamed: None,
    };
    let Some((code, since)) = &origin.trouble else {
        let ends = origin.access_ends?;
        return (ends - now < WARNING).then(|| {
            let day = ends.format("%-d %B");
            let title = format!("The access to {name} ends on {day}");
            let detail = "Its titles no longer play after that, unless \
                          somebody renews it there."
                .into();
            found(Weight::Notice, title, detail)
        });
    };
    let (title, detail) = match code.as_str() {
        // It is up to somebody else now.
        "source-waiting" => return None,
        "source-offline" if now - *since < PATIENCE => return None,
        "source-ended" if origin.kind == Kind::Peer => (
            format!("{name} no longer shares anything"),
            "Its owner has ended the share, so its titles have left your \
             libraries. Ask them for a new invitation, or disconnect it."
                .into(),
        ),
        "source-ended" => (
            format!("The access to {name} has ended"),
            "It has run out, or somebody has blocked it. Its titles do not \
             play until it is renewed there."
                .into(),
        ),
        code => {
            let title = match code {
                "source-offline" => format!("{name} does not answer"),
                "source-sign-in" => {
                    format!("{name} does not accept its sign-in")
                }
                _ => format!("Something is wrong with {name}"),
            };
            (
                title,
                format!(
                    "{} Until then, its titles do not play.",
                    sentence(code)
                ),
            )
        }
    };
    Some(found(Weight::Attention, title, detail))
}

/// Another server that has used an invitation.
fn asks(share: &Share) -> Option<Found> {
    let them = share.caller_name.as_deref().unwrap_or("Another server");
    (share.stage == Stage::Asked).then(|| Found {
        key: format!("source:{}", share.id),
        weight: Weight::Attention,
        title: format!("{them} waits for an answer"),
        detail: format!(
            "It has used your invitation to the share {}. Compare the digits \
             with its owner before you let it in.",
            share.name
        ),
        remedy: Some(Remedy::OpenSources {
            one: Some(share.id),
            share: true,
        }),
        unnamed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn origin(kind: Kind, trouble: Option<(&str, DateTime<Utc>)>) -> Origin {
        Origin {
            id: Uuid::from_u128(1),
            kind,
            name: "Aunt Olive".into(),
            address: "http://olive.example.org/".into(),
            home: false,
            has_login: true,
            live: false,
            enabled: true,
            position: 0,
            allowed_streams: None,
            stream_limit: None,
            access_ends: None,
            trouble: trouble.map(|(code, since)| (code.to_owned(), since)),
            answered_at: None,
            code: None,
            revision: 0,
        }
    }

    #[test]
    fn only_what_somebody_can_change_is_told() {
        let now = Utc::now();
        let earlier = now - TimeDelta::hours(1);
        let title = |kind, code, since| {
            let one = origin(kind, Some((code, since)));
            about(&one, now).map(|found| found.title)
        };
        let provider = |code, since| title(Kind::Xtream, code, since);
        assert_eq!(provider("source-offline", now), None, "it may come back");
        let cases = [
            ("source-offline", "Aunt Olive does not answer"),
            ("source-sign-in", "Aunt Olive does not accept its sign-in"),
            ("source-ended", "The access to Aunt Olive has ended"),
            ("source-unexpected", "Something is wrong with Aunt Olive"),
        ];
        for (code, expected) in cases {
            assert_eq!(provider(code, earlier).as_deref(), Some(expected));
        }
        assert_eq!(title(Kind::Peer, "source-waiting", earlier), None);
        assert_eq!(
            title(Kind::Peer, "source-ended", now).as_deref(),
            Some("Aunt Olive no longer shares anything")
        );

        let mut one = origin(Kind::Xtream, None);
        assert!(about(&one, now).is_none());
        one.access_ends = Some(now + TimeDelta::days(30));
        assert!(about(&one, now).is_none(), "that is far away");
        one.access_ends = Some(now + TimeDelta::days(3));
        let found = about(&one, now).expect("somebody has to renew it");
        assert_eq!(found.weight, Weight::Notice);
        one.enabled = false;
        assert!(about(&one, now).is_none(), "nobody uses it");
    }
}
