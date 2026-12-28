//! What is behind the pages, and what somebody can choose instead.
//!
//! A [`Wallpaper`] is made from its number and from three embedded paintings,
//! away from the thread that draws the app. It gets its colors on the way to
//! the screen, see [`crate::infra::shader_widgets::wallpaper`].

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        settings::SettingsSection,
        ui::{settings_ui::SettingsUiMessage, types::ViewState},
    },
    infra::shader_widgets::wallpaper::wallpaper,
    state::State,
};
use ferrex_design::wallpaper::{HIGH, Paintings, Wallpaper, others};
use futures::{Stream, StreamExt, future, stream};
use iced::{Element, Subscription, Task, widget::Space};
use std::sync::{Arc, LazyLock};

/// How high the small ones are that somebody chooses from, in points.
const SMALL: usize = 240;

/// How much of a wallpaper shows at most. With more of it, the words in front
/// could not be read.
const MOST: f32 = 0.8;

static PAINTINGS: LazyLock<Paintings> = LazyLock::new(|| {
    let read = |jpeg: &[u8]| {
        image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
            .map(|painting| painting.into_luma8().into_raw())
            .unwrap_or_default()
    };
    let three: [&[u8]; 3] = [
        include_bytes!("wallpaper/teal.jpg"),
        include_bytes!("wallpaper/plum.jpg"),
        include_bytes!("wallpaper/copper.jpg"),
    ];
    Paintings::new(three.map(read)).expect("the embedded paintings are whole")
});

#[derive(Debug, Clone)]
pub enum Message {
    /// One is painted.
    Painted(Arc<Wallpaper>),
    /// Somebody wants to choose from others.
    Others,
}

impl From<Message> for DomainMessage {
    fn from(message: Message) -> Self {
        Self::Ui(SettingsUiMessage::Wallpaper(message).into())
    }
}

/// The wallpapers that are painted.
#[derive(Debug, Default)]
pub struct Wallpapers {
    /// The one behind the pages. It stays until the next one is painted.
    behind: Option<Arc<Wallpaper>>,
    /// Small ones, to choose from.
    small: Vec<Arc<Wallpaper>>,
    /// The numbers of those to choose from, once they have to stay.
    offered: Option<[u32; 6]>,
    /// How often somebody wanted others.
    turn: u32,
}

impl Wallpapers {
    /// What there is to choose from, for somebody who has this one now.
    pub fn offers(&self, now: u32) -> [u32; 6] {
        match self.offered {
            Some(offered) if offered.contains(&now) => offered,
            _ => offered(now, self.turn),
        }
    }

    /// Whoever takes one of them still sees the same ones.
    pub fn hold(&mut self, now: u32) {
        self.offered = Some(self.offers(now));
    }

    /// A small one, once it is painted.
    pub fn small(&self, number: u32) -> Option<&Arc<Wallpaper>> {
        self.small.iter().find(|small| small.number() == number)
    }

    /// The one behind the pages, once it is painted.
    pub fn behind(&self) -> Option<&Arc<Wallpaper>> {
        self.behind.as_ref()
    }
}

fn offered(now: u32, turn: u32) -> [u32; 6] {
    let [a, b, c, d, e] = others(now, turn);
    [now, a, b, c, d, e]
}

pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    let now = state.domains.settings.theme.wallpaper;
    let wallpapers = &mut state.wallpapers;
    match message {
        Message::Painted(new) if new.high() == SMALL => {
            wallpapers.small.push(new);
        }
        // Somebody may have taken another one since.
        Message::Painted(new) if new.number() == now => {
            wallpapers.behind = Some(new);
        }
        Message::Painted(_) => {}
        Message::Others => {
            wallpapers.turn += 1;
            let offered = offered(now, wallpapers.turn);
            let stays = |one: &Arc<Wallpaper>| offered.contains(&one.number());
            wallpapers.small.retain(stays);
            wallpapers.offered = Some(offered);
        }
    }
    DomainUpdateResult::task(Task::none())
}

