//! Browse shares the Movies/TV editor shell. The draft is bound to one
//! opening, visit, and account. A late term response cannot edit a new draft.
use super::controls::{ACTIVITY, reload};
use super::*;
use crate::domains::ui::views::library_filter_panel as panel;
use ferrex_player_kit::{Ink, label};
use iced::widget::{Column, column};

const ARTWORK: [&str; 2] = ["missing", "present"];

pub(super) fn art_label(value: &str) -> &'static str {
    if value == "missing" {
        "Missing artwork"
    } else {
        "Has artwork"
    }
}

pub(crate) const FIRST: &str = "catalog-filter-activity";

#[derive(Default)]
pub(super) struct Editor {
    id: Uuid,
    visit: Option<Visit>,
    activity: Option<&'static str>,
    filters: Vec<(&'static str, String)>,
    expanded: Option<&'static str>,
    terms: Terms,
    limit: bool,
}

#[derive(Default)]
struct Terms {
    text: String,
    choices: Vec<String>,
    pending: Option<Uuid>,
    failed: bool,
    next: Option<CatalogCall>,
}

#[derive(Clone)]
pub enum Edit {
    Clear,
    Apply,
    Expand(&'static str),
    Activity(&'static str),
    Choose(&'static str, String),
    Search(String),
    Read(Uuid),
    Retry,
    More,
}

impl Surface {
    fn allowed_activity(&self, key: &str) -> bool {
        self.shelves().iter().any(|(k, _)| *k == key)
            && ACTIVITY.contains(&key)
            && (self.browser.legacy
                || !matches!(key, "unplayed" | "resume")
                || !matches!(
                    self.shelf,
                    "artists" | "genres" | "folders" | "franchises"
                ))
    }

    fn groups(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        std::iter::once((
            "activity",
            if self.music() {
                "Listening activity"
            } else {
                "Watch activity"
            },
        ))
        .chain(self.axes())
    }
}

pub(crate) fn begin(state: &mut State, open: bool) {
    let Some(s) = &mut state.catalog.surface else {
        return;
    };
    s.browser.editor = (open && grid(s) && s.is_collection()).then(|| Editor {
        id: Uuid::new_v4(),
        visit: Some(s.token()),
        filters: s.browser.filters.clone(),
        activity: s.browser.activity,
        ..Default::default()
    });
}

pub(crate) fn active_editor(state: &State) -> bool {
    current(state).is_some_and(|s| {
        s.browser
            .editor
            .as_ref()
            .is_some_and(|editor| editor.visit == Some(s.token()))
    })
}

fn choices<'a>(
    state: &'a State,
    s: &'a Surface,
    editor: &'a Editor,
    key: &'static str,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let visit = s.token();
    let id = editor.id;
    let send = move |e| UiMessage::Catalog(Message::Filter(visit, id, e));
    if key == "activity" {
        return Column::with_children(
            s.shelves()
                .iter()
                .filter(|(key, _)| s.allowed_activity(key))
                .map(|&(key, name)| {
                    item(kit, name)
                        .selected(editor.activity == Some(key))
                        .id(format!("catalog-activity-{key}"))
                        .on_press(send(Edit::Activity(key)))
                        .into()
                }),
        )
        .into();
    }
    if key == "artwork" {
        return Column::with_children(ARTWORK.into_iter().map(|value| {
            item(kit, art_label(value))
                .selected(
                    editor.filters.iter().any(|(k, v)| *k == key && v == value),
                )
                .id(format!("catalog-art-{value}"))
                .on_press(send(Edit::Choose(key, value.into())))
                .into()
        }))
        .into();
    }
    let terms = &editor.terms;
    let search = field::search(kit, &terms.text, "Find an option…")
        .id("catalog-term")
        .on_input(move |v| send(Edit::Search(v)))
        .on_submit(send(Edit::Retry));
    let mut list = column![container(search).padding(kit.pad(6., 12.))];
    let selected = editor
        .filters
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v);
    let clear = selected.map(|name| {
        item(kit, format!("Clear {name}"))
            .id("catalog-term-clear")
            .on_press(send(Edit::Choose(key, name.clone())))
    });
    list = list.push(clear);
    for (i, choice) in terms.choices.iter().enumerate() {
        list = list.push(
            item(kit, choice.as_str())
                .selected(selected == Some(choice))
                .id(format!("catalog-choice-{i}"))
                .on_press(send(Edit::Choose(key, choice.clone()))),
        );
    }
    let note = |words: &'static str| {
        container(label(kit, words).ink(Ink::Dim)).padding(kit.pad(12., 16.))
    };
    if terms.failed {
        list = list.push(
            action(kit, "Retry loading options")
                .on_press(send(Edit::Retry))
                .id("catalog-term-retry"),
        );
    } else if terms.pending.is_some() {
        list = list.push(note("Finding options…"));
    } else if terms.choices.is_empty() {
        list = list.push(note(if terms.text.trim().is_empty() {
            "No options in this library yet"
        } else {
            "No matching options"
        }));
    } else if terms.next.is_some() {
        list = list.push(
            action(kit, "Show more")
                .bare()
                .id("catalog-term-more")
                .on_press(send(Edit::More)),
        );
    }
    list.into()
}

pub(super) fn view<'a>(
    state: &'a State,
    s: &'a Surface,
) -> Option<Element<'a, UiMessage>> {
    let editor = s
        .browser
        .editor
        .as_ref()
        .filter(|e| e.visit == Some(s.token()))?;
    let send = |e| UiMessage::Catalog(Message::Filter(s.token(), editor.id, e));
    let k = &state.domains.ui.state.size_provider.kit();
    let layout = panel::Layout::new(k, state.window_size);
    let count = editor.filters.len() + usize::from(editor.activity.is_some());
    let body =
        Column::with_children(s.groups().map(|(key, name)| {
            let active = key == "activity";
            let summary =
                if active {
                    s.shelves()
                        .iter()
                        .find(|(k, _)| Some(*k) == editor.activity)
                        .map(|(_, n)| n.to_string())
                } else {
                    editor.filters.iter().find(|(k, _)| *k == key).map(
                        |(_, v)| {
                            if key == "artwork" {
                                art_label(v).to_owned()
                            } else {
                                v.clone()
                            }
                        },
                    )
                };
            let sign = match key {
                "activity" => Icon::Heart,
                "artwork" => Icon::Image,
                "years" | "premieres" => Icon::Calendar,
                "genres" if !s.music() => Icon::Clapperboard,
                "studios" | "formats" => Icon::Film,
                "composers" | "performers" | "conductors" | "staff"
                | "cast" => Icon::User,
                "languages" | "subtitles" => Icon::Tv,
                _ => Icon::Music,
            };
            let on = editor.expanded == Some(key);
            let line = panel::group_line(
                k,
                layout,
                if active {
                    FIRST
                } else if key == "artwork" {
                    "catalog-filter-artwork"
                } else {
                    key
                },
                name,
                sign,
                on,
                summary,
                active,
                send(Edit::Expand(key)),
            );
            let notice = (on && editor.limit).then(|| {
                container(label(k, "Remove a filter to add another."))
                    .padding(k.px(12.))
            });
            let options = on.then(|| choices(state, s, editor, key));
            column![line].push(notice).push(options).into()
        }));
    Some(panel::frame(
        state,
        count,
        send(Edit::Clear),
        send(Edit::Apply),
        body,
    ))
}

