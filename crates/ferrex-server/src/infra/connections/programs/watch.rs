//! Sees to it that programs go on telling this server what they do.
//!
//! Each side can lose the other. A program moves, gets another key or loses
//! our webhook with its database, and a container of this server can have
//! another address each time it starts. Those that somebody set up by hand
//! let nobody look at them, so they are left alone.

use super::{
    Checked, DAY, Has, Program, Trouble, Webhook,
    api::{Api, goes_by},
    find_folders, forget, libraries, part, places, register, remember_titles,
};
use crate::infra::{
    app_state::AppState,
    connections::{ChangeError, Connections, file::Entries, reach::Failure},
};
use chrono::Utc;
use serde_json::Value;
use std::time::Duration;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Between two looks.
const LOOK: Duration = Duration::from_secs(5 * 60);
/// This server has to be there itself before a program can get through.
const START: Duration = Duration::from_secs(20);

/// Looks after them until the server stops.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let all = state.connections().clone();
    // Somebody can have edited the file while the server was off.
    let mut known: Entries<Program> = all.0.before.programs.clone();
    let mut pause = START;
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = sleep(pause) => {}
            () = all.0.programs.changed.notified() => {}
        }
        pause = LOOK;
        let now = all.now();
        // Whoever takes one out of the file is rid of its webhook as well.
        let gone = known
            .iter()
            .filter(|(id, _)| !now.programs.contains_key(*id));
        let mut left = Entries::new();
        for (id, program) in gone {
            if !forget(&state, id).await {
                // The next look does it.
                left.insert(id.clone(), program.clone());
            }
            if let Err(why) = part(id, program).await {
                let (name, why) = (&program.name, why.why);
                info!(name, "it may still have a webhook to here: {why}");
            }
        }
        known.clone_from(&now.programs);
        known.extend(left);
        for id in now.programs.keys() {
            look_after(&state, id, true).await;
        }
    }
}

/// Looks whether one of them is as it should be, and puts right what it can.
/// Its `titles` are only read now and then, since that can take minutes.
pub async fn look_after(state: &AppState, id: &str, titles: bool) {
    let all = state.connections();
    let find = || all.now().programs.get(id).cloned();
    let Some(mut program) = find() else { return };
    if program.is_by_hand() {
        // Somebody took its address away, and nothing would end this.
        all.stands(id, |standing| standing.trouble = None);
        return;
    }
    let found = Api::find(&program.address, &program.key).await;
    if let Ok((api, _)) = &found
        && api.address != program.address
    {
        // Whoever wrote it into the file may have left out `http://`.
        correct(all, id, &program.address, &api.address);
        program.address.clone_from(&api.address);
    }
    let found = match found {
        Ok(found) => check(state, id, &program, found, titles).await,
        Err(why) => Err(why),
    };
    let same =
        |now: Program| now.address == program.address && now.key == program.key;
    if !find().is_some_and(same) {
        // Somebody changed it meanwhile. That was a look at something else.
        return;
    }
    let mut news = false;
    let why = found.as_ref().err().map(|failure| failure.why.clone());
    all.stands(id, |standing| {
        let before = standing.trouble.take();
        let told = before.as_ref().map(|trouble| &trouble.why);
        news = told != why.as_ref();
        let failure = found.err();
        standing.trouble =
            failure.map(|one| Trouble::after(one, before, Utc::now()));
    });
    match why {
        Some(why) if news => warn!(name = program.name, "no connection: {why}"),
        None if news => info!(name = program.name, "it is connected again"),
        _ => {}
    }
}

/// Writes down where a program really is.
fn correct(all: &Connections, id: &str, before: &str, address: &str) {
    let saved = all.learn(|all| {
        let program = all.programs.get_mut(id).ok_or(ChangeError::Gone)?;
        if program.address == before {
            address.clone_into(&mut program.address);
        }
        Ok(())
    });
    if let Err(error) = saved {
        warn!(%error, "cannot correct the address of a program");
    }
}