/// Whether a page has a wallpaper behind it. The others have pictures.
pub fn is_behind(page: &ViewState) -> bool {
    matches!(
        page,
        ViewState::Library
            | ViewState::CollectionDetail { .. }
            | ViewState::Channels
            | ViewState::Search(_)
            | ViewState::UserSettings
    )
}

/// The wallpaper, as large as its room. Until it is painted there is only the
/// canvas.
pub fn behind(state: &State) -> Element<'_, DomainMessage> {
    match state.wallpapers.behind() {
        Some(painted) => wallpaper(painted.clone(), share(state)),
        None => Space::new().into(),
    }
}

/// Paints the one behind the pages before anything else goes on. A state that
/// is only there for a picture has no time to wait.
pub fn paint_now(state: &mut State) {
    static USUAL: LazyLock<Arc<Wallpaper>> =
        LazyLock::new(|| Arc::new(Wallpaper::new(0, &PAINTINGS, HIGH)));
    let painted = match state.domains.settings.theme.wallpaper {
        0 => USUAL.clone(),
        number => Arc::new(Wallpaper::new(number, &PAINTINGS, HIGH)),
    };
    state.wallpapers.behind = Some(painted);
}

/// How much of the wallpaper shows, from 0 to 1.
pub fn share(state: &State) -> f32 {
    MOST * state.domains.settings.theme.wallpaper_shows / 100.0
}

/// The numbers and heights of those that are not painted yet, but could be
/// seen.
fn missing(state: &State) -> Vec<(u32, usize)> {
    let page = &state.domains.ui.state.view;
    let settings = &state.domains.settings;
    let now = settings.theme.wallpaper;
    let wallpapers = &state.wallpapers;
    let painted = wallpapers.behind().map(|one| one.number());
    let mut missing = Vec::new();
    let shows = !state.is_authenticated || is_behind(page);
    if shows && painted != Some(now) {
        missing.push((now, HIGH));
    }
    if matches!(page, ViewState::UserSettings)
        && settings.current_section == SettingsSection::Theme
        && !state.interface_mode.is_tenfoot()
    {
        let offers = wallpapers.offers(now).into_iter();
        let offers = offers.filter(|one| wallpapers.small(*one).is_none());
        missing.extend(offers.map(|one| (one, SMALL)));
    }
    missing
}

/// Paints what is missing, each one by itself.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    let missing = missing(state).into_iter();
    Subscription::batch(missing.map(|one| Subscription::run_with(one, paint)))
}

