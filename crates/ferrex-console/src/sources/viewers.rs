//! Who may watch from a source, as somebody decides it.

use super::{About, Asks, SourcesDesk};
use crate::{
    ask::{Answer, Method, Request, Trouble, read},
    origins::{AUDIENCE, Audience, Origin},
    people::People,
};
use std::collections::BTreeMap;
use uuid::Uuid;

/// The words above it.
pub const TITLE: &str = "Who may watch";
/// Everybody, or only some.
pub const CHOICES: [(bool, &str); 2] =
    [(true, "Everybody"), (false, "Only these accounts")];
/// What it means, and what it does not.
pub const MEANS: &str = "Everybody who may see the library still sees its \
                         titles. This decides who may play them from here.";
/// What to say once nobody is left.
pub const NOBODY: &str = "No account is chosen, so nobody can play them.";

/// What somebody decides about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// Everybody may, or only the accounts that are chosen.
    Everybody(bool),
    /// This account may, or not.
    Account(Uuid, bool),
}

/// What somebody has decided, for each source.
#[derive(Debug, Default)]
pub(super) struct Viewers {
    wishes: BTreeMap<Uuid, Wish>,
    /// Those who were chosen before everybody was let in.
    before: BTreeMap<Uuid, Vec<Uuid>>,
}

/// Who may watch, on its way to the server. It is shown as if it counted.
#[derive(Debug)]
struct Wish {
    viewers: Option<Vec<Uuid>>,
    /// Whether the server gets an older one first.
    waits: bool,
}

impl SourcesDesk {
    /// The only accounts that may watch from it, unless everybody may.
    fn kept_to<'a>(&'a self, one: &'a Origin) -> Option<&'a [Uuid]> {
        let wish = self.viewers.wishes.get(&one.id);
        wish.map_or(&one.viewers, |wish| &wish.viewers).as_deref()
    }

    /// Whether everybody may watch from it.
    pub fn is_for_everybody(&self, one: &Origin) -> bool {
        self.kept_to(one).is_none()
    }

    /// Whether nobody may.
    pub fn is_for_nobody(&self, one: &Origin) -> bool {
        self.kept_to(one).is_some_and(<[Uuid]>::is_empty)
    }

    /// The accounts to choose from, each with its name and whether it may
    /// watch. There are none while everybody may.
    pub fn viewers(
        &self,
        one: &Origin,
        people: Option<&People>,
    ) -> Vec<(Uuid, String, bool)> {
        let Some(some) = self.kept_to(one) else {
            return Vec::new();
        };
        let all = people.into_iter().flat_map(|all| &all.accounts);
        let all = all.map(|account| {
            let you = if account.you { " (you)" } else { "" };
            let name = format!("{}{you}", account.name);
            (account.id, name, some.contains(&account.id))
        });
        all.collect()
    }

    /// Somebody decides who may watch from a source.
    pub(crate) fn let_watch(
        &mut self,
        source: Uuid,
        who: Who,
        people: Option<&People>,
    ) -> Vec<Request> {
        let Some(one) = self.source(source) else {
            return Vec::new();
        };
        let now = self.kept_to(one).map(<[Uuid]>::to_vec);
        let Viewers { wishes, before } = &mut self.viewers;
        let viewers = match (who, now) {
            (Who::Everybody(true), Some(some)) => {
                before.insert(source, some);
                None
            }
            // Whoever goes back finds those who were chosen before. The first
            // time it is everybody, so that no film stops because of it.
            (Who::Everybody(false), None) => {
                let all = people.map(|all| all.accounts.iter());
                let all = all.map(|all| all.map(|one| one.id).collect());
                let some = before.remove(&source).or(all);
                if some.is_none() {
                    return Vec::new();
                }
                some
            }
            (Who::Account(id, may), Some(mut some)) => {
                some.retain(|one| *one != id);
                some.extend(may.then_some(id));
                Some(some)
            }
            // It is like that already.
            _ => return Vec::new(),
        };
        // Each names all who may, so they go one after the other.
        let waits = wishes.contains_key(&source);
        wishes.insert(source, Wish { viewers, waits });
        let request = (!waits).then(|| self.send_viewers(source));
        request.flatten().into_iter().collect()
    }

