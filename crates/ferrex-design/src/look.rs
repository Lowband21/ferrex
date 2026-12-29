//! How all apps of one person look.
//!
//! Somebody chooses a [`Look`] in the desktop app, and the server keeps it with
//! the account. The desktop app and the console in the browser make their
//! [`Palette`] from it. The apps for phones and televisions were drawn with
//! named [tokens](Look::tokens) of their own, which follow the same colors, and
//! get the [`Wallpaper`](crate::wallpaper::Wallpaper) as a finished picture.

use crate::{
    DesignBundle, Platform,
    palette::{Colors, Palette, Rgb, Tint},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};

/// How much of a wallpaper shows at most. With more of it, the words in front
/// could not be read.
const MOST: f32 = 0.8;

/// Counts up when the same look gives another picture. The apps then fetch it
/// again.
const DRAWING: u32 = 1;

/// What somebody chose.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// The one color that somebody picked, and what goes with it.
    pub colors: Colors,
    /// The number of the wallpaper behind the pages.
    pub wallpaper: u32,
    /// How much of it shows, in percent.
    pub wallpaper_shows: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            colors: Colors::default(),
            wallpaper: 0,
            wallpaper_shows: 50.0,
        }
    }
}

impl Look {
    /// The nearest one that there is.
    #[must_use]
    pub fn valid(self) -> Self {
        let shows = self.wallpaper_shows;
        let shows = if shows.is_finite() { shows } else { 50.0 };
        Self {
            colors: self.colors.valid(),
            wallpaper: self.wallpaper,
            wallpaper_shows: shows.clamp(0.0, 100.0),
        }
    }

    /// Every color of the desktop app and of the console.
    pub fn palette(&self) -> Palette {
        self.colors.into()
    }

    /// How much of the wallpaper shows, from 0 to 1.
    pub fn share(&self) -> f32 {
        MOST * self.valid().wallpaper_shows / 100.0
    }

    /// Names the picture behind the pages. Another name is another picture.
    pub fn picture(&self) -> String {
        let palette = self.palette();
        let mut digest = Sha256::new();
        for part in [DRAWING, self.wallpaper, self.share().to_bits()] {
            digest.update(part.to_be_bytes());
        }
        digest.update(palette.canvas.0);
        for paint in palette.paints().as_flattened() {
            digest.update(paint.0);
        }
        let digest = digest.finalize();
        digest[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Every color token of the apps for phones and televisions, as
    /// `#RRGGBBAA` under its name in `design/tokens/shipped.json`.
    pub fn tokens(&self) -> BTreeMap<String, String> {
        let colors = self.colors.valid();
        let usual = colors == Colors::default();
        let (palette, tint) = (Palette::from(colors), Tint::from(colors));
        let shown = |name: &str, drawn: Rgb| {
            if usual {
                return drawn;
            }
            match Takes::of(name) {
                Takes::Surface => tint.on(drawn),
                Takes::Slate => tint.on_slate(drawn),
                // As light as the desktop app makes them for lines and words.
                Takes::First => palette.first.lifted(palette.selected, 4.5),
                Takes::Third => palette.third.lifted(palette.pressed, 3.0),
                Takes::Second => palette.second,
                Takes::OnSecond => {
                    // A leading action can be light, such as a yellow one.
                    let reads = drawn.contrast(palette.second) >= 3.0;
                    if reads { drawn } else { palette.canvas }
                }
                Takes::ToneOfFirst => palette.first.toned_like(drawn),
                Takes::ToneOfThird => palette.third.toned_like(drawn),
                Takes::Nothing => drawn,
            }
        };
        let tokens = SHIPPED.iter().map(|(name, (drawn, alpha))| {
            let Rgb([r, g, b]) = shown(name, *drawn);
            let color = format!("#{r:02X}{g:02X}{b:02X}{alpha:02X}");
            (name.clone(), color)
        });
        tokens.collect()
    }
}

/// What an app asks the server to keep.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    /// What somebody has chosen.
    pub chosen: Look,
    /// How long ago. The one that was chosen last counts, and a computer that
    /// was offline can tell of its own much later.
    #[serde(default)]
    pub seconds_ago: u64,
}

/// The look of an account, as the server tells it to the apps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountLook {
    /// What somebody has chosen. Without it, the apps have the usual look.
    pub chosen: Option<Look>,
    /// [`Look::tokens`].
    pub colors: BTreeMap<String, String>,
    /// [`Look::picture`].
    pub picture: String,
}

