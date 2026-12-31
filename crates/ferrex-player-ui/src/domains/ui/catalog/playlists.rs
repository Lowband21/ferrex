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
    SaveDocked(Visit),
    Edit,
    Previous,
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
    pub form: bool,
    editing: bool,
    // Retain checked continuations, never entire pages of titles and art.
    pages: Vec<Page>,
    pending: Option<Page>,
}

#[derive(Clone)]
struct Page {
    call: CatalogCall,
    start: usize,
    before: Option<String>,
}

impl Panel {
    pub fn start(&self) -> usize {
        self.pages.last().map_or(0, |p| p.start)
    }

    fn previous_entry(&self) -> Option<String> {
        self.pages.last()?.before.clone()
    }
}

pub(super) fn docked(state: &State, s: &Surface) -> Option<Visit> {
    let output = state.catalog.listening.as_ref()?;
    (minimized(state)
        && !output.playlist_output
        && output.current(state)
        && output.selected()?.id == s.selected()?.id
        && output.sequence.lineup.current().is_some())
    .then(|| output.token())
}

pub(super) fn save_docked(
    state: &mut State,
    visit: Visit,
) -> Task<DomainMessage> {
    let Some(s) = state.catalog.surface.as_ref() else {
        return Task::none();
    };
    if s.busy
        || !visible(state)
        || !s.lists.visible
        || s.lists.selected.is_some()
    {
        return Task::none();
    }
    let items = state
        .catalog
        .listening
        .as_ref()
        .filter(|_| docked(state, s) == Some(visit))
        .and_then(|output| targets(&output.sequence.lineup));
    let s = state.catalog.surface.as_mut().unwrap();
    save_queue(s, items).unwrap_or_default()
}

fn targets(queue: &CatalogLineup) -> Option<Vec<CatalogTarget>> {
    let total = queue.window(0, 0).total;
    (1..=2048).contains(&total).then(|| {
        (0..total)
            .step_by(100)
            .flat_map(|start| queue.window(start, 100).rows)
            .map(|slot| slot.title.target)
            .collect()
    })
}

fn save_queue(
    s: &mut Surface,
    items: Option<Vec<CatalogTarget>>,
) -> Option<Task<DomainMessage>> {
    let Some(items) = items else {
        s.notice = Some(
            "Check the current queue and choose up to 2,048 tracks.".into(),
        );
        return Some(Task::none());
    };
    let name = s.lists.name.trim().to_owned();
    if name.is_empty() {
        s.notice = Some("Enter a playlist name first.".into());
        return Some(Task::none());
    }
    ask(
        s,
        CatalogListAction::Create {
            name,
            items,
            rule: None,
        },
    )
}

fn read_page(s: &mut Surface, page: Page) -> Task<DomainMessage> {
    s.notice = None;
    let task = s.request(page.call.clone());
    s.lists.editing = false;
    s.lists.pending = Some(page);
    task
}

