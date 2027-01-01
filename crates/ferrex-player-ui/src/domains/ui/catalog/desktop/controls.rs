use super::*;

pub(crate) struct Toolbar {
    pub sort: String,
    pub filters: usize,
    pub icon: Icon,
    pub mode: &'static str,
    pub section: Option<&'static str>,
    pub back: Option<UiMessage>,
    pub playlists: Option<UiMessage>,
    pub draft: Option<UiMessage>,
    pub music: bool,
    pub music_tabs: Vec<(&'static str, Icon, &'static str, bool, UiMessage)>,
    pub find: Option<UiMessage>,
}

pub(crate) fn contextual(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && visible(state)
        && active(state).is_some_and(|s| {
            (s.is_collection() || s.video_profile())
                && (s.lists.visible
                    || s.transfer.visible
                    || s.room_controls
                    || matches!(
                        s.nav.visit().route,
                        CatalogRoute::Detail { .. }
                    ))
        })
}

pub(crate) fn back_label(state: &State) -> Option<String> {
    if !contextual(state) {
        return None;
    }
    let s = active(state)?;
    if s.watch.visible()
        || s.editor.visible
        || s.room_controls
        || s.transfer.visible
        || s.lists.visible
    {
        if s.lists.visible
            && (s.lists.picked.is_some()
                || s.lists.moving.is_some()
                || s.lists.form)
            && let Some(selected) = &s.lists.selected
        {
            return Some(if s.lists.confirming {
                "Back to editing".into()
            } else {
                format!("Back to {}", selected.name)
            });
        }
        if s.lists.visible
            && !s.lists.from_browse
            && (s.lists.form || s.lists.selected.is_some())
        {
            return Some("Back to Playlists".into());
        }
        if s.room_controls && s.room_replacement.is_some() {
            return Some("Back to Music Assistant".into());
        }
        let parent = s
            .detail
            .as_ref()
            .map(|d| d.summary.title.as_str())
            .unwrap_or(&s.selected()?.name);
        return Some(format!("Back to {parent}"));
    }
    if let Some(title) = s.inline.previous_title() {
        return Some(format!("Back to {title}"));
    }
    if let Some(origin) = &s.origin
        && origin.direct
    {
        return Some(origin.label().into());
    }
    Some(format!("Back to {}", s.selected()?.name))
}

pub(super) const ACTIVITY: &[&str] =
    &["favorites", "resume", "recent", "top", "rated", "unplayed"];
const TITLE: (&str, &str) = ("title", "Title");
const DATE: (&str, &str) = ("added", "Date added");
const YEAR: (&str, &str) = ("year", "Release year");
const ARTIST: (&str, &str) = ("artist", "Artist");
const ALBUM: (&str, &str) = ("album", "Album");
const LENGTH: (&str, &str) = ("duration", "Duration");
const PLAYS: (&str, &str) = ("plays", "Plays");
const LAST: (&str, &str) = ("last_play", "Last played");
const RATING: (&str, &str) = ("rating", "My rating");

impl Surface {
    pub(in crate::domains::ui::catalog) fn can_draft_from_browse(
        &self,
    ) -> bool {
        grid(self)
            && self.is_collection()
            && matches!(self.nav.visit().route, CatalogRoute::Titles { .. })
    }
    /// The playlist API saves one source with independent favorite,
    /// play count and rating constraints. The editor shows the exact
    /// selection and may refine it before anything is saved.
    pub(in crate::domains::ui::catalog) fn smart_defaults(
        &self,
    ) -> CatalogRule {
        let activity = self
            .browser
            .activity
            .or_else(|| ACTIVITY.contains(&self.shelf).then_some(self.shelf));
        let mut source = match self.shelf {
            "songs" | "films" | "episodes" | "videos" => self.shelf,
            _ if self.refinement().is_some() => self.shelf,
            _ if self.local_video() || activity.is_some() => "all",
            _ => "songs",
        };
        let mut term = self.submitted.clone();
        if let Some((key, value)) = self
            .browser
            .filters
            .iter()
            .find(|(key, _)| *key != "artwork")
        {
            source = key;
            term = value.clone();
        } else if let Some(order @ ("top" | "recent" | "resume")) = activity {
            source = order;
        }
        CatalogRule {
            view: source.into(),
            query: term,
            minimum_rating: u8::from(activity == Some("rated")),
            favorites_only: activity == Some("favorites"),
            unplayed_only: activity == Some("unplayed"),
        }
    }

