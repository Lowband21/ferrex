//! What the console makes of shares: what the servers of friends may use
//! here. What the server tells about them is in [`crate::shares`].

pub mod draft;
pub mod shown;

use crate::{
    ask::{Ask, Method, Request, Trouble},
    clock::many,
    shares::{COLLECTIONS, Collection, Share, Stage, USE, Use},
};
use uuid::Uuid;

/// What a request about shares is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    /// To make a share, or to change one.
    Form,
    /// What is in this one, and what was watched.
    Use(Uuid),
    /// Titles that could be in one.
    Titles,
    /// Collections that could be in one.
    Collections,
}

/// Every share, and what is in the one that somebody looks at.
#[derive(Debug, Default)]
pub struct SharingDesk {
    /// All of them, once the server has told.
    pub all: Option<Vec<Share>>,
    /// Why it has not. An older one shares nothing.
    trouble: Option<String>,
    used: Option<(Uuid, Use)>,
    collections: Vec<Collection>,
}

fn get(about: About, path: String) -> Request {
    Request {
        ask: Ask::Share(0, about),
        method: Method::Get,
        path,
        body: None,
    }
}

impl SharingDesk {
    /// Why nobody can see any of them.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref().filter(|_| self.all.is_none())
    }

    /// The share with this id.
    pub fn share(&self, id: Uuid) -> Option<&Share> {
        self.all.iter().flatten().find(|one| one.id == id)
    }

    /// What is in a share and what was watched, once somebody knows it.
    pub fn used(&self, id: Uuid) -> Option<&Use> {
        let used = self.used.as_ref().filter(|(of, _)| *of == id);
        used.map(|(_, used)| used)
    }

    /// A share together with what is in it, once both are known.
    pub(crate) fn both(&self, id: Uuid) -> Option<(&Share, &Use)> {
        Some((self.share(id)?, self.used(id)?))
    }

    /// The collections that can be shared, once somebody knows them.
    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }

    /// `2 servers may play from here`.
    pub fn summary(&self) -> String {
        let all = self.all.iter().flatten();
        let open = all.filter(|one| one.stage == Stage::Active).count();
        match open {
            0 => "No server may play from here yet".into(),
            some => {
                let servers = many(some as u64, "server", "servers");
                format!("{servers} may play from here")
            }
        }
    }

    /// Somebody looks at this one.
    pub(crate) fn look_at(&self, id: Uuid) -> Vec<Request> {
        let path = USE.replace("{id}", &id.to_string());
        vec![get(About::Use(id), path), self.ask_collections()]
    }

    /// Somebody chooses what is in one, or wants to know what is.
    pub(crate) fn ask_collections(&self) -> Request {
        get(About::Collections, COLLECTIONS.to_owned())
    }

    pub(crate) fn hear_collections(&mut self, all: Vec<Collection>) {
        self.collections = all;
    }

    pub(crate) fn hear_all(&mut self, all: Vec<Share>) {
        self.all = Some(all);
    }

    pub(crate) fn failed(&mut self, trouble: &Trouble) {
        // One that does not answer may only start.
        self.trouble = trouble.status.map(|_| trouble.message.clone());
    }

    pub(crate) fn hear_use(&mut self, id: Uuid, used: Use) {
        self.used = Some((id, used));
    }
}