fn ask(
    s: &mut Surface,
    action: CatalogListAction,
) -> Option<Task<DomainMessage>> {
    let editing = !matches!(
        action,
        CatalogListAction::Index | CatalogListAction::Read { .. }
    );
    let Ok(call) = s.session()?.playlists(&s.selected()?.id, action) else {
        s.notice = Some(
            "Check the playlist name, permissions and current selection."
                .into(),
        );
        return Some(Task::none());
    };
    s.lists.editing = editing;
    s.lists.visible = true;
    s.notice = None;
    s.lists.confirming = false;
    s.lists.picked = None;
    Some(if editing {
        s.request(call)
    } else {
        s.lists.pages.clear();
        read_page(
            s,
            Page {
                call,
                start: 0,
                before: None,
            },
        )
    })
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
    if matches!(input, I::New | I::Smart | I::Rename) && name.is_empty() {
        s.notice = Some("Enter a playlist name first.".into());
        return Some(Task::none());
    }
    let action = match input {
        I::Back if s.occupied() => return Some(Task::none()),
        I::Back if s.lists.confirming => {
            s.lists.confirming = false;
            return Some(Task::none());
        }
        I::Back if s.lists.form => return act(s, I::Edit),
        I::Edit => {
            s.lists.form = !s.lists.form;
            s.lists.name = selected().map_or_else(String::new, |l| l.name);
            s.lists.confirming = false;
            s.notice = None;
            return Some(if s.lists.form {
                crate::common::input_focus::main("playlist-name")
            } else {
                Task::none()
            });
        }
        I::SaveDocked(_) => return None,
        I::SaveQueue => return save_queue(s, targets(&s.sequence.lineup)),
        I::Back if s.lists.picked.is_some() => {
            s.lists.picked = None;
            s.nav.refresh();
            return Some(Task::none());
        }
        I::Back if s.lists.selected.is_none() => {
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
        I::More => {
            if s.lists.pages.is_empty() {
                // A visibility change reloads the first page independently.
                let list = selected()?;
                let call = s
                    .session()?
                    .playlists(&s.selected()?.id, A::Read { list })
                    .ok()?;
                s.lists.pages.push(Page {
                    call,
                    start: 0,
                    before: None,
                });
            }
            let page = s.lists.page.as_ref()?;
            let next = Page {
                call: s.lists.next.clone()?,
                start: s.lists.start()
                    + if s.lists.selected.is_some() {
                        page.entries.len()
                    } else {
                        page.lists.len()
                    },
                before: page.entries.last().map(|e| e.id.clone()),
            };
            return Some(read_page(s, next));
        }
        I::Previous => {
            let index = s.lists.pages.len().checked_sub(2)?;
            let previous = s.lists.pages[index].clone();
            return Some(read_page(s, previous));
        }
        I::Open(i) => {
            let list = list(i)?;
            s.lists.selected = Some(list.clone());
            s.lists.name.clone_from(&list.name);
            s.lists.page = None;
            A::Read { list }
        }
        I::New | I::Smart => {
            let smart = matches!(input, I::Smart);
            let items = if smart { Vec::new() } else { current(s) };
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
            before: Some(if i == 0 {
                s.lists.previous_entry()?
            } else {
                entry(i - 1)?
            }),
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
    ask(s, action)
}

pub(super) fn received(
    s: &mut Surface,
    page: CatalogPlaylists,
    next: Option<CatalogCall>,
) -> Task<DomainMessage> {
    s.lists.form = false;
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
    let first = s.lists.page.is_none();
    s.lists.page = Some(page);
    if let Some(loaded) =
        s.lists.pending.take().filter(|p| !first || p.start == 0)
    {
        s.lists.pages.retain(|p| p.start < loaded.start);
        s.lists.pages.push(loaded);
    } else {
        // Sharing changes refresh the first page with a new revision.
        s.lists.pages.clear();
    }
    if s.selected().is_some_and(|folder| folder.family == "music") {
        s.art()
    } else {
        Task::none()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_queue_preserves_duplicates_in_audible_order_across_windows() {
        let mut queue = CatalogLineup::default();
        assert!(targets(&queue).is_none());
        let title = |id| CatalogTitle {
            title: "Track".into(),
            target: CatalogTarget {
                library: Uuid::from_u128(1).to_string(),
                item: Uuid::from_u128(id).to_string(),
            },
            kind: "music.recording".into(),
            revision: 1,
            available: true,
            cover_path: None,
            byline: None,
            gap_from: None,
        };
        let repeated = title(2);
        assert!(queue.insert(vec![repeated.clone(); 2047], false));
        assert!(queue.insert(vec![title(3)], false));
        assert!(queue.move_before(2048, 101));
        let saved = targets(&queue).unwrap();
        assert_eq!(saved.len(), 2048);
        assert_eq!(saved[99], repeated.target);
        assert_eq!(saved[100], title(3).target);
        assert_eq!(saved[101], repeated.target);
        assert!(queue.insert(vec![repeated], false));
        assert!(targets(&queue).is_none());
    }
}