impl From<Option<Look>> for AccountLook {
    fn from(chosen: Option<Look>) -> Self {
        let look = chosen.unwrap_or_default();
        Self {
            chosen,
            colors: look.tokens(),
            picture: look.picture(),
        }
    }
}

/// The color tokens as they were drawn, each with how much it covers.
static SHIPPED: LazyLock<BTreeMap<String, (Rgb, u8)>> = LazyLock::new(|| {
    let shipped = include_str!("../../../design/tokens/shipped.json");
    let bundle: DesignBundle =
        serde_json::from_str(shipped).expect("the shipped tokens are whole");
    let resolved = bundle.resolve(Platform::AndroidMobile);
    let colors = resolved.expect("the shipped tokens are valid").colors;
    let read = |color: String| {
        let (color, alpha) = color.split_at(7);
        let alpha = u8::from_str_radix(alpha, 16).ok()?;
        Some((Rgb::read(color)?, alpha))
    };
    colors
        .into_iter()
        .map(|(name, color)| (name, read(color).expect("it is a color")))
        .collect()
});

/// Where a token has its color from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// It is a surface, a line or a quiet word.
    Surface,
    /// The same, but it was drawn in the blue of slate.
    Slate,
    /// It marks what is chosen, and it is a word as well.
    First,
    /// It is the leading action.
    Second,
    /// It lies on the leading action.
    OnSecond,
    /// It says how much or how far.
    Third,
    /// It is a darker or a lighter one of the first color.
    ToneOfFirst,
    /// It is a darker or a lighter one of the third color.
    ToneOfThird,
    /// It says the same in every palette, so it looks the same.
    Nothing,
}