pub(in crate::domains::ui::catalog) fn change(
    state: &mut State,
    id: Uuid,
    change: Edit,
) -> DomainUpdateResult {
    if state.domains.ui.state.library_surfaces.browse_controls.menu
        != Some(Menu::Filters)
        || !active_editor(state)
    {
        return none();
    }
    let kit = state.domains.ui.state.size_provider.kit();
    let size = state.window_size;
    let s = state.catalog.surface.as_mut().expect("active editor");
    if s.browser.editor.as_ref().is_none_or(|e| e.id != id) {
        return none();
    }
    let visit = s.token();
    let legacy = s.browser.legacy;
    match change {
        Edit::Apply => {
            let editor = s.browser.editor.take().unwrap();
            state.domains.ui.state.library_surfaces.browse_controls.menu = None;
            let focus = input_focus::main("browse-filter-open");
            if editor.filters == s.browser.filters
                && editor.activity == s.browser.activity
            {
                return done(focus);
            }
            if legacy {
                if let Some((key, value)) = editor.filters.first() {
                    s.shelf = key;
                    s.submitted = value.clone();
                    s.search = value.clone();
                } else {
                    if !s.browser.filters.is_empty() {
                        s.submitted.clear();
                        s.search.clear();
                    }
                    s.shelf = editor.activity.unwrap_or("library");
                }
            }
            s.browser.filters = editor.filters;
            s.browser.activity = editor.activity;
            return done(Task::batch([focus, reload(s).unwrap_or_default()]));
        }
        Edit::Clear => {
            let e = s.browser.editor.as_mut().unwrap();
            e.filters.clear();
            e.activity = None;
            e.limit = false;
        }
        Edit::Expand(key) => {
            let Some(n) = s.groups().position(|(k, _)| k == key) else {
                return none();
            };
            let editor = s.browser.editor.as_mut().unwrap();
            editor.limit = false;
            editor.terms = Default::default();
            if editor.expanded == Some(key) {
                editor.expanded = None;
                return none();
            }
            editor.expanded = Some(key);
            let shown = panel::reveal_group(&kit, size, n);
            if matches!(key, "activity" | "artwork") {
                return done(shown);
            }
            return done(Task::batch([shown, read(s, false)]));
        }
        Edit::Activity(key) if s.allowed_activity(key) => {
            let editor = s.browser.editor.as_mut().unwrap();
            if editor.expanded == Some("activity") {
                if legacy {
                    editor.filters.clear();
                }
                editor.activity = (editor.activity != Some(key)).then_some(key);
            }
        }
        Edit::Choose(key, value) => {
            let editor = s.browser.editor.as_mut().unwrap();
            if editor.expanded != Some(key) || key == "activity" {
                return none();
            }
            let same =
                editor.filters.iter().any(|(k, v)| *k == key && *v == value);
            let valid = if key == "artwork" {
                ARTWORK.contains(&value.as_str())
            } else {
                editor.terms.choices.contains(&value)
            };
            if !same && !valid {
                return none();
            }
            editor.limit = false;
            if legacy {
                editor.filters.clear();
                editor.activity = None;
            }
            editor.filters.retain(|(k, _)| *k != key);
            if !same {
                if editor.filters.len() == 8 {
                    editor.limit = true;
                } else {
                    editor.filters.push((key, value));
                }
            }
        }
        Edit::Search(text)
            if text.len() <= 256 && !text.chars().any(char::is_control) =>
        {
            let terms = &mut s.browser.editor.as_mut().unwrap().terms;
            let request = Uuid::new_v4();
            *terms = Terms {
                text,
                pending: Some(request),
                ..Default::default()
            };
            return done(Task::perform(
                async {
                    tokio::time::sleep(Duration::from_millis(220)).await;
                },
                move |_| msg(Message::Filter(visit, id, Edit::Read(request))),
            ));
        }
        Edit::Read(request)
            if s.browser
                .editor
                .as_ref()
                .is_some_and(|e| e.terms.pending == Some(request)) =>
        {
            return done(read(s, false));
        }
        Edit::Retry => return done(read(s, false)),
        Edit::More => return done(read(s, true)),
        _ => {}
    }
    none()
}