    pub(super) fn sorts(&self) -> &'static [(&'static str, &'static str)] {
        if self.browser.legacy || !self.is_collection() {
            return &[];
        }
        match self.shelf {
            "artists" | "genres" | "folders" | "franchises" => {
                &[TITLE, DATE, RATING]
            }
            "songs" | "videos" => &[
                TITLE, ARTIST, ALBUM, YEAR, DATE, LENGTH, PLAYS, LAST, RATING,
            ],
            "episodes" | "films" => {
                &[TITLE, DATE, YEAR, LENGTH, PLAYS, LAST, RATING]
            }
            "series" => &[TITLE, DATE, YEAR, LAST, RATING],
            _ if self.music() => &[TITLE, ARTIST, YEAR, DATE, LAST, RATING],
            _ => &[TITLE, DATE, YEAR, LAST, RATING],
        }
    }
    pub(super) fn allows_artwork_filter(&self) -> bool {
        // Episode pictures may be suppressed by this viewer’s spoiler settings.
        // A test for the underlying image would disagree with those cards.
        !self.browser.legacy
            && (self.music()
                || self.local_video()
                    && matches!(self.shelf, "films" | "series"))
            && self
                .session()
                .is_some_and(|x| x.artwork_filter(&self.grant))
    }

    pub(super) fn axes(
        &self,
    ) -> impl Iterator<Item = (&'static str, &'static str)> {
        let art = self.allows_artwork_filter();
        (self.music() && !self.browser.legacy)
            .then_some(("genres", "Genres"))
            .into_iter()
            .chain(art.then_some(("artwork", "Artwork")))
            .chain(self.refinements().iter().copied())
    }
    fn section(&self) -> &'static str {
        if self.shelf == "library" {
            return if self.music() {
                "All music"
            } else {
                "All anime"
            };
        }
        self.shelves()
            .iter()
            .find(|(k, _)| *k == self.shelf)
            .map(|(_, n)| *n)
            .unwrap_or("Browse")
    }
}

fn directions(key: &str) -> [&'static str; 2] {
    match key {
        "title" | "album" | "artist" => ["A to Z", "Z to A"],
        "added" | "year" | "last_play" => ["Oldest first", "Newest first"],
        "duration" => ["Shortest first", "Longest first"],
        _ => ["Lowest first", "Highest first"],
    }
}

pub(crate) fn toolbar(state: &State) -> Option<Toolbar> {
    let s = current(state)?;
    let titles = matches!(s.nav.visit().route, CatalogRoute::Titles { .. });
    let sorting = s.browser.sort;
    let sort = s
        .sorts()
        .iter()
        .find(|(k, _)| *k == sorting.key && titles)
        .map(|(_, n)| {
            format!("{n} {}", if sorting.descending { "↓" } else { "↑" })
        })
        .unwrap_or_default();
    let (icon, mode) = if s.songs() {
        (Icon::List, "List")
    } else if s.music() {
        (Icon::Columns2, "Covers")
    } else {
        (Icon::Columns2, "Posters")
    };
    Some(Toolbar {
        sort,
        filters: s.browser.filters.len()
            + usize::from(s.browser.activity.is_some()),
        icon,
        mode,
        section: (titles && s.is_collection()).then(|| {
            if s.music()
                && matches!(s.shelf, "albums" | "artists" | "songs" | "videos")
            {
                "Explore"
            } else {
                s.section()
            }
        }),
        back: (!titles || s.origin.is_some()).then(|| s.click(Action::Back)),
        music: s.music(),
        music_tabs: s.music_tabs(),
        playlists: s.is_collection().then(|| {
            // The toolbar always opens the directory. Adding the
            // displayed title is an explicit action in the detail view.
            if s.music() || play_order_ui::offered(state) {
                play_order_ui::playlists()
            } else {
                s.click(Action::Lists(ListInput::Index))
            }
        }),
        draft: s
            .can_draft_from_browse()
            .then(|| s.click(Action::Lists(ListInput::Draft))),
        find: titles.then(|| s.browse(Input::ToggleFind)),
    })
}