impl Takes {
    fn of(token: &str) -> Self {
        match token {
            "color.accent" => Self::First,
            "color.browse.play_action" => Self::Second,
            "color.browse.on_play_action" => Self::OnSecond,
            "color.browse.progress" => Self::Third,
            "color.browse.sign_in"
            | "color.signal.blue"
            | "color.signal.cyan_dim"
            | "color.wash.focus" => Self::ToneOfFirst,
            "color.private.violet"
            | "color.private.violet_dim"
            | "color.wash.violet" => Self::ToneOfThird,
            "color.browse.text" | "color.text.primary" => Self::Nothing,
            _ if token.starts_with("color.status.") => Self::Nothing,
            _ if token.starts_with("color.browse.") => Self::Surface,
            _ => Self::Slate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{Pairing, Seed};

    /// Colors from everywhere, also very dark, very light and gray ones.
    fn looks() -> impl Iterator<Item = Look> {
        let hues = (0..24).map(|step| 15.0 * step as f32);
        hues.flat_map(|hue| {
            [(0.0, 60.0), (50.0, 78.0), (100.0, 12.0), (100.0, 97.0)]
                .into_iter()
                .flat_map(move |(strength, light)| {
                    Pairing::ALL.map(|pairing| Look {
                        colors: Colors {
                            seed: Seed {
                                hue,
                                strength,
                                light,
                            },
                            pairing,
                            ..Colors::default()
                        },
                        ..Look::default()
                    })
                })
        })
    }

    fn color(tokens: &BTreeMap<String, String>, name: &str) -> Rgb {
        Rgb::read(&tokens[name][..7]).unwrap()
    }

    #[test]
    fn the_usual_colors_are_those_that_the_apps_were_drawn_with() {
        let tokens = Look::default().tokens();
        assert!(tokens.len() > 40);
        for (name, (drawn, alpha)) in SHIPPED.iter() {
            assert_eq!(color(&tokens, name), *drawn, "{name}");
            assert_eq!(tokens[name][7..], format!("{alpha:02X}"));
        }
        assert_eq!(tokens["color.accent"], "#85C6C8FF");
        assert_eq!(tokens["color.poster.scrim"], "#020617CC");
    }

    #[test]
    fn a_phone_has_the_colors_of_the_desktop() {
        for look in looks() {
            let (tokens, palette) = (look.tokens(), look.palette());
            for (name, same) in [
                ("canvas", palette.canvas),
                ("header_context", palette.track),
                ("header_chosen", palette.pressed),
                ("header_rule", palette.seam_strong),
                ("muted", palette.soft),
                ("text", palette.text),
                ("play_action", palette.second),
            ] {
                let token = color(&tokens, &format!("color.browse.{name}"));
                assert_eq!(token, same, "{name}, {look:?}");
            }
        }
    }

    #[test]
    fn words_and_lines_of_a_phone_can_be_seen_with_every_seed() {
        for look in looks() {
            let tokens = look.tokens();
            let browse =
                |name: &str| color(&tokens, &format!("color.browse.{name}"));
            for ground in [
                "canvas",
                "drawer",
                "details_action",
                "card",
                "panel",
                "raised",
                "header",
                "header_cell",
            ] {
                let ground = browse(ground);
                for word in [
                    color(&tokens, "color.accent"),
                    browse("muted"),
                    browse("text"),
                ] {
                    assert!(word.contrast(ground) >= 4.5, "{look:?}");
                }
            }
            // Dark words lie on the accent.
            let accent = color(&tokens, "color.accent");
            assert!(browse("canvas").contrast(accent) >= 4.5, "{look:?}");
            let [play, on_play] = ["play_action", "on_play_action"].map(browse);
            assert!(on_play.contrast(play) >= 3.0, "{look:?}");
            let [progress, track] = ["progress", "track"].map(browse);
            assert!(progress.contrast(track) >= 2.9, "{look:?}");
            for container in ["color.signal.cyan_dim", "color.browse.sign_in"] {
                let container = color(&tokens, container);
                assert!(browse("text").contrast(container) >= 4.5, "{look:?}");
            }
        }
    }

    #[test]
    fn what_says_the_same_everywhere_looks_the_same() {
        for look in looks() {
            let tokens = look.tokens();
            for name in ["error", "error_dim", "success", "warning"] {
                let name = format!("color.status.{name}");
                assert_eq!(color(&tokens, &name), SHIPPED[&name].0);
            }
        }
    }

    #[test]
    fn a_picture_has_another_name_when_it_looks_different() {
        let usual = Look::default();
        assert_eq!(usual.picture(), usual.picture());
        assert_eq!(usual.picture().len(), 32);
        let mut names = vec![usual.picture()];
        let mut other = |change: fn(&mut Look)| {
            let mut look = usual;
            change(&mut look);
            let name = look.picture();
            assert!(!names.contains(&name), "{look:?}");
            names.push(name);
        };
        other(|look| look.wallpaper = 7);
        other(|look| look.wallpaper_shows = 51.0);
        other(|look| look.colors.seed.hue = 290.0);
        other(|look| look.colors.pairing = Pairing::Three);
        other(|look| look.colors.panels = 150.0);
    }

    #[test]
    fn a_broken_look_does_no_harm() {
        let broken = Look {
            wallpaper_shows: f32::NAN,
            ..Look::default()
        };
        assert_eq!(broken.valid(), Look::default());
        assert_eq!(broken.share(), Look::default().share());
        let far = Look {
            wallpaper_shows: 900.0,
            ..Look::default()
        };
        assert_eq!(far.share(), MOST);
        let read: Look = serde_json::from_str("{}").unwrap();
        assert_eq!(read, Look::default());
    }
}