fn read(s: &mut Surface, more: bool) -> Task<DomainMessage> {
    let visit = s.token();
    let editor = s.browser.editor.as_ref().unwrap();
    let Some(key) = editor
        .expanded
        .filter(|k| !matches!(*k, "activity" | "artwork"))
    else {
        return Task::none();
    };
    let terms = &editor.terms;
    let call = if more {
        if terms.pending.is_some() {
            return Task::none();
        }
        terms.next.clone()
    } else {
        s.session()
            .zip(s.selected())
            .and_then(|(a, l)| a.browse(&l.id, key, &terms.text).ok())
    };
    let terms = &mut s.browser.editor.as_mut().unwrap().terms;
    if !more {
        terms.choices.clear();
        terms.next = None;
    }
    let Some(call) = call else {
        terms.failed = true;
        terms.pending = None;
        return Task::none();
    };
    let ticket = Uuid::new_v4();
    terms.pending = Some(ticket);
    terms.failed = false;
    let connection = s.connection.clone();
    Task::perform(
        async move { connection.exchange(&call).await },
        move |result| msg(Message::Terms(visit, ticket, Box::new(result))),
    )
}

pub(in crate::domains::ui::catalog) fn received(
    state: &mut State,
    id: Uuid,
    answer: Result<CatalogAnswer, HistoryError>,
) -> DomainUpdateResult {
    if state.domains.ui.state.library_surfaces.browse_controls.menu
        != Some(Menu::Filters)
    {
        return none();
    }
    let Some(editor) = state
        .catalog
        .surface
        .as_mut()
        .and_then(|s| s.browser.editor.as_mut())
        .filter(|e| e.terms.pending == Some(id))
    else {
        return none();
    };
    let terms = &mut editor.terms;
    terms.pending = None;
    match answer {
        Ok(CatalogAnswer {
            data: CatalogData::Page(page),
            next,
        }) => {
            let options =
                if editor.expanded == Some("genres") && page.terms.is_empty() {
                    page.titles
                        .into_iter()
                        .filter(|v| v.kind == "music.genre")
                        .map(|v| v.title)
                        .collect()
                } else {
                    page.terms
                };
            for label in options {
                if !label.trim().is_empty()
                    && label.len() <= 256
                    && !label.chars().any(char::is_control)
                    && !terms.choices.contains(&label)
                {
                    terms.choices.push(label);
                }
            }
            terms.next = next;
        }
        Err(error)
            if matches!(
                error.failure,
                HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
                    | HistoryFailure::Reauthentication
            ) =>
        {
            return failure(state, error);
        }
        _ => terms.failed = true,
    }
    none()
}

