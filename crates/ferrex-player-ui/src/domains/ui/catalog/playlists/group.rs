//! Collect a selected group of recordings, episodes or films in its published order.
//! A playlist is an ordered list of occurrences, independent of playback.
use super::*;
use ferrex_core::api::types::catalog::PLAYLIST_BATCH;

#[derive(Clone)]
pub struct Selection {
    parent: CatalogTarget,
    order: &'static str,
    items: Vec<CatalogTarget>,
    films: usize,
}

#[derive(Clone)]
pub enum Outcome {
    Ready(Selection),
    TooMany,
    Incomplete,
    Request(HistoryError),
}

fn scheme(s: &Surface) -> Option<&'static str> {
    let d = s.detail.as_ref()?;
    if !s.browser.enabled
        || !d.summary.available
        || !s.is_collection()
        || d.summary.target.library != s.selected()?.id
    {
        return None;
    }
    let order = match d.summary.kind.as_str() {
        "music.release" | "music.artist" if !s.local_video() => {
            let order = sequence::displayed(s, d)?.0;
            if !matches!(order, "album" | "songs" | "videos" | "music_videos") {
                return None;
            }
            order
        }
        "tv.season" | "tv.series" if s.local_video() => {
            let playable = |order: &str| {
                matches!(
                    order,
                    "episode"
                        | "story"
                        | "absolute"
                        | "release"
                        | "broadcast"
                        | "disc"
                        | "chronological"
                )
            };
            let shown = s.inline.displayed_order();
            if playable(shown) && d.orderings.iter().any(|o| o == shown) {
                shown
            } else {
                let preferred = sequence::preferred(d)?.0;
                if !playable(preferred) {
                    return None;
                }
                preferred
            }
        }
        _ => return None,
    };
    d.orderings.iter().any(|o| o == order).then_some(order)
}

pub(in super::super) fn label(s: &Surface) -> Option<&'static str> {
    let order = scheme(s)?;
    Some(match s.detail.as_ref()?.summary.kind.as_str() {
        "music.release" | "music.artist"
            if matches!(order, "videos" | "music_videos") =>
        {
            "Add videos to playlist…"
        }
        "music.release" => "Add album to playlist…",
        "music.artist" => "Add songs to playlist…",
        "tv.season" => "Add season to playlist…",
        "tv.series" => "Add series to playlist…",
        _ => return None,
    })
}

impl Selection {
    fn recordings(&self) -> bool {
        matches!(self.order, "album" | "songs" | "videos" | "music_videos")
    }

    fn description(&self) -> String {
        let total = self.items.len();
        let order = match self.order {
            "episode" => "Episode order",
            "album" => "Album order",
            "songs" => "Artist order",
            "videos" | "music_videos" => "Video order",
            "absolute" => "Absolute order",
            "release" => "Release order",
            "broadcast" => "Broadcast order",
            "disc" => "Disc order",
            "chronological" => "Chronological order",
            _ => "Story order",
        };
        let count = |n: usize, unit: &str| {
            format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
        };
        let text = if matches!(self.order, "videos" | "music_videos") {
            count(total, "video")
        } else if self.recordings() {
            count(total, "track")
        } else if self.films == total {
            count(total, "film")
        } else if self.films > 0 {
            format!(
                "{} and {}",
                count(total - self.films, "episode"),
                count(self.films, "film")
            )
        } else {
            count(total, "episode")
        };
        format!("{text} · {order}")
    }

