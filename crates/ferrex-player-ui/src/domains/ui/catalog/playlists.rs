//! A playlist editor on the active library surface. It shares the connection,
//! navigation token, content scope and playback owner with normal browsing.
use super::*;

#[derive(Clone)]
pub enum ListInput {
    Index,
    Back,
    Name(String),
    New,
    SaveQueue,
    Smart,
    Open(usize),
    Add(usize),
    More,
    Rename,
    Delete,
    Remove(usize),
    Earlier(usize),
    Play(Option<usize>),
    Solo,
}

#[derive(Default)]
pub(super) struct Panel {
    pub visible: bool,
    pub name: String,
    pub page: Option<CatalogPlaylists>,
    pub selected: Option<CatalogPlaylist>,
    pub next: Option<CatalogCall>,
    pub confirming: bool,
    pub picked: Option<usize>,
    editing: bool,
}

fn ask(
    s: &mut Surface,
    action: CatalogListAction,
) -> Option<Task<DomainMessage>> {
    let call = s.session()?.playlists(&s.selected()?.id, action).ok()?;
    s.lists.visible = true;
    s.notice = None;
    s.lists.confirming = false;
    s.lists.picked = None;
    Some(s.request(call))
}

fn current(s: &Surface) -> Vec<CatalogTarget> {
    s.detail
        .as_ref()
        .filter(|d| !d.choices.is_empty())
        .map(|d| d.summary.target.clone())
        .into_iter()
        .collect()
}

pub(super) fn act(
    s: &mut Surface,
    input: ListInput,
) -> Option<Task<DomainMessage>> {
    use CatalogListAction as A;
    use ListInput as I;
    let selected = || s.lists.selected.clone();
    let entry = |i: usize| {
        s.lists
            .page
            .as_ref()?
            .entries
            .get(i)
            .map(|row| row.id.clone())
    };
    let list = |i: usize| s.lists.page.as_ref()?.lists.get(i).cloned();
    let name = s.lists.name.trim().to_owned();
    if matches!(input, I::New | I::Smart | I::SaveQueue | I::Rename)
        && name.is_empty()
    {
        s.notice = Some("Enter a playlist name first.".into());
        return Some(Task::none());
    }
    let action = match input {
        I::Back if s.lists.picked.is_some() => {
            s.lists.picked = None;
            s.nav.refresh();
            return Some(Task::none());
        }
        I::Back if s.lists.selected.is_none() => {
            if s.occupied() {
                return Some(Task::none());
            }
            s.nav.refresh();
            s.busy = false;
            s.lists = Default::default();
            s.notice = None;
            return Some(Task::none());
        }
        I::Index | I::Back => {
            s.lists = Default::default();
            A::Index
        }
        I::Name(text) => {
            if text.len() <= 256 {
                s.lists.name = text;
            }
            return Some(Task::none());
        }
        I::More => return Some(s.request(s.lists.next.clone()?)),
        I::Open(i) => {
            let list = list(i)?;
            s.lists.selected = Some(list.clone());
            s.lists.name.clone_from(&list.name);
            s.lists.page = None;
            A::Read { list }
        }
        I::New | I::Smart | I::SaveQueue => {
            let smart = matches!(input, I::Smart);
            let items = if matches!(input, I::SaveQueue) {
                let queue = &s.sequence.lineup;
                let total = queue.window(0, 0).total;
                if total > 2048 {
                    s.notice = Some(
                        "Choose up to 2,048 tracks when saving a queue.".into(),
                    );
                    return Some(Task::none());
                }
                (0..total)
                    .step_by(100)
                    .flat_map(|start| queue.window(start, 100).rows)
                    .map(|slot| slot.title.target)
                    .collect()
            } else if smart {
                Vec::new()
            } else {
                current(s)
            };
            let rule = smart.then(|| CatalogRule {
                view: match s.shelf {
                    "favorites" | "top" | "videos" | "unplayed" | "recent"
                    | "resume" | "rated" | "episodes" | "films" | "songs" => {
                        s.shelf
                    }
                    "genres" => s.shelf,
                    _ if s.refinement().is_some() => s.shelf,
                    _ if s.local_video() => "all",
                    _ => "songs",
                }
                .into(),
                query: s.search.clone(),
                minimum_rating: 0,
                favorites_only: false,
                unplayed_only: false,
            });
            A::Create { name, items, rule }
        }
        I::Rename => A::Rename {
            list: selected()?,
            name,
        },
        I::Delete if !s.lists.confirming => {
            s.lists.confirming = true;
            return Some(Task::none());
        }
        I::Delete => A::Delete { list: selected()? },
        I::Add(i) => A::Append {
            list: list(i)?,
            items: current(s),
        },
        I::Remove(i) => A::Remove {
            list: selected()?,
            entry: entry(i)?,
        },
        I::Earlier(i) => A::Move {
            list: selected()?,
            entry: entry(i)?,
            before: Some(entry(i.checked_sub(1)?)?),
        },
        I::Play(Some(index)) if selected()?.supports_group() => {
            let picked = s.lists.page.as_ref()?.entries.get(index)?;
            if picked.title.available {
                s.lists.picked = Some(index);
                s.lists.confirming = false;
                s.nav.refresh();
            } else {
                s.notice = Some("That recording is unavailable.".into());
            }
            return Some(Task::none());
        }
        I::Play(None) if selected()?.supports_group() => {
            return Some(Task::none());
        }
        I::Play(_) | I::Solo => {
            let index = match input {
                I::Solo if selected()?.supports_group() => {
                    Some(s.lists.picked?)
                }
                I::Play(index) => index,
                _ => return Some(Task::none()),
            };
            let first = s
                .session()?
                .playlists(&s.selected()?.id, A::Read { list: selected()? })
                .ok()?;
            let start =
                index.map(entry).unwrap_or_else(|| Some(String::new()))?;
            s.lists.picked = None;
            return Some(play(s, first, start));
        }
    };
    s.lists.editing = !matches!(action, A::Index | A::Read { .. });
    ask(s, action)
}