#[cfg(test)]
pub(in crate::domains::ui::catalog) fn example(state: &mut State, music: bool) {
    begin(state, true);
    state.domains.ui.state.library_surfaces.browse_controls.menu =
        Some(Menu::Filters);
    let e = state
        .catalog
        .surface
        .as_mut()
        .unwrap()
        .browser
        .editor
        .as_mut()
        .unwrap();
    e.expanded = Some("genres");
    let options = if music {
        ["Acoustic", "Folk", "Indie", "Jazz", "Rock"]
    } else {
        ["Adventure", "Comedy", "Drama", "Fantasy", "Mystery"]
    };
    e.filters.push(("genres", options[2].into()));
    e.terms.choices = options.into_iter().map(String::from).collect();
}

#[cfg(test)]
mod tests {
    use super::super::super::desktop_tests::{browse, fixture};
    use super::*;

    fn draft(state: &State) -> &Editor {
        current(state).unwrap().browser.editor.as_ref().unwrap()
    }

    #[tokio::test]
    async fn start_a_smart_playlist_in_browse_and_cancel_back_to_the_same_list()
    {
        for music in [true, false] {
            let mut state = fixture(music).await;
            browse(&mut state, music);
            let s = state.catalog.surface.as_mut().unwrap();
            let axis = if music { "performers" } else { "studios" };
            let old = s.token();
            s.shelf = if music { "songs" } else { "episodes" };
            s.grid.scroll_y = 435.;
            s.browser.filters = vec![(axis, "Ocean".to_owned())];
            s.browser.activity = Some("favorites");
            assert!(
                super::super::super::view::tools(
                    &state,
                    state.catalog.surface.as_ref().unwrap()
                )
                .iter()
                .any(|(_, command)| matches!(
                    command,
                    Action::Lists(ListInput::Draft)
                ))
            );
            let bar = desktop::toolbar(&state).unwrap();
            let Some(UiMessage::Catalog(open)) = bar.draft else {
                panic!("missing Browse shortcut")
            };
            drop(update(&mut state, open.clone()));
            assert!(handles_back(&state));
            let s = state.catalog.surface.as_ref().unwrap();
            let draft = s.lists.draft.as_ref().unwrap();
            assert_eq!(draft.view, axis);
            assert!(draft.favorites_only);
            assert_eq!(draft.query, "Ocean");
            assert!(s.lists.form && !s.busy);
            assert_ne!(s.token(), old);
            assert_eq!(
                desktop::back_label(&state),
                Some(format!("Back to {}", s.selected().unwrap().name))
            );
            drop(back(&mut state));
            drop(update(&mut state, open));
            let s = state.catalog.surface.as_ref().unwrap();
            assert!(!s.lists.visible && s.lists.draft.is_none());
            assert_eq!(s.browser.filters, [(axis, "Ocean".to_owned())]);
            assert_eq!(s.grid.scroll_y, 435.);
            assert!(desktop::toolbar(&state).is_some());
        }
    }