    fn extend(&mut self, children: CatalogChildren) -> Result<(), Outcome> {
        if children.parent != self.parent || children.scheme != self.order {
            return Err(Outcome::Incomplete);
        }
        let Some(page) = children.page else {
            return Err(Outcome::Incomplete);
        };
        if page.library != self.parent.library
            || page.revision != children.revision
            || page.titles.is_empty()
            || page.titles.len() != children.entries.len()
        {
            return Err(Outcome::Incomplete);
        }
        if self.items.len() + page.titles.len() > PLAYLIST_BATCH {
            return Err(Outcome::TooMany);
        }
        for (title, placement) in page.titles.into_iter().zip(children.entries)
        {
            if !title.available
                || title.target.library != self.parent.library
                || title.target != placement.child
            {
                return Err(Outcome::Incomplete);
            }
            match (self.recordings(), title.kind.as_str()) {
                (true, "music.recording") | (false, "tv.episode") => {}
                (false, "film.movie") => self.films += 1,
                _ => return Err(Outcome::Incomplete),
            }
            self.items.push(title.target);
        }
        Ok(())
    }
}

pub(super) fn read(s: &mut Surface) -> Option<Task<DomainMessage>> {
    let order = scheme(s)?;
    let d = s.detail.as_ref()?;
    let parent = d.summary.target.clone();
    let oversized = matches!(order, "album" | "songs")
        && d.overview
            .as_ref()
            .is_some_and(|o| o.tracks as usize > PLAYLIST_BATCH);
    let first = s.session()?.children(&parent, order.into()).ok()?;
    let connection = s.connection.clone();
    s.nav.refresh();
    s.reviewing = false;
    s.changing = false;
    s.busy = true;
    s.notice = None;
    s.lists = Panel::default();
    let token = s.token();
    Some(Task::perform(
        async move {
            if oversized {
                return Outcome::TooMany;
            }
            let mut selection = Selection {
                parent,
                order,
                items: vec![],
                films: 0,
            };
            let mut cursor = Some(first);
            while let Some(call) = cursor.take() {
                let answer = match connection.exchange(&call).await {
                    Ok(a) => a,
                    Err(error) => return Outcome::Request(error),
                };
                let CatalogData::Children(page) = answer.data else {
                    return Outcome::Incomplete;
                };
                if let Err(error) = selection.extend(page) {
                    return error;
                }
                if selection.items.len() == PLAYLIST_BATCH
                    && answer.next.is_some()
                {
                    return Outcome::TooMany;
                }
                cursor = answer.next;
            }
            Outcome::Ready(selection)
        },
        move |out| msg(Message::Collected(token, Box::new(out))),
    ))
}

pub(in super::super) fn received(
    state: &mut State,
    result: Outcome,
) -> DomainUpdateResult {
    let ordered = play_order_ui::offered(state);
    let Some(s) = state.catalog.surface.as_mut() else {
        return none();
    };
    s.busy = false;
    match result {
        Outcome::Ready(selection) if scheme(s)==Some(selection.order)
            && s.detail.as_ref().is_some_and(|d|d.summary.target==selection.parent)=>{
            if ordered {
                let grouped = s.detail.as_ref().is_some_and(|d| matches!((selection.order,d.summary.kind.as_str()),
                    ("album","music.release") | ("songs","music.artist") | ("episode","tv.season")));
                let container = grouped.then(|| order_bridge::reference(&selection.parent)).flatten();
                let Some(items) = selection.items.iter().map(order_bridge::reference).collect::<Option<Vec<_>>>() else {
                    s.notice=Some("Couldn’t verify the selected items. Refresh the list and try again.".into());
                    return none();
                };
                let season = grouped && s.detail.as_ref().is_some_and(|d| d.summary.kind == "tv.season");
                return done(play_order_ui::add_to_playlist(container, items, season));
            }
            s.lists.group=Some(selection);
            return done(ask(s,CatalogListAction::Index).unwrap_or_default());
        }
        Outcome::Request(error)=>return failure(state,error),
        Outcome::TooMany=>s.notice=Some("A playlist can take up to 2,048 items at a time. Choose a smaller selection.".into()),
        Outcome::Incomplete|Outcome::Ready(_)=>s.notice=Some("The full selection is no longer available. Refresh or add individual items.".into()),
    }
    none()
}