fn paint(
    &(number, high): &(u32, usize),
) -> impl Stream<Item = DomainMessage> + use<> {
    let paint = move || Arc::new(Wallpaper::new(number, &PAINTINGS, high));
    let painted = async move { tokio::task::spawn_blocking(paint).await };
    stream::once(painted).filter_map(|painted| {
        let painted = painted
            .inspect_err(|error| log::error!("No wallpaper: {error}"))
            .ok();
        future::ready(painted.map(|painted| Message::Painted(painted).into()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::settings::sections::theme::ThemeMessage;
    use crate::domains::ui::settings_ui::update::update_settings_ui;

    fn start() -> State {
        State::new("http://127.0.0.1:9".into())
    }

    /// Paints what is missing, as the subscription does it.
    fn paint_all(state: &mut State) {
        for (number, high) in missing(state) {
            let new = Wallpaper::new(number, &PAINTINGS, high);
            drop(update(state, Message::Painted(Arc::new(new))));
        }
        assert!(missing(state).is_empty());
    }

    fn take(state: &mut State, number: u32) {
        let take = ThemeMessage::Wallpaper(number);
        drop(update_settings_ui(state, SettingsUiMessage::Theme(take)));
    }

    /// People keep the number of the one they chose, so what a number looks
    /// like must never change.
    #[test]
    fn a_number_looks_as_it_always_did() {
        // How bright each sixth of the picture is, and which color it takes.
        // There is one for every kind of light.
        for (number, bright, colors) in [
            (0, [63, 58, 90, 69, 50, 65], [128; 6]),
            (3, [12, 9, 7, 82, 67, 60], [228, 134, 124, 147, 131, 208]),
            (5, [21, 52, 59, 76, 54, 40], [130, 156, 159, 171, 93, 106]),
            (7, [42, 44, 40, 31, 66, 55], [174, 133, 116, 173, 160, 100]),
            (8, [47, 18, 11, 12, 53, 15], [126, 128, 121, 129, 137, 91]),
            (11, [65, 65, 73, 44, 38, 50], [50, 109, 122, 192, 151, 215]),
            (20, [93, 49, 21, 34, 32, 48], [128, 182, 164, 146, 152, 204]),
        ] {
            let new = Wallpaper::new(number, &PAINTINGS, 64);
            let mut sums = [[0; 6]; 2];
            for (at, point) in new.points().chunks_exact(2).enumerate() {
                let (row, column) = (at / new.wide(), at % new.wide());
                let sixth = row / 32 * 3 + column / 32;
                for (sums, part) in sums.iter_mut().zip(point) {
                    sums[sixth] += i32::from(*part);
                }
            }
            for (sums, before) in sums.into_iter().zip([bright, colors]) {
                let now = sums.map(|sum| sum / (32 * 32));
                let near = |(now, before): (i32, i32)| now.abs_diff(before) < 3;
                assert!(
                    now.into_iter().zip(before).all(near),
                    "{number}: {now:?} instead of {before:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn only_what_can_be_seen_is_painted() {
        let mut state = start();
        // It is behind the page for signing in as well.
        assert_eq!(missing(&state), [(0, HIGH)]);
        state.is_authenticated = true;
        state.domains.ui.state.view = ViewState::Player;
        assert!(missing(&state).is_empty());
        state.domains.ui.state.view = ViewState::Library;
        assert_eq!(missing(&state), [(0, HIGH)]);
        paint_all(&mut state);

        state.domains.ui.state.view = ViewState::UserSettings;
        state.domains.settings.current_section = SettingsSection::Playback;
        assert!(missing(&state).is_empty());
        state.domains.settings.current_section = SettingsSection::Theme;
        let small = state.wallpapers.offers(0).map(|one| (one, SMALL));
        assert_eq!(missing(&state), small);
        paint_all(&mut state);
    }

    #[tokio::test]
    async fn whoever_takes_one_still_sees_the_same_ones() {
        let mut state = start();
        state.domains.ui.state.view = ViewState::UserSettings;
        state.domains.settings.current_section = SettingsSection::Theme;
        paint_all(&mut state);
        let offers = state.wallpapers.offers(0);
        for number in [offers[3], offers[5], offers[0], offers[1]] {
            take(&mut state, number);
            assert_eq!(state.wallpapers.offers(number), offers);
            // The one of before stays until this one is painted.
            assert_eq!(missing(&state), [(number, HIGH)]);
            assert_ne!(state.wallpapers.behind().unwrap().number(), number);
            paint_all(&mut state);
            assert_eq!(state.wallpapers.behind().unwrap().number(), number);
        }

        // Others come, but not in the place of the one that was taken.
        drop(update(&mut state, Message::Others));
        let others = state.wallpapers.offers(offers[1]);
        assert_eq!(others[0], offers[1]);
        assert!(!others[1..].iter().any(|one| offers.contains(one)));
        let small = others[1..].iter().map(|one| (*one, SMALL));
        assert_eq!(missing(&state), small.collect::<Vec<_>>());
        paint_all(&mut state);
        assert_eq!(state.wallpapers.small.len(), 6);
    }

    #[tokio::test]
    async fn a_late_one_does_not_come_behind_the_pages() {
        let mut state = start();
        state.domains.ui.state.view = ViewState::Library;
        paint_all(&mut state);
        take(&mut state, 7);
        take(&mut state, 8);
        let late = Wallpaper::new(7, &PAINTINGS, HIGH);
        drop(update(&mut state, Message::Painted(Arc::new(late))));
        assert_eq!(state.wallpapers.behind().unwrap().number(), 0);
        paint_all(&mut state);
        assert_eq!(state.wallpapers.behind().unwrap().number(), 8);
    }
}