    #[tokio::test]
    async fn artwork_is_a_local_choice_and_never_an_arbitrary_metadata_term() {
        for music in [true, false] {
            let mut state = fixture(music).await;
            browse(&mut state, music);
            if !music {
                let s = state.catalog.surface.as_mut().unwrap();
                assert!(!s.allows_artwork_filter());
                s.shelf = "series";
            }
            example(&mut state, music);
            let opening = draft(&state).id;
            drop(change(&mut state, opening, Edit::Clear));
            drop(change(&mut state, opening, Edit::Expand("artwork")));
            assert!(draft(&state).terms.pending.is_none());
            drop(change(
                &mut state,
                opening,
                Edit::Choose("artwork", "invalid".into()),
            ));
            assert!(draft(&state).filters.is_empty());
            for value in ["present", "missing"] {
                drop(change(
                    &mut state,
                    opening,
                    Edit::Choose("artwork", value.into()),
                ));
                assert_eq!(
                    draft(&state).filters,
                    vec![("artwork", value.to_owned())]
                );
            }
            drop(change(&mut state, opening, Edit::Apply));
            let s = current(&state).unwrap();
            assert!(s.busy && s.browser.editor.is_none());
            assert_eq!(s.browser.filters, vec![("artwork", "missing".into())]);
            assert_ne!(s.smart_defaults().view, "artwork");
            if !music {
                let s = state.catalog.surface.as_mut().unwrap();
                s.shelf = "episodes";
                super::super::changed_section(s);
                assert!(
                    s.browser.filters.is_empty() && !s.allows_artwork_filter()
                );
            }
        }
    }

    #[tokio::test]
    async fn close_discards_draft_and_late_terms_cannot_enter_a_second_opening()
    {
        for music in [true, false] {
            let mut state = fixture(music).await;
            browse(&mut state, music);
            example(&mut state, music);
            let first = draft(&state).id;
            drop(change(&mut state, first, Edit::Expand("years")));
            let ticket = draft(&state).terms.pending.unwrap();
            let mut page = current(&state).unwrap().page.clone().unwrap();
            page.terms = vec!["2024".into()];
            assert!(current(&state).unwrap().browser.filters.is_empty());
            begin(&mut state, false);
            begin(&mut state, true);
            let second = draft(&state).id;
            assert_ne!(first, second);
            assert!(draft(&state).filters.is_empty());
            drop(change(&mut state, second, Edit::Expand("years")));
            let ticket2 = draft(&state).terms.pending.unwrap();
            let response = || {
                Ok(CatalogAnswer {
                    data: CatalogData::Page(page.clone()),
                    next: None,
                })
            };
            drop(received(&mut state, ticket, response()));
            assert!(draft(&state).terms.choices.is_empty());
            assert_eq!(draft(&state).terms.pending, Some(ticket2));
            drop(received(&mut state, ticket2, response()));
            drop(change(
                &mut state,
                second,
                Edit::Choose("years", "2024".into()),
            ));
            drop(change(&mut state, second, Edit::Expand("activity")));
            drop(change(&mut state, second, Edit::Activity("favorites")));
            drop(change(&mut state, first, Edit::Clear));
            assert_eq!(draft(&state).filters.len(), 1);
            assert!(current(&state).unwrap().browser.filters.is_empty());
            drop(change(&mut state, second, Edit::Apply));
            let s = current(&state).unwrap();
            assert_eq!(s.browser.filters, vec![("years", "2024".into())]);
            assert_eq!(s.browser.activity, Some("favorites"));
            assert!(s.browser.editor.is_none());
            assert!(s.busy);
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .library_surfaces
                    .browse_controls
                    .menu
                    .is_none()
            );
        }
    }
}