async fn check(
    state: &AppState,
    id: &str,
    program: &Program,
    (api, version): (Api, String),
    titles: bool,
) -> Result<(), Failure> {
    let all = state.connections();
    let before = all.standing(id);
    let known = before.lists();
    let lists = match known {
        Some(known) if before.version.as_ref() == Some(&version) => known,
        // It may have learned something new, or be another program.
        _ => api.lists().await?,
    };
    if known.is_some_and(|known| known != lists) {
        return Err(Failure::lasting(format!(
            "At its address is another program now, which calls itself {}. \
             Connect that one on its own",
            api.name
        )));
    }
    let api = api.called(&program.name);
    let there = api.folders().await?;
    let news = before.folders != there;
    all.stands(id, |standing| {
        standing.version = Some(version);
        standing.can_list(lists);
        standing.folders.clone_from(&there);
        if news {
            // The next long look finds out what lies in them.
            standing.read = None;
        }
    });
    let libraries = libraries(state).await.into_iter();
    let libraries: Vec<_> = libraries.flat_map(|one| one.paths).collect();
    let mut places = (program.folders.clone(), libraries);
    let read = before.read.is_some_and(|one| one.holds(&places));
    if titles && (news || !read) {
        let titles = api.titles(lists).await?;
        let has = Has {
            lists,
            folders: &there,
            titles: &titles,
        };
        let mut folders = program.folders.clone();
        find_folders(state, Some(program), &api, has, &mut folders).await;
        let lasts = remember_titles(state, id, &folders, &titles).await;
        let mut learned = folders.clone();
        let saved = all.learn(|all| {
            let program = all.programs.get_mut(id).ok_or(ChangeError::Gone)?;
            // What somebody entered meanwhile counts more.
            learned.retain(|there, _| !program.folders.contains_key(there));
            program.folders.extend(learned.clone());
            Ok(())
        });
        if let Err(error) = &saved {
            warn!(%error, "cannot keep what the folders are called here");
        }
        all.stands(id, |standing| {
            if saved.is_ok() {
                standing.learned.extend(learned);
                places.0 = folders;
            }
            standing.read = Some(Checked::now(places, lasts));
        });
    }
    listen(state, id, &api).await
}

/// Sees to it that the program has a webhook to this server. That has to show
/// now and then that it gets through, and also when something is wrong or
/// different.
pub(super) async fn listen(
    state: &AppState,
    id: &str,
    api: &Api,
) -> Result<(), Failure> {
    let all = state.connections();
    let _turn = all.0.programs.turn.lock().await;
    let now = all.now();
    let known = now
        .programs
        .get(id)
        .filter(|one| one.address == api.address);
    let Some(program) = known else { return Ok(()) };
    let standing = all.standing(id);
    let tried = standing.tried;
    let tried = tried.is_some_and(|one| one.holds(&program.webhook()));
    let hook = api.hooks(id).await?.into_iter().next();
    let works = match &hook {
        Some(_) if program.hash.is_empty() => false,
        Some(_) if tried && standing.trouble.is_none() => return Ok(()),
        Some(hook) => {
            goes_by(hook, &program.reach) && arrives(all, api, id, hook).await
        }
        None => false,
    };
    let webhook = if works {
        program.webhook()
    } else {
        enter(state, id, program, api).await?
    };
    let tried = Some(Checked::now(webhook, DAY));
    all.stands(id, |standing| standing.tried = tried);
    Ok(())
}

/// Whether a message arrives here that this webhook sends. At its address
/// can be something else that is glad to get it.
async fn arrives(all: &Connections, api: &Api, id: &str, hook: &Value) -> bool {
    let heard = || all.seen(|seen| seen.programs.get(id).copied());
    let before = heard();
    api.test(hook).await.is_ok() && heard() != before
}

/// Has the program tell this server what it does, and writes down how.
async fn enter(
    state: &AppState,
    id: &str,
    program: &Program,
    api: &Api,
) -> Result<Webhook, Failure> {
    let all = state.connections();
    let passing = |error: ChangeError| Failure::passing(error.to_string());
    // Nobody lets it in with a key that cannot be saved.
    all.can_change().map_err(passing)?;
    let known = [Some(program.reach.clone()), None];
    let places = places(state, Some(api), known).await;
    let registered = register(all, api, id, &places).await;
    let (reach, expected) = registered.map_err(|no| {
        if no.tried.is_empty() {
            return no.why;
        }
        let why = format!(
            "{}. Change the connection and enter where it finds Ferrex",
            no.why.why
        );
        Failure { why, ..no.why }
    })?;
    let hash = expected.hash.clone();
    let webhook = Webhook { reach, hash };
    let saved = all.learn(|all| {
        let program = all.programs.get_mut(id).ok_or(ChangeError::Gone)?;
        program.reach.clone_from(&webhook.reach);
        program.hash.clone_from(&webhook.hash);
        Ok(())
    });
    drop(expected);
    saved.map_err(passing)?;
    info!(name = program.name, "it tells this server what it does");
    Ok(webhook)
}