    fn send_viewers(&mut self, source: Uuid) -> Option<Request> {
        let wish = self.viewers.wishes.get_mut(&source)?;
        wish.waits = false;
        let viewers = wish.viewers.clone();
        let body = serde_json::to_string(&Audience { viewers }).ok();
        let about = About::Viewers(source);
        let asked = &mut self.asked;
        let mut asks = Asks { source, asked };
        Some(asks.send(about, Method::Put, AUDIENCE, body).1)
    }

    /// The server has taken that in, or not. Returns what to ask because of
    /// it.
    pub(crate) fn hear_viewers(
        &mut self,
        source: Uuid,
        answer: Answer,
    ) -> Result<Vec<Request>, Trouble> {
        let all = read(answer);
        let wishes = &mut self.viewers.wishes;
        let more = wishes.remove(&source).filter(|wish| wish.waits);
        let all = all?;
        let next = more.and_then(|wish| {
            self.viewers.wishes.insert(source, wish);
            self.send_viewers(source)
        });
        let mut requests = self.hear_all(all);
        requests.extend(next);
        Ok(requests)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    fn sent(request: &Request) -> Option<Vec<Uuid>> {
        let body = request.body.as_deref().unwrap();
        serde_json::from_str::<Audience>(body).unwrap().viewers
    }

    #[test]
    fn a_source_is_kept_to_some_accounts() {
        let people = sample::people();
        let [anna, ben] = [0, 1].map(|at| people.accounts[at].id);
        let mut desk = SourcesDesk::default();
        desk.hear_all(sample::origins());
        let id = sample::origins()[0].id;
        let may = |desk: &SourcesDesk| {
            let all = desk.viewers(desk.source(id).unwrap(), Some(&people));
            let all = all.into_iter().filter(|(_, _, may)| *may);
            all.map(|(_, name, _)| name).collect::<Vec<_>>()
        };
        let decide = |desk: &mut SourcesDesk, who| {
            desk.let_watch(id, who, Some(&people)).pop()
        };
        // As the server does it.
        let take = |desk: &mut SourcesDesk, request: Request| {
            let mut all = desk.all.clone().unwrap();
            all[0].viewers = sent(&request);
            let answer = Ok((200, sample::answer(&all)));
            desk.hear_viewers(id, answer).unwrap().pop()
        };

        assert!(desk.is_for_everybody(desk.source(id).unwrap()));
        let some = Who::Everybody(false);
        assert_eq!(desk.let_watch(id, some, None), [], "nobody knows them");
        let first = decide(&mut desk, some).unwrap();
        assert!(first.path.ends_with(&format!("{id}/audience")));
        assert_eq!(may(&desk), ["Anna (you)", "Ben", "Clara", "Guest"]);
        // Whoever is faster than the server loses nothing.
        assert_eq!(decide(&mut desk, Who::Account(ben, false)), None);
        assert_eq!(may(&desk), ["Anna (you)", "Clara", "Guest"]);
        let second = take(&mut desk, first).unwrap();
        assert_eq!(may(&desk), ["Anna (you)", "Clara", "Guest"]);
        assert_eq!(take(&mut desk, second), None);
        assert_eq!(may(&desk), ["Anna (you)", "Clara", "Guest"]);

        // Whoever lets everybody in by a slip gets the others back.
        let all = decide(&mut desk, Who::Everybody(true)).unwrap();
        assert_eq!(sent(&all), None);
        take(&mut desk, all);
        assert!(may(&desk).is_empty(), "there is nothing to choose");
        let again = decide(&mut desk, some).unwrap();
        take(&mut desk, again);
        assert_eq!(may(&desk), ["Anna (you)", "Clara", "Guest"]);

        // What the server refuses is as it was before.
        decide(&mut desk, Who::Account(anna, false)).unwrap();
        assert_eq!(may(&desk), ["Clara", "Guest"]);
        let refused = Ok((500, String::new()));
        assert!(desk.hear_viewers(id, refused).is_err());
        assert_eq!(may(&desk), ["Anna (you)", "Clara", "Guest"]);
    }
}