pub(in super::super) fn summary(s: &Surface) -> Option<String> {
    let d = s.detail.as_ref()?;
    if let Some(group) = &s.lists.group {
        return (d.summary.target == group.parent).then(|| {
            format!("“{}” · {}", d.summary.title, group.description())
        });
    }
    (!d.choices.is_empty()).then(|| format!("“{}”", d.summary.title))
}

pub(super) fn targets(s: &Surface) -> Option<Vec<CatalogTarget>> {
    let d = s.detail.as_ref()?;
    if let Some(group) = &s.lists.group {
        return (d.summary.target == group.parent).then(|| group.items.clone());
    }
    (!d.choices.is_empty()).then(|| vec![d.summary.target.clone()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_includes_repeated_placements_and_rejects_incomplete_or_oversized_selections()
     {
        let title = |n| super::super::super::desktop_tests::title(false, n);
        let parent = title(0).target;
        let mut first = title(2);
        first.kind = "tv.episode".into();
        let film = title(1);
        let mut selection = Selection {
            parent: parent.clone(),
            order: "story",
            items: vec![],
            films: 0,
        };
        let window =
            |start: usize, titles: Vec<CatalogTitle>| CatalogChildren {
                parent: parent.clone(),
                scheme: "story".into(),
                revision: 8,
                entries: titles
                    .iter()
                    .enumerate()
                    .map(|(n, t)| CatalogPlacement {
                        id: Uuid::from_u128((n + start + 1) as u128)
                            .to_string(),
                        child: t.target.clone(),
                        edition: None,
                        position: (n + start) as u32,
                    })
                    .collect(),
                page: Some(CatalogPage {
                    library: parent.library.clone(),
                    revision: 8,
                    titles,
                    terms: vec![],
                    grid: None,
                }),
                cards: vec![],
            };
        assert!(
            selection
                .extend(window(0, vec![first.clone(), film.clone()]))
                .is_ok()
        );
        assert!(selection.extend(window(2, vec![first.clone()])).is_ok());
        assert_eq!(
            selection.items,
            vec![first.target.clone(), film.target, first.target.clone()]
        );
        assert_eq!(
            selection.description(),
            "2 episodes and 1 film · Story order"
        );
        let mut missing = first.clone();
        missing.available = false;
        assert!(matches!(
            selection.extend(window(3, vec![missing])),
            Err(Outcome::Incomplete)
        ));
        assert!(matches!(
            selection.extend(window(3, vec![title(3)])),
            Err(Outcome::Incomplete)
        ));
        let mut wrong = first.clone();
        wrong.target.library = Uuid::new_v4().to_string();
        assert!(matches!(
            selection.extend(window(3, vec![wrong])),
            Err(Outcome::Incomplete)
        ));
        selection
            .items
            .resize(PLAYLIST_BATCH - 1, first.target.clone());
        assert!(matches!(
            selection.extend(window(3, vec![first.clone(), first])),
            Err(Outcome::TooMany)
        ));
        assert_eq!(selection.items.len(), PLAYLIST_BATCH - 1);
    }

    #[tokio::test]
    async fn only_an_open_title_can_receive_the_playlist_selection() {
        let mut state = view::detail::tests::sample("music.release");
        let s = state.catalog.surface.as_mut().unwrap();
        assert_eq!(label(s), Some("Add album to playlist…"));
        let target = s.detail.as_ref().unwrap().summary.target.clone();
        drop(read(s).unwrap());
        let ticket = s.token();
        assert!(s.busy);
        drop(s.action(Action::Back).unwrap());
        assert_ne!(s.token(), ticket);
        let selection = Selection {
            parent: target.clone(),
            order: "album",
            items: vec![target],
            films: 0,
        };
        drop(
            update(
                &mut state,
                Message::Collected(ticket, Box::new(Outcome::Ready(selection))),
            )
            .task,
        );
        let s = state.catalog.surface.as_ref().unwrap();
        assert!(!s.lists.visible && s.lists.group.is_none());
    }
}