pub(crate) fn count(state: &State) -> Option<String> {
    let s = current(state)?;
    let Some(page) = &s.page else {
        return Some(if s.busy { "Loading…" } else { "" }.into());
    };
    let total = s.total(page);
    let noun = match s.shelf {
        "albums" => ["album", "albums"],
        "artists" => ["artist", "artists"],
        "genres" => ["genre", "genres"],
        "folders" => ["folder", "folders"],
        "videos" => ["video", "videos"],
        "series" => ["series", "series"],
        "franchises" => ["franchise", "franchises"],
        "films" => ["film", "films"],
        "episodes" => ["episode", "episodes"],
        _ if s.songs() => ["song", "songs"],
        _ => ["title", "titles"],
    };
    let more = if s.next.is_some() { "+" } else { "" };
    Some(format!("{total}{more} {}", noun[usize::from(total != 1)]))
}

pub(crate) fn lines(
    state: &State,
    open: Menu,
) -> Option<Element<'_, UiMessage>> {
    let s = current(state)?;
    let kit = &state.domains.ui.state.size_provider.kit();
    let list = match open {
        Menu::Library => return None,
        Menu::Section => menu(
            kit,
            s.shelves()
                .iter()
                .filter(|(key, _)| !ACTIVITY.contains(key))
                .enumerate()
                .map(|(index, &(key, label))| {
                    let label = if key != "library" {
                        label
                    } else if s.music() {
                        "All music"
                    } else {
                        "All anime"
                    };
                    item(kit, label)
                        .selected(s.shelf == key)
                        .id(format!("browse-section-option-{index}"))
                        .on_press(s.click(Action::Shelf(key)))
                })
                .chain(s.selected().filter(|f| f.family == "music").and_then(
                    |f| {
                        let id = LibraryId(Uuid::parse_str(&f.id).ok()?);
                        Some(
                            item(kit, "Home rows…")
                                .id("browse-music-home")
                                .on_press(
                                crate::domains::ui::home_rows::placement::music(
                                    id,
                                ),
                            ),
                        )
                    },
                )),
        ),
        Menu::Sort => {
            let Sort { key, descending } = s.browser.sort;
            let ordering =
                directions(key).into_iter().enumerate().map(|(i, label)| {
                    item(kit, label)
                        .selected((i == 1) == descending)
                        .id(format!("browse-sort-option-{i}"))
                        .on_press(s.browse(Input::Sort(key, i == 1)))
                });
            let fields =
                s.sorts().iter().enumerate().map(|(i, &(field, label))| {
                    let direction = if key == field {
                        descending
                    } else {
                        !matches!(field, "title" | "artist" | "album")
                    };
                    item(kit, label)
                        .selected(key == field)
                        .id(format!("browse-sort-option-{}", i + 2))
                        .on_press(s.browse(Input::Sort(field, direction)))
                });
            menu(kit, ordering).then(fields).width(280.)
        }
        Menu::Tools => {
            let actions = view::tools(state, s).into_iter().enumerate().map(
                |(i, (label, action))| {
                    item(kit, label)
                        .id(format!("browse-tools-option-{i}"))
                        .on_press(s.click(action))
                },
            );
            menu(kit, actions).width(274.)
        }
        Menu::Filters => return super::filters::view(state, s),
    };
    Some(list.id("browse-menu-scroll").into())
}

pub(super) fn reload(s: &mut Surface) -> Option<Task<DomainMessage>> {
    s.notice = None;
    s.browser.editor = None;
    s.clear_page();
    s.grid = view::fresh_grid();
    s.on_route()
}

