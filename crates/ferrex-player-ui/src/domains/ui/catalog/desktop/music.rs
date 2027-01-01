//! Music controls choose the content to browse. Each choice owns its card
//! geometry, independently of the saved video layout for this account.
use super::*;
use crate::infra::constants::layout::calculations::ScaledLayout;

impl Surface {
    pub(super) fn music_tabs(
        &self,
    ) -> Vec<(&'static str, Icon, &'static str, bool, UiMessage)> {
        if !self.music()
            || !matches!(self.nav.visit().route, CatalogRoute::Titles { .. })
        {
            return Vec::new();
        }
        [
            ("albums", Icon::Disc3, "Albums"),
            ("artists", Icon::Users, "Artists"),
            ("songs", Icon::Music, "Songs"),
            ("videos", Icon::Video, "Videos"),
        ]
        .into_iter()
        .map(|(key, icon, name)| {
            let selected = self.shelf == key;
            let event = if selected {
                UiMessage::NoOp
            } else {
                self.click(Action::Shelf(key))
            };
            (key, icon, name, selected, event)
        })
        .collect()
    }

    pub(crate) fn music_videos(&self) -> bool {
        self.music()
            && match self.nav.visit().route {
                CatalogRoute::Titles { .. } => self.shelf == "videos",
                CatalogRoute::Children { scheme, .. } => {
                    matches!(scheme.as_str(), "videos" | "music_videos")
                }
                _ => false,
            }
    }

    pub(in super::super) fn card_layout(&self, state: &State) -> ScaledLayout {
        let mut layout = poster::layout(state, self.music());
        if self.music_videos() {
            // Use the same geometry for skeletons, image demand, the index
            // cursor and the finished card, including on a narrow window.
            let width = (layout.poster_width * 1.55).min(
                (state.window_size.width - 72. * layout.scale)
                    .max(layout.poster_width),
            );
            let height = width * 9. / 16.;
            layout.container_width += width - layout.poster_width;
            layout.container_height += height - layout.poster_height;
            layout.poster_total_height += height - layout.poster_height;
            layout.row_height += height - layout.poster_height;
            layout.poster_width = width;
            layout.poster_height = height;
        }
        layout
    }
}