pub(super) fn received(
    s: &mut Surface,
    page: CatalogPlaylists,
    next: Option<CatalogCall>,
) -> Task<DomainMessage> {
    if std::mem::take(&mut s.lists.editing) {
        if let Some(list) = page.lists.into_iter().next() {
            s.lists.selected = Some(list.clone());
            s.lists.name.clone_from(&list.name);
            s.lists.page = None;
            return ask(s, CatalogListAction::Read { list })
                .unwrap_or_else(Task::none);
        }
        return act(s, ListInput::Index).unwrap_or_else(Task::none);
    }
    if s.lists.selected.is_some() {
        s.lists.selected = page.lists.first().cloned();
    }
    s.lists.picked = None;
    s.lists.next = next;
    s.lists.page = Some(page);
    Task::none()
}

fn play(
    s: &mut Surface,
    first: CatalogCall,
    start: String,
) -> Task<DomainMessage> {
    let connection = s.connection.clone();
    let publication = s.lists.selected.clone();
    s.nav.refresh();
    s.busy = true;
    s.reviewing = false;
    let token = s.token();
    Task::perform(
        async move {
            let mut order = CatalogLineup::default();
            order.from_playlist(publication.as_ref()?).ok()?;
            let mut cursor = Some(first);
            let mut selected = None;
            let mut count = 0;
            while let Some(call) = cursor.take() {
                let result = connection.exchange(&call).await.ok()?;
                let CatalogData::Playlists(page) = result.data else {
                    return None;
                };
                let mut rows = Vec::with_capacity(page.entries.len());
                for e in page.entries {
                    count += 1;
                    if e.id == start {
                        selected = Some(count);
                    }
                    rows.push(e.title);
                }
                if !order.insert(rows, false) {
                    return None;
                }
                cursor = result.next;
            }
            if !start.is_empty() {
                order.choose(selected?)?;
            } else if !order.current()?.title.available {
                order.advance(false, false)?;
            }
            Some(Arc::new(order))
        },
        move |result| msg(Message::Ordered(token, result)),
    )
}