pub(in crate::domains::ui::catalog) fn input(
    s: &mut Surface,
    input: Input,
) -> Option<Task<DomainMessage>> {
    if !grid(s) {
        return None;
    }
    let titles = matches!(s.nav.visit().route, CatalogRoute::Titles { .. });
    match input {
        Input::Retry => {
            s.browser.windows.retry();
            return Some(Task::none());
        }
        _ if !titles => return None,
        Input::ToggleFind => {
            s.browser.find = !s.browser.find;
            s.browser.editor = None;
            if s.browser.find {
                s.search = s.submitted.clone();
                return Some(input_focus::main("catalog-query"));
            }
            s.search.clear();
            if s.submitted.is_empty() {
                return Some(Task::none());
            }
            s.submitted.clear();
        }
        Input::Find => {
            s.submitted = s.search.trim().to_owned();
        }
        Input::Reset => {
            s.browser.activity = None;
            s.browser.filters.clear();
            s.submitted.clear();
            s.search.clear();
            s.browser.find = false;
        }
        Input::Sort(key, descending) => {
            if !s.sorts().iter().any(|(k, _)| *k == key) {
                return None;
            }
            s.browser.sort = Sort { key, descending };
        }
        Input::Activity(key) => {
            if !ACTIVITY.contains(&key)
                || !s.shelves().iter().any(|(k, _)| *k == key)
            {
                return None;
            }
            s.browser.activity =
                (s.browser.activity != Some(key)).then_some(key);
            if s.browser.legacy {
                s.shelf = s.browser.activity.unwrap_or("library");
            }
        }
        Input::Remove(key) => {
            s.browser.filters.retain(|(k, _)| *k != key);
            if s.browser.legacy {
                s.shelf = "library";
                s.submitted.clear();
                s.search.clear();
            }
        }
    }
    reload(s)
}

pub(super) fn strip<'a>(
    state: &'a State,
    s: &'a Surface,
    inset: f32,
) -> Option<Element<'a, UiMessage>> {
    if !matches!(s.nav.visit().route, CatalogRoute::Titles { .. }) {
        return None;
    }
    let kit = &state.domains.ui.state.size_provider.kit();
    let scale = state.domains.ui.state.size_provider.scale;
    let mut column = iced::widget::column![].spacing(8. * scale);
    let mut present = false;
    if s.browser.find {
        let submit = s.browse(Input::Find);
        let placeholder = if s.music() {
            "Search music"
        } else {
            "Search anime"
        };
        let field = field::search(kit, &s.search, placeholder)
            .id("catalog-query")
            .on_input(|v| s.click(Action::Search(v)))
            .on_submit(submit.clone());
        column = column.push(
            row![
                field,
                action(kit, "Search").id("catalog-search").on_press(submit),
                action(kit, "Clear search")
                    .bare()
                    .only_icon(Icon::X)
                    .id("catalog-close-search")
                    .on_press(s.browse(Input::ToggleFind)),
            ]
            .spacing(10. * scale)
            .align_y(Alignment::Center),
        );
        present = true;
    }
    if s.browser.activity.is_some() || !s.browser.filters.is_empty() {
        let mut chips = row![].spacing(8. * scale);
        if let Some(key) = s.browser.activity
            && let Some((_, label)) =
                s.shelves().iter().find(|(k, _)| *k == key)
        {
            chips = chips.push(
                action(kit, *label)
                    .quiet()
                    .icon(Icon::X)
                    .id("catalog-clear-activity")
                    .on_press(s.browse(Input::Activity(key))),
            );
        }
        for (key, selection) in &s.browser.filters {
            let label =
                s.axes().find(|(k, _)| k == key).map_or(*key, |(_, v)| v);
            let text = if *key == "artwork" {
                super::filters::art_label(selection).to_owned()
            } else {
                format!("{label} · {selection}")
            };
            chips = chips.push(
                action(kit, text)
                    .quiet()
                    .icon(Icon::X)
                    .id(format!("catalog-clear-{key}"))
                    .on_press(s.browse(Input::Remove(key))),
            );
        }
        column = column.push(chips.wrap());
        present = true;
    }
    present.then(|| container(column).padding([8. * scale, inset]).into())
}
