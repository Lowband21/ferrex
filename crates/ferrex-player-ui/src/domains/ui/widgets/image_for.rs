//! Declarative image widget for the unified image system
//!
//! This widget provides a simple, declarative API for displaying media images
//! with automatic loading, caching, and animation support.

use crate::{
    domains::{
        metadata::image_service::{FirstDisplayHint, UnifiedImageService},
        ui::{
            menu::{DesktopMenu, MenuAppearance, MenuButton},
            messages::UiMessage,
            views::virtual_carousel::types::CarouselKey,
        },
    },
    infra::{
        image_log::register_media_title,
        service_registry,
        shader_widgets::poster::{
            Poster, PosterFace, PosterInstanceKey,
            animation::{
                AnimatedPosterBounds, AnimationBehavior, AnimationConfig,
                PosterAnimationType,
            },
            poster,
        },
        theme::{accent, fallback_theme_color_for},
    },
};

use ferrex_core::player_prelude::{ImageRequest, Priority};

use ferrex_model::{
    EpisodeReference, ImageSize, MovieReference, SeasonReference, Series,
};

use ferrex_player_kit::{color::mix, tone, word};

use iced::{Color, Element, Length, widget::image::Handle};

use lucide_icons::Icon;
use rand::random;
use std::{
    collections::HashSet,
    hash::{Hash, Hasher},
    sync::{Arc, LazyLock, Mutex, PoisonError},
};
use uuid::Uuid;

/// Cached image data to avoid repeated lookups
#[derive(Debug, Clone)]
struct CachedImageData {
    handle: Handle,
    loaded_at: Option<std::time::Instant>,
    instance_hash: u64,
}

/// How much layout space the poster widget should claim.
///
/// This is intentionally independent from the requested image/cache size and
/// the visible display size. The policy separates three regions:
///
/// - the visible poster bounds (rounded corners, placeholder, progress bar);
/// - optional effect-reserved bounds for hover/glow/scale overflow;
/// - optional shader title/meta text zone below the poster.
///
/// Callers that use native Iced text should keep shader text unset and choose
/// [`PosterLayoutBounds::Tight`] or [`PosterLayoutBounds::ReserveEffects`].
/// Callers that set shader title/meta text must reserve one of the text-zone
/// variants so text cannot draw into unrelated rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosterLayoutBounds {
    /// Layout bounds equal the visible poster size.
    Tight,
    /// Layout bounds include padding for hover/glow/scale effects only.
    ReserveEffects,
    /// Layout bounds include the shader title/meta zone below the visible poster.
    ReserveText,
    /// Layout bounds include both effect padding and the shader title/meta zone.
    ReserveEffectsAndText,
}

impl PosterLayoutBounds {
    fn reserve_text_zone(self) -> Self {
        match self {
            PosterLayoutBounds::Tight | PosterLayoutBounds::ReserveText => {
                PosterLayoutBounds::ReserveText
            }
            PosterLayoutBounds::ReserveEffects
            | PosterLayoutBounds::ReserveEffectsAndText => {
                PosterLayoutBounds::ReserveEffectsAndText
            }
        }
    }

    fn reserves_text_zone(self) -> bool {
        matches!(
            self,
            PosterLayoutBounds::ReserveText
                | PosterLayoutBounds::ReserveEffectsAndText
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestMode {
    Normal,
    BrowsePoster,
    Skip,
}

/// A declarative image widget that integrates with UnifiedImageService
#[derive(Debug, Clone)]
pub struct ImageFor {
    instance: PosterInstanceKey,
    /// TMDB image variant id (`tmdb_image_variants.id`) to request.
    ///
    /// `None` means "no known image" and will render only a placeholder.
    iid: Option<Uuid>,
    request_size: ImageSize,
    /// Without one it has the corner of a cover of its size.
    radius: Option<f32>,
    width: Length,
    height: Length,
    placeholder_icon: Icon,
    placeholder_text: Option<String>,
    scoped_loading: bool,
    priority: Priority,
    animation: AnimationBehavior,
    theme_color: Option<Color>,
    is_hovered: bool,
    hover_scale_enabled: bool,
    on_play: Option<UiMessage>,
    on_click: Option<UiMessage>,
    progress: Option<f32>,
    progress_color: Option<Color>,
    rotation_y: Option<f32>,
    // A passive image has no menu face, so it can never get a menu target.
    menu_face: Option<PosterFace>,
    menu: MenuAppearance,
    // Optimization: Cache to avoid repeated lookups
    cached_data: Option<CachedImageData>,
    request_mode: RequestMode,
    // Text rendered below the poster by the shader
    title: Option<String>,
    meta: Option<String>,
    // Animation configuration snapshot used for config-aware bounds + animations.
    // Keeping this as a value avoids lifetime plumbing and allows per-widget overrides.
    animation_config: Option<AnimationConfig>,
    // Whether layout should be tight to the visible poster or reserve effect overflow.
    layout_bounds: PosterLayoutBounds,
    // Optional explicit shader title/meta zone height in layout pixels.
    shader_text_zone_height: Option<f32>,
}

pub(crate) fn initials(title: &str) -> String {
    title
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

fn cover_letters(label: String, size: f32) -> iced::widget::Text<'static> {
    iced::widget::text(label)
        .shaping(iced::widget::text::Shaping::Advanced)
        .font(ferrex_player_kit::Kit::font(iced::font::Weight::Semibold))
        .size(size)
}

/// Audio detail, playback and downloads share the library tile's fallback.
/// This is a passive cover. It has neither an image request nor poster actions.
pub(crate) fn album_tile(
    name: &str,
    size: iced::Size,
    corner: f32,
) -> Element<'static, UiMessage> {
    use iced::widget::{Stack, container, image};
    let side = size.width.min(size.height);
    let tile = image(missing_cover())
        .content_fit(iced::ContentFit::Fill)
        .expand(true)
        .width(size.width)
        .height(size.height)
        .border_radius(corner);
    let mut layers = Stack::new().push(tile);
    if side >= 24. {
        let letters = initials(name);
        let scale = if letters.chars().count() > 2 {
            0.16
        } else {
            0.22
        };
        let label = cover_letters(letters, (side * scale).clamp(12., 128.))
            .color(mix(word::soft(), word::text(), 0.6).scale_alpha(0.82));
        layers = layers
            .push(container(label).center_x(size.width).center_y(size.height));
    }
    layers.into()
}

impl ImageFor {
    /// Keep the poster as the base layer so its bounds, progress, gestures
    /// and menu hit targets survive when the catalogue has no image ID.
    /// Let both indexed and account-scoped requests use the ordinary
    /// loading shader. Only draw initials or a glyph for missing artwork.
    pub(crate) fn artwork(self, desktop: bool) -> Element<'static, UiMessage> {
        use iced::widget::{Stack, container};

        if (!desktop && self.placeholder_text.is_none())
            || self.iid.is_some()
            || self.scoped_loading
            || self.cached_data.is_some()
            || self.layout_bounds != PosterLayoutBounds::Tight
        {
            return self.into();
        }
        let (Length::Fixed(width), Length::Fixed(height)) =
            (self.width, self.height)
        else {
            return self.into();
        };
        let icon = self.placeholder_icon;
        let show = self.front()
            && self.rotation_y.is_none_or(|angle| angle.abs() < 0.001);
        let front = create_shader_from_cached(
            missing_cover(),
            instance_hash_for(&self),
            None,
            AnimationBehavior::constant(PosterAnimationType::None),
            &self,
            AnimatedPosterBounds::new(width, height),
            0.,
        );
        let play = self.on_play.is_some();
        // Square Music tiles use their initials as the cover. Yield the
        // centre to the play affordance only while it is actually visible.
        let monogram = desktop
            && self.placeholder_text.is_some()
            && (width - height).abs() < 1.;
        let stack = Stack::new().push(front);
        if !show
            || width.min(height) < 24.
            || (monogram && play && self.is_hovered)
        {
            return stack.into();
        }
        let size = (width.min(height) * 0.22).clamp(14., 44.);
        let mark = match self
            .placeholder_text
            .filter(|label| !label.trim().is_empty())
        {
            Some(label) => cover_letters(label, size),
            None => crate::common::ui_utils::icon_text_with_size(icon, size),
        }
        .color(mix(word::soft(), word::text(), 0.6).scale_alpha(0.82));
        // Leave the middle of interactive posters free for the Play target.
        let mark =
            container(mark)
                .center_x(width)
                .center_y(if play && !monogram {
                    height * 0.58
                } else {
                    height
                });
        stack.push(mark).into()
    }

    /// Create a new image widget for the given media ID
    #[cfg_attr(
        any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ),
        profiling::function
    )]
    pub fn new(media_id: Uuid) -> Self {
        Self::for_instance(PosterInstanceKey::standalone(media_id))
    }

    /// Retain the owner's full occurrence for rendering, hover and commands.
    /// An instance identifies artwork whether or not it has a menu.
    pub(crate) fn for_instance(instance: PosterInstanceKey) -> Self {
        use crate::infra::constants::layout::poster;
        let media_id = instance.media_id;
        Self {
            instance,
            iid: None,
            request_size: ImageSize::poster(),
            radius: None,
            width: Length::Fixed(poster::BASE_WIDTH),
            height: Length::Fixed(poster::BASE_HEIGHT),
            // Might want to use a different default icon
            placeholder_icon: Icon::FileArchive,
            placeholder_text: None,
            scoped_loading: false,
            priority: Priority::Preload,
            // Default: flip on first display, fade on subsequent displays
            animation: AnimationBehavior::fade_slow_then_quick(),
            theme_color: Some(fallback_theme_color_for(media_id)),
            is_hovered: false,
            hover_scale_enabled:
                crate::infra::constants::layout::animation::POSTER_HOVER_ZOOM,
            on_play: None,
            on_click: None,
            progress: None,
            progress_color: None,
            rotation_y: None,
            menu_face: None,
            menu: Default::default(),
            cached_data: None,
            request_mode: RequestMode::Normal,
            title: None,
            meta: None,
            animation_config: None,
            layout_bounds: PosterLayoutBounds::ReserveEffects,
            shader_text_zone_height: None,
        }
    }

    /// Supply a display-ready image bound to the caller's current permission.
    /// Use the same shader, hit regions and captions, without inventing a
    /// movie image ID or publishing the pixels to the global image cache.
    pub(crate) fn scoped_image(
        mut self,
        handle: Option<&Handle>,
        pending: bool,
    ) -> Self {
        self.scoped_loading = handle.is_none() && pending;
        self.iid = None;
        self.request_mode = RequestMode::Skip;
        self.cached_data = handle.map(|handle| CachedImageData {
            handle: handle.clone(),
            loaded_at: None,
            instance_hash: instance_hash_for(&self),
        });
        self
    }

    /// Set the TMDB image variant id to load.
    pub fn iid(mut self, iid: Option<Uuid>) -> Self {
        self.iid = iid;
        self
    }

    /// Set the image size/type to request from the image service.
    ///
    /// This controls cache/fetch quality only. It does **not** change the
    /// widget's visible display size.
    pub fn request_size(mut self, size: ImageSize) -> Self {
        self.request_size = size;
        self
    }

    /// Legacy convenience for callers that still want request size and display
    /// size coupled together.
    ///
    /// Prefer [`ImageFor::request_size`] plus [`ImageFor::display_size`] in new
    /// code so image quality and layout are not conflated.
    pub fn size(mut self, size: ImageSize) -> Self {
        // Update dimensions based on size for backwards compatibility.
        if let Some((w, h)) = size.dimensions() {
            self.width = Length::Fixed(w as f32);
            self.height = Length::Fixed(h as f32);
        }
        self.request_size = size;
        self
    }

    /// Set the visible display size in layout pixels.
    pub fn display_size(mut self, width: f32, height: f32) -> Self {
        self.width = Length::Fixed(width);
        self.height = Length::Fixed(height);
        self
    }

    /// Set the poster layout bounds policy.
    pub fn layout_bounds(mut self, layout_bounds: PosterLayoutBounds) -> Self {
        self.layout_bounds = layout_bounds;
        self
    }

    /// Set an explicit shader title/meta text zone height in layout pixels.
    ///
    /// This is useful for non-poster aspect cards whose visible height should
    /// not shrink the title/meta reservation below the shader's two-line text
    /// design. The value is only used when shader title/meta text is enabled.
    pub fn shader_text_zone_height(mut self, height: f32) -> Self {
        self.shader_text_zone_height = Some(height.max(0.0));
        self
    }

    /// Make the widget claim only the visible poster rectangle in layout.
    pub fn tight_bounds(mut self) -> Self {
        self.layout_bounds = PosterLayoutBounds::Tight;
        self
    }

    /// Reserve layout space for hover/glow/scale effect overflow.
    pub fn reserve_effect_bounds(mut self) -> Self {
        self.layout_bounds = PosterLayoutBounds::ReserveEffects;
        self
    }

    /// Set the corner radius. A cover follows its size without it.
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
        self
    }

    /// Set custom width
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Set custom height
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Set the placeholder icon
    pub fn placeholder(mut self, icon: Icon) -> Self {
        self.placeholder_icon = icon;
        self
    }

    /// Use initials in the absence of a known image. Never put a mark
    /// over a loading picture.
    pub(crate) fn initials_for(self, title: &str) -> Self {
        if self.iid.is_some() {
            self
        } else {
            self.placeholder_text(initials(title))
        }
    }

    /// A short label instead of the icon in artwork with no image.
    pub fn placeholder_text(mut self, text: impl Into<String>) -> Self {
        self.placeholder_text = Some(text.into());
        self
    }

    /// Set the loading priority
    pub fn priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    /// Set priority based on visibility (convenience method)
    pub fn visible(mut self, is_visible: bool) -> Self {
        self.priority = if is_visible {
            Priority::Visible
        } else {
            Priority::Preload
        };
        self
    }

    /// Set a custom animation behavior.
    pub fn animation_behavior(mut self, behavior: AnimationBehavior) -> Self {
        self.animation = behavior;
        self
    }

    /// Set the default fade animation using explicit config from RuntimeConfig.
    /// This is the preferred method when animation timing is user-configurable.
    /// Also stores the config for config-aware bounds calculation.
    pub fn with_animation_config(mut self, config: &AnimationConfig) -> Self {
        self.animation = AnimationBehavior::fade_slow_then_quick_with(config);
        self.animation_config = Some(*config);
        self
    }

    // A one-shot hint is consumed on a cache lookup. Explicit desktop
    // timing must win on that frame as well as on subsequent redraws.
    fn display_animation(
        &self,
        hint: Option<FirstDisplayHint>,
    ) -> AnimationBehavior {
        if self.animation_config.is_some()
            || self.animation
                == AnimationBehavior::constant(PosterAnimationType::None)
        {
            return self.animation;
        }
        match hint {
            Some(FirstDisplayHint::FlipOnce) => {
                AnimationBehavior::flip_then_fade()
            }
            Some(FirstDisplayHint::FastThenSlow) => {
                AnimationBehavior::default()
            }
            None => self.animation,
        }
    }

    /// Disable animation
    pub fn no_animation(mut self) -> Self {
        self.animation = AnimationBehavior::constant(PosterAnimationType::None);
        self
    }

    /// Preserve hover actions and a stable hit region. Only the visual
    /// transition and the scale effect are suppressed.
    pub(crate) fn reduce_motion(self, reduced: bool) -> Self {
        if reduced {
            self.no_animation().hover_scale_enabled(false)
        } else {
            self
        }
    }

    /// Set the theme color for flip animation backface
    pub fn theme_color(mut self, color: Color) -> Self {
        self.theme_color = Some(color);
        self
    }

    /// Set the hover state
    pub fn is_hovered(mut self, hovered: bool) -> Self {
        self.is_hovered = hovered;
        self
    }

    /// Set whether hover contributes poster scale.
    ///
    /// Hover state still drives overlays, pointer handling, and image priority;
    /// disabling this only suppresses the render-time hover enlargement.
    pub fn hover_scale_enabled(mut self, enabled: bool) -> Self {
        self.hover_scale_enabled = enabled;
        self
    }

    /// Set the play button callback
    pub fn on_play(mut self, message: UiMessage) -> Self {
        self.on_play = Some(message);
        self
    }

    /// Set the click callback (for empty space)
    pub fn on_click(mut self, message: UiMessage) -> Self {
        self.on_click = Some(message);
        self
    }

    /// Set the watch progress (0.0 = unwatched, below 1.0 = in progress, 1.0 = watched)
    pub fn progress(mut self, progress: f32) -> Self {
        self.progress = Some(progress.clamp(0.0, 1.0));
        self
    }

    /// Set the progress indicator color
    pub fn progress_color(mut self, color: Color) -> Self {
        self.progress_color = Some(color);
        self
    }

    /// Override rotation_y for custom flip control
    pub fn rotation_y(mut self, rotation: f32) -> Self {
        self.rotation_y = Some(rotation);
        self
    }

    pub(crate) fn instance(&self) -> &PosterInstanceKey {
        &self.instance
    }

    /// Details supplies its own current face. Artwork with no menu owner
    /// never becomes a pointer target merely by acquiring an image ID.
    pub(crate) fn menu_face(mut self, face: PosterFace) -> Self {
        self.menu_face = Some(face);
        self
    }

    /// Attach pointer input and render the corresponding face together.
    pub(crate) fn pointer_menu(self, state: &crate::state::State) -> Self {
        let ui = &state.domains.ui.state;
        if let Some(menu) = ui.poster_menu_states.get(&self.instance) {
            self.menu_face(menu.face_from_angle())
                .rotation_y(menu.angle)
        } else if ui.poster_menu_open.as_ref() == Some(&self.instance) {
            self.menu_face(PosterFace::Back)
                .rotation_y(std::f32::consts::PI)
        } else {
            self.menu_face(PosterFace::Front)
        }
    }

    /// Bind the hover sign, flip animation, hit targets and keyboard commands
    /// to the very same occurrence.
    pub(crate) fn desktop_poster(
        self,
        state: &crate::state::State,
    ) -> (Self, DesktopMenu) {
        let menu = DesktopMenu::for_poster(state, &self);
        let mut image = self.pointer_menu(state);
        image.menu = menu.appearance();
        (image, menu)
    }

    pub(crate) fn front(&self) -> bool {
        self.visible_face() == PosterFace::Front
    }

    fn visible_face(&self) -> PosterFace {
        self.menu_face.unwrap_or(PosterFace::Front)
    }

    fn menu_target(&self) -> Option<PosterInstanceKey> {
        self.menu_face.map(|_| self.instance.clone())
    }

    pub(crate) fn unavailable_actions(
        &self,
    ) -> crate::domains::ui::menu::Unavailable {
        self.menu.unavailable
    }

    pub(crate) fn unavailable(
        mut self,
        actions: crate::domains::ui::menu::Unavailable,
    ) -> Self {
        self.menu.unavailable = actions;
        self
    }

    /// Set the keyboard/controller-selected backface menu button.
    pub fn selected_menu_button(mut self, button: Option<MenuButton>) -> Self {
        self.menu = MenuAppearance {
            controller: true,
            selected: button,
            ..Default::default()
        };
        self
    }

    /// If set, the image widget will not enqueue a fetch on cache miss and
    /// will render only a placeholder. Useful when metadata lacks a poster.
    pub fn skip_request(mut self, skip: bool) -> Self {
        self.request_mode = if skip {
            RequestMode::Skip
        } else {
            RequestMode::Normal
        };
        self
    }

    /// A repeated draw of a summary card is still part of Browse's
    /// replaceable poster window, including after a cache eviction.
    pub(crate) fn browse_poster(mut self) -> Self {
        self.request_mode = RequestMode::BrowsePoster;
        self
    }

    /// Set the title text to render below the poster (max 24 chars).
    ///
    /// Enabling shader text upgrades the current layout policy to reserve the
    /// shader text zone, preserving any existing effect reservation choice.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        let title = title.into();
        self.title = if title.is_empty() { None } else { Some(title) };
        if self.title.is_some() {
            self.layout_bounds = self.layout_bounds.reserve_text_zone();
        }
        self
    }

    /// Set the meta text (year, rating, etc.) to render below the title (max 16 chars).
    ///
    /// Enabling shader text upgrades the current layout policy to reserve the
    /// shader text zone, preserving any existing effect reservation choice.
    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        let meta = meta.into();
        self.meta = if meta.is_empty() { None } else { Some(meta) };
        if self.meta.is_some() {
            self.layout_bounds = self.layout_bounds.reserve_text_zone();
        }
        self
    }

    /// Set the carousel context for unique poster instance identification.
    /// This is used to differentiate the same media appearing in multiple carousels.
    pub fn carousel_key(mut self, key: CarouselKey) -> Self {
        self.instance.carousel_key = Some(key);
        self
    }

    /// Set caller-scoped item identity for duplicate entries in one rail.
    ///
    /// This does not replace the media id used for actions; it only
    /// disambiguates shader batching, animation state, and menu identity when
    /// the same media/image appears more than once in the same carousel or
    /// detail rail.
    pub fn item_identity(mut self, identity: impl Into<String>) -> Self {
        let identity = identity.into();
        self.instance.item_identity = if identity.is_empty() {
            None
        } else {
            Some(identity)
        };
        self
    }
}

/// Scale the default shader title/meta reservation for a visible poster height.
pub fn shader_text_zone_height_for_display(poster_height: f32) -> f32 {
    use crate::infra::constants::layout::poster;

    let scale = if poster::BASE_HEIGHT > 0.0 {
        poster_height / poster::BASE_HEIGHT
    } else {
        1.0
    };

    poster::SHADER_TEXT_ZONE_HEIGHT * scale.max(0.0)
}

fn instance_hash_for(image: &ImageFor) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    image.instance.hash(&mut hasher);
    image.iid.hash(&mut hasher);
    image.request_size.hash(&mut hasher);
    hasher.finish()
}

/// Helper function to create an image widget
pub fn image_for(media_id: Uuid) -> ImageFor {
    ImageFor::new(media_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(
        feature = "webos",
        target_os = "linux",
        not(feature = "mpv-vulkan-composited")
    ))]
    #[test]
    fn tv_uses_the_current_sessions_image_loader() {
        let (first, first_rx) = UnifiedImageService::new(1);
        service_registry::init_registry(Arc::new(first));
        let old = Arc::downgrade(&service_for_image().unwrap());
        drop(first_rx);
        let (next, _next_rx) = UnifiedImageService::new(1);
        let next = Arc::new(next);
        service_registry::init_registry(next.clone());
        assert!(Arc::ptr_eq(&service_for_image().unwrap(), &next));
        assert!(old.upgrade().is_none());
    }

    #[tokio::test]
    async fn artwork_identity_alone_never_installs_a_poster_menu() {
        use crate::domains::ui::{
            menu::{PosterMenuMessage, poster_menu_update},
            views::virtual_carousel::types::CarouselKey,
        };
        let mut state = crate::state::State::default();
        state.domains.settings.display.reduce_poster_motion = true;
        let key = PosterInstanceKey::new(
            Uuid::from_u128(5),
            Some(CarouselKey::HomeRow("row".into())),
        )
        .with_item_identity(Some("copy".into()));
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::Open(key.clone()),
        ));
        for iid in [None, Some(Uuid::from_u128(6))] {
            let image = ImageFor::for_instance(key.clone())
                .iid(iid)
                .is_hovered(true);
            assert_eq!(image.menu_target(), None);
            assert!(!image.menu.menu_hint);
            assert!(image.front());
            let (poster, _) = image.desktop_poster(&state);
            assert_eq!(poster.menu_target().as_ref(), Some(&key));
            assert!(poster.menu.menu_hint);
            assert!(!poster.front());
        }
    }

    #[test]
    fn hover_keeps_the_overlay_and_only_scales_by_opt_in() {
        let image = ImageFor::new(Uuid::nil()).is_hovered(true);
        assert!(image.is_hovered);
        assert!(!image.hover_scale_enabled);

        let opted_in = image.hover_scale_enabled(true);
        assert!(opted_in.hover_scale_enabled);
        let reduced = opted_in.reduce_motion(true);
        assert!(reduced.is_hovered);
        assert!(!reduced.hover_scale_enabled);
    }

    #[test]
    fn desktop_poster_timing_survives_first_lookup_and_reduced_motion_wins() {
        use std::time::{Duration, Instant};
        let runtime = crate::infra::runtime_config::RuntimeConfig {
            animation_texture_fade_initial_ms: Some(73),
            animation_texture_fade_ms: Some(280),
            ..Default::default()
        };
        let image = ImageFor::new(Uuid::nil())
            .with_animation_config(&runtime.animation_config());
        for hint in [
            Some(FirstDisplayHint::FlipOnce),
            Some(FirstDisplayHint::FastThenSlow),
            None,
        ] {
            let behavior = image.display_animation(hint);
            assert_eq!(
                behavior.select(Some(Instant::now())),
                PosterAnimationType::Fade {
                    duration: Duration::from_millis(73)
                }
            );
            assert_eq!(
                behavior.select(None),
                PosterAnimationType::Fade {
                    duration: Duration::from_millis(280)
                }
            );
        }
        let still = image.reduce_motion(true);
        assert_eq!(
            still
                .display_animation(Some(FirstDisplayHint::FlipOnce))
                .select(Some(Instant::now())),
            PosterAnimationType::None
        );
        let ordinary = ImageFor::new(Uuid::nil());
        assert!(matches!(
            ordinary
                .display_animation(Some(FirstDisplayHint::FlipOnce))
                .select(Some(Instant::now())),
            PosterAnimationType::Flip { .. }
        ));
    }

    #[test]
    fn shader_title_meta_reserve_text_zone_without_changing_effect_policy() {
        let image = ImageFor::new(Uuid::nil()).title("A title");
        assert_eq!(
            image.layout_bounds,
            PosterLayoutBounds::ReserveEffectsAndText
        );

        let image = ImageFor::new(Uuid::nil()).tight_bounds().meta("2024");
        assert_eq!(image.layout_bounds, PosterLayoutBounds::ReserveText);
    }

    #[test]
    fn shader_text_zone_height_scales_with_display_height() {
        assert!(
            (shader_text_zone_height_for_display(300.0) - 50.0).abs()
                < f32::EPSILON
        );
        assert!(
            (shader_text_zone_height_for_display(450.0) - 75.0).abs()
                < f32::EPSILON
        );
    }

    #[test]
    fn explicit_shader_text_zone_height_is_clamped_to_non_negative() {
        let image = ImageFor::new(Uuid::nil()).shader_text_zone_height(-8.0);

        assert_eq!(image.shader_text_zone_height, Some(0.0));
    }

    #[test]
    fn loading_placeholders_share_one_image_id() {
        let build = |hash: u64| {
            loading_placeholder_poster(
                AnimatedPosterBounds::new(120.0, 180.0),
                None,
                None,
                hash,
                None,
                PosterFace::Front,
                None,
                Default::default(),
                PosterLayoutBounds::ReserveEffectsAndText,
                30.0,
                Some("Title"),
                None,
                None,
                None,
                None,
            )
        };
        // Two view rebuilds (and two different posters) draw the same image
        // id, so neither re-uploads nor evicts the placeholder.
        let first = build(1);
        let second = build(1);
        let other = build(2);
        assert_eq!(first.handle().id(), second.handle().id());
        assert_eq!(first.handle().id(), other.handle().id());
        assert_eq!(first.handle().id(), loading_placeholder_handle().id());
    }

    #[test]
    fn planner_check_is_claimed_once_while_scheduled() {
        // Unique hash so parallel tests cannot interfere.
        let hash = 0xD15C_0C4E_C4ED_0001;
        assert!(claim_planner_check(hash));
        assert!(!claim_planner_check(hash));
        release_planner_check(hash);
        assert!(claim_planner_check(hash));
        release_planner_check(hash);
    }

    #[test]
    fn item_identity_participates_in_widget_identity() {
        let media_id = Uuid::from_u128(1);
        let image_id = Uuid::from_u128(2);
        let base = ImageFor::new(media_id).iid(Some(image_id));
        let first = base.clone().item_identity("rail-a:item-1");
        let second = base.item_identity("rail-a:item-2");

        assert_ne!(instance_hash_for(&first), instance_hash_for(&second));
        assert_eq!(
            first.instance().item_identity.as_deref(),
            Some("rail-a:item-1")
        );
    }
}

// Note: From implementations for MediaID types are handled in api_types module

// Thread-local cache for the image service to avoid repeated lookups
thread_local! {
    static CACHED_IMAGE_SERVICE: std::cell::RefCell<Option<Arc<UnifiedImageService>>> = const { std::cell::RefCell::new(None) };
}

fn service_for_image() -> Option<Arc<UnifiedImageService>> {
    // The TV keeps the render thread across server changes. Each new
    // session owns a separate loader and must release the previous cache.
    if crate::WEBOS {
        return service_registry::get_image_service();
    }
    CACHED_IMAGE_SERVICE.with(|cache| {
        let mut cached = cache.borrow_mut();
        if cached.is_none() {
            *cached = service_registry::get_image_service();
        }
        cached.clone()
    })
}

// Track which requests have already emitted a planner coverage warning to avoid spamming logs
static PLANNER_WARNED: LazyLock<Mutex<HashSet<u64>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Request hashes whose delayed planner-coverage checker is currently asleep.
///
/// Every view rebuild of an uncovered `skip_request` poster used to spawn its
/// own sleeping OS thread, each checking coverage 300 ms after its rebuild.
/// Checks are now coalesced to the first rebuild's window: while a checker
/// for a hash is asleep, further rebuilds claim nothing and spawn nothing,
/// and the first rebuild after it released its claim re-arms the check.
///
/// Trade-off: coverage lost after the scheduled checker woke but before a
/// later rebuild's 300 ms window ended is only reported if another rebuild
/// follows the release, and a claim refused at the
/// `PLANNER_CHECK_SCHEDULED_MAX` cap skips that rebuild's check. Either can
/// suppress a diagnostic warning the per-rebuild checkers would have logged;
/// no request, load or pixel depends on it. `PLANNER_WARNED` keeps its
/// warn-once semantics and is never pre-filled.
static PLANNER_CHECK_SCHEDULED: LazyLock<Mutex<HashSet<u64>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Upper bound on concurrently scheduled checkers (far above any visible grid).
const PLANNER_CHECK_SCHEDULED_MAX: usize = 1024;

/// Claim the delayed coverage check for `hash`: true when the caller should
/// spawn the checker, false while one for the same hash is still scheduled
/// (or the bounded set is full).
fn claim_planner_check(hash: u64) -> bool {
    let Ok(mut scheduled) = PLANNER_CHECK_SCHEDULED.lock() else {
        return false;
    };
    scheduled.len() < PLANNER_CHECK_SCHEDULED_MAX && scheduled.insert(hash)
}

/// Release a claim taken by [`claim_planner_check`] once its checker ran.
fn release_planner_check(hash: u64) {
    if let Ok(mut scheduled) = PLANNER_CHECK_SCHEDULED.lock() {
        scheduled.remove(&hash);
    }
}

/// True once `hash` has warned; a later checker could never log again.
fn planner_already_warned(hash: u64) -> bool {
    PLANNER_WARNED
        .lock()
        .map(|set| set.contains(&hash))
        .unwrap_or(false)
}

/// One process-wide 1x1 transparent handle shared by every loading placeholder.
///
/// The poster shader renders `PlaceholderSunken` from the theme-colored
/// backface, and every placeholder used identical pixel data anyway, so one
/// shared handle draws the same pixels. A fresh `Handle::from_rgba` per view
/// rebuild minted a new image id each time: an atlas upload counted by the
/// upload budget, a raster-cache insert, and a full trim dropping the previous
/// rebuild's copies. Sharing one id keeps a single resident atlas entry.
static LOADING_PLACEHOLDER: LazyLock<Handle> =
    LazyLock::new(|| Handle::from_rgba(1, 1, vec![0, 0, 0, 0]));

/// What stands in for a cover that a title does not have. All of them share one
/// texture, until the app gets other colors. The poster shader still handles
/// progress, hover, Play and the flip menu.
fn missing_cover() -> Handle {
    static LAST: Mutex<Option<(Vec<u8>, Handle)>> = Mutex::new(None);
    let bottom = mix(tone::panel(), tone::raised(), 0.5);
    let pixels = [tone::seam(), bottom].map(Color::into_rgba8).concat();
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((drawn, handle)) = &*last
        && *drawn == pixels
    {
        return handle.clone();
    }
    let handle = Handle::from_rgba(1, 2, pixels.clone());
    *last = Some((pixels, handle.clone()));
    handle
}

fn loading_placeholder_handle() -> Handle {
    LOADING_PLACEHOLDER.clone()
}

impl<'a> From<ImageFor> for Element<'a, UiMessage> {
    fn from(mut image: ImageFor) -> Self {
        // Get fixed dimensions for layout
        let width = match image.width {
            Length::Fixed(w) => w,
            _ => 200.0, // Default fallback
        };
        let height = match image.height {
            Length::Fixed(h) => h,
            _ => 300.0, // Default fallback
        };

        // Create animated bounds for proper sizing
        // Use config-aware bounds if an explicit AnimationConfig was set via with_animation_config
        let bounds = if let Some(config) = image.animation_config {
            AnimatedPosterBounds::new_with_config(width, height, &config)
        } else {
            AnimatedPosterBounds::new(width, height)
        };
        let text_zone_height = if image.layout_bounds.reserves_text_zone() {
            image
                .shader_text_zone_height
                .unwrap_or_else(|| shader_text_zone_height_for_display(height))
        } else {
            0.0
        };

        let request = image.iid.map(|iid| {
            ImageRequest::new(iid, image.request_size)
                .with_priority(image.priority)
        });

        // Calculate instance hash for cache invalidation and widget identity.
        // Includes carousel_key and item identity so duplicate media/images in
        // the same detail rail get unique primitive IDs for correct batching.
        let instance_hash = instance_hash_for(&image);

        // Fast path: Check if we have cached data and it's still valid
        if let Some(cached) = &image.cached_data
            && cached.instance_hash == instance_hash
        {
            // Profile cache reuse (fast path)
            #[cfg(any(
                feature = "profile-with-puffin",
                feature = "profile-with-tracy",
                feature = "profile-with-tracing"
            ))]
            profiling::scope!("UI::Poster::CacheReuse::FastPath");

            // Reuse cached data without service lookup or DashMap access
            return create_shader_from_cached(
                cached.handle.clone(),
                instance_hash,
                cached.loaded_at,
                image.animation,
                &image,
                bounds,
                text_zone_height,
            );
        }

        let image_service = service_for_image();

        // Check if we have access to the image service
        if let Some(image_service) = image_service {
            let Some(request) = request.clone() else {
                // No iid available; render placeholder only.
                return create_loading_placeholder(
                    bounds,
                    image.radius,
                    image.theme_color,
                    instance_hash,
                    image.menu_target(),
                    image.visible_face(),
                    image.rotation_y,
                    image.menu,
                    image.layout_bounds,
                    text_zone_height,
                    image.title.as_deref(),
                    image.meta.as_deref(),
                    image.on_play.clone(),
                    image.on_click.clone(),
                    image.progress,
                );
            };

            // Check the cache first
            match image_service.take_loaded_entry(&request) {
                Some((handle, loaded_at, hint)) => {
                    #[cfg(any(
                        feature = "profile-with-puffin",
                        feature = "profile-with-tracy",
                        feature = "profile-with-tracing"
                    ))]
                    profiling::scope!("image_for::CacheHit");

                    image.cached_data = Some(CachedImageData {
                        handle: handle.clone(),
                        loaded_at,
                        instance_hash,
                    });

                    let animation_behavior = image.display_animation(hint);

                    let mut shader: Poster = apply_layout_bounds(
                        poster(handle, Some(instance_hash))
                            .radius(image.radius),
                        bounds,
                        image.layout_bounds,
                        text_zone_height,
                    )
                    .is_hovered(image.is_hovered)
                    .hover_scale_enabled(image.hover_scale_enabled)
                    .face(image.visible_face())
                    .menu_appearance(image.menu);

                    if let Some(instance_key) = image.menu_target() {
                        shader = shader.menu_target(instance_key);
                    }
                    if let Some(color) = image.theme_color {
                        shader = shader.theme_color(color);
                    }

                    if let Some(play_msg) = image.on_play.clone() {
                        shader = shader.on_play(play_msg);
                    }

                    if let Some(click_msg) = image.on_click.clone() {
                        shader = shader.on_click(click_msg);
                    }

                    if let Some(rot) = image.rotation_y {
                        shader = shader.rotation_y(rot);
                    }

                    // Add a tiny random jitter to animation selection so rows don't animate in lockstep.
                    // We intentionally do NOT set an explicit load_time on the shader here; the
                    // batched renderer will start the animation when the texture is actually in the atlas.
                    let selected_animation = match loaded_at {
                        Some(load_time) => {
                            let jitter_ms: u64 = (random::<u8>() as u64) % 21; // 0-20ms
                            let jittered = load_time
                                + std::time::Duration::from_millis(jitter_ms);
                            animation_behavior.select(Some(jittered))
                        }
                        // If we lack a timestamp, use the repeat animation (configured fade)
                        None => animation_behavior.select(None),
                    };

                    shader = shader.with_animation(selected_animation);

                    // Set progress indicator if provided
                    if let Some(progress) = image.progress {
                        shader = shader.progress(progress);
                        shader = shader.progress_color(accent());
                    }

                    // Set title/meta text for shader rendering
                    if let Some(title) = &image.title {
                        shader = shader.title(title.clone());
                    }
                    if let Some(meta) = &image.meta {
                        shader = shader.meta(meta.clone());
                    }

                    shader.into()
                }
                _ => {
                    // Profile image request for loading
                    #[cfg(any(
                        feature = "profile-with-puffin",
                        feature = "profile-with-tracy",
                        feature = "profile-with-tracing"
                    ))]
                    profiling::scope!("image_for::CacheMiss");

                    if image.request_mode == RequestMode::BrowsePoster {
                        image_service.request_browse_poster(request.clone());
                    } else if image.request_mode == RequestMode::Normal {
                        image_service.request_image(request.clone());
                    } else {
                        // Hardening: warn if no planner snapshot appears to cover this request shortly
                        // We check again after a short delay to reduce false positives during transitions
                        let maybe_handle =
                            service_registry::get_image_service();
                        if let Some(svc) = maybe_handle {
                            // Only schedule if not already loaded/loading/queued,
                            // not already warned (it could never log again) and
                            // no checker for this hash is still asleep.
                            if !svc.is_loaded(&request)
                                && !svc.is_loading(&request)
                                && !svc.is_queued(&request)
                                && !planner_already_warned(instance_hash)
                                && claim_planner_check(instance_hash)
                            {
                                let req = request.clone();
                                let req_hash = instance_hash;
                                // schedule delayed check
                                std::thread::spawn(move || {
                                    std::thread::sleep(
                                        std::time::Duration::from_millis(300),
                                    );
                                    if let Some(svc) =
                                        service_registry::get_image_service()
                                        && !svc.is_loaded(&req)
                                        && !svc.is_loading(&req)
                                        && !svc.is_queued(&req)
                                    {
                                        // Deduplicate warnings per request
                                        if let Ok(mut set) =
                                            PLANNER_WARNED.lock()
                                            && set.insert(req_hash)
                                        {
                                            log::warn!(
                                                "ImageFor(skip_request=true): no planner snapshot detected for iid={:?} size={:?}. Did the view emit DemandSnapshot?",
                                                req.iid,
                                                req.size
                                            );
                                        }
                                    }
                                    release_planner_check(req_hash);
                                });
                            }
                        }
                    }

                    create_loading_placeholder(
                        bounds,
                        image.radius,
                        image.theme_color,
                        instance_hash,
                        image.menu_target(),
                        image.visible_face(),
                        image.rotation_y,
                        image.menu,
                        image.layout_bounds,
                        text_zone_height,
                        image.title.as_deref(),
                        image.meta.as_deref(),
                        image.on_play.clone(),
                        image.on_click.clone(),
                        image.progress,
                    )
                }
            }
        } else {
            // Service not initialized, show loading state
            create_loading_placeholder(
                bounds,
                image.radius,
                image.theme_color,
                instance_hash,
                image.menu_target(),
                image.visible_face(),
                image.rotation_y,
                image.menu,
                image.layout_bounds,
                text_zone_height,
                image.title.as_deref(),
                image.meta.as_deref(),
                image.on_play.clone(),
                image.on_click.clone(),
                image.progress,
            )
        }
    }
}

fn apply_layout_bounds(
    poster: Poster,
    bounds: AnimatedPosterBounds,
    layout_bounds: PosterLayoutBounds,
    text_zone_height: f32,
) -> Poster {
    match layout_bounds {
        PosterLayoutBounds::Tight => poster.with_tight_bounds(bounds),
        PosterLayoutBounds::ReserveEffects => {
            poster.with_animated_bounds(bounds)
        }
        PosterLayoutBounds::ReserveText => {
            poster.with_text_bounds(bounds, text_zone_height)
        }
        PosterLayoutBounds::ReserveEffectsAndText => {
            poster.with_animated_text_bounds(bounds, text_zone_height)
        }
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
fn create_shader_from_cached<'a>(
    handle: Handle,
    instance_hash: u64,
    loaded_at: Option<std::time::Instant>,
    animation: AnimationBehavior,
    image: &ImageFor,
    bounds: AnimatedPosterBounds,
    text_zone_height: f32,
) -> Element<'a, UiMessage> {
    // Check if we should skip atlas upload for VeryFast scrolling
    let mut shader = apply_layout_bounds(
        poster(handle, Some(instance_hash)).radius(image.radius),
        bounds,
        image.layout_bounds,
        text_zone_height,
    )
    .is_hovered(image.is_hovered)
    .hover_scale_enabled(image.hover_scale_enabled)
    .face(image.visible_face())
    .menu_appearance(image.menu);

    if let Some(instance_key) = image.menu_target() {
        shader = shader.menu_target(instance_key);
    }

    // Set theme color if provided
    if let Some(color) = image.theme_color {
        shader = shader.theme_color(color);
    }

    // Set up button callbacks
    if let Some(play_msg) = image.on_play.clone() {
        shader = shader.on_play(play_msg);
    }
    if let Some(click_msg) = image.on_click.clone() {
        shader = shader.on_click(click_msg);
    }
    if let Some(rot) = image.rotation_y {
        shader = shader.rotation_y(rot);
    }

    // Apply load-time aware animation selection, but defer actual animation start
    // to the batched renderer (GPU upload time).
    let selected_animation = match loaded_at {
        Some(load_time) => {
            let jitter_ms: u64 = (random::<u8>() as u64) % 21; // 0-20ms
            let jittered =
                load_time + std::time::Duration::from_millis(jitter_ms);
            animation.select(Some(jittered))
        }
        // If we lack a timestamp, use the repeat animation (configured fade)
        None => animation.select(None),
    };

    shader = shader.with_animation(selected_animation);

    // Set progress indicator if provided
    if let Some(progress) = image.progress {
        shader = shader.progress(progress);
        shader = shader.progress_color(accent());
    }

    // Set title/meta text for shader rendering
    if let Some(title) = &image.title {
        shader = shader.title(title.clone());
    }
    if let Some(meta) = &image.meta {
        shader = shader.meta(meta.clone());
    }

    shader.into()
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
fn create_loading_placeholder<'a>(
    bounds: AnimatedPosterBounds,
    radius: Option<f32>,
    theme_color: Option<Color>,
    instance_hash: u64,
    instance_key: Option<PosterInstanceKey>,
    face: PosterFace,
    rotation_override: Option<f32>,
    menu: MenuAppearance,
    layout_bounds: PosterLayoutBounds,
    text_zone_height: f32,
    title: Option<&str>,
    meta: Option<&str>,
    on_play: Option<UiMessage>,
    on_click: Option<UiMessage>,
    progress: Option<f32>,
) -> Element<'a, UiMessage> {
    loading_placeholder_poster(
        bounds,
        radius,
        theme_color,
        instance_hash,
        instance_key,
        face,
        rotation_override,
        menu,
        layout_bounds,
        text_zone_height,
        title,
        meta,
        on_play,
        on_click,
        progress,
    )
    .into()
}

/// Builds the loading placeholder poster; split out so tests can inspect the
/// handle the view actually draws.
#[allow(clippy::too_many_arguments)]
fn loading_placeholder_poster(
    bounds: AnimatedPosterBounds,
    radius: Option<f32>,
    theme_color: Option<Color>,
    instance_hash: u64,
    instance_key: Option<PosterInstanceKey>,
    face: PosterFace,
    rotation_override: Option<f32>,
    menu: MenuAppearance,
    layout_bounds: PosterLayoutBounds,
    text_zone_height: f32,
    title: Option<&str>,
    meta: Option<&str>,
    on_play: Option<UiMessage>,
    on_click: Option<UiMessage>,
    progress: Option<f32>,
) -> Poster {
    // Shared 1x1 transparent handle; the shader renders the theme color on the
    // backface. See `LOADING_PLACEHOLDER` for why it must not be re-created.
    let placeholder_handle = loading_placeholder_handle();

    // Use theme color or default
    let color =
        theme_color.unwrap_or_else(|| Color::from_rgb(0.15, 0.15, 0.15));

    //log::debug!("Creating placeholder shader with color: {:?}", color);

    // Create shader widget in initial sunken state
    // The PlaceholderSunken animation type will show backface with theme color
    // and apply sunken depth effect
    // Use the request hash so the placeholder shares identity with the texture once it loads.
    let mut poster = apply_layout_bounds(
        poster(placeholder_handle, Some(instance_hash)).radius(radius),
        bounds,
        layout_bounds,
        text_zone_height,
    )
    .theme_color(color)
    .with_animation(PosterAnimationType::PlaceholderSunken)
    .is_hovered(false) // Placeholders are never hovered
    .face(face)
    .menu_appearance(menu);

    if let Some(instance_key) = instance_key {
        poster = poster.menu_target(instance_key);
    }
    if let Some(rot) = rotation_override {
        poster = poster.rotation_y(rot);
    }
    if let Some(title) = title {
        poster = poster.title(title.to_string());
    }
    if let Some(meta) = meta {
        poster = poster.meta(meta.to_string());
    }

    if let Some(message) = on_play {
        poster = poster.on_play(message);
    }
    if let Some(message) = on_click {
        poster = poster.on_click(message);
    }
    if let Some(progress) = progress {
        poster = poster.progress(progress).progress_color(accent());
    }
    poster
}

/// Extension trait for creating image widgets from media references
pub trait ImageForExt {
    fn image_for(&self) -> ImageFor;
}

impl ImageForExt for MovieReference {
    fn image_for(&self) -> ImageFor {
        // Temporary diagnostics: register a human-readable title for media_id
        crate::infra::image_log::register_media_title(
            self.id.to_uuid(),
            self.title.as_ref(),
        );
        image_for(self.id.to_uuid())
            .iid(self.details.primary_poster_iid)
            .skip_request(self.details.primary_poster_iid.is_none())
            .placeholder(Icon::Film)
    }
}

impl ImageForExt for Series {
    fn image_for(&self) -> ImageFor {
        // Temporary diagnostics: register a human-readable title for media_id
        register_media_title(self.id.to_uuid(), self.title.as_ref());
        image_for(self.id.to_uuid())
            .iid(self.details.primary_poster_iid)
            .skip_request(self.details.primary_poster_iid.is_none())
            .placeholder(Icon::Tv)
    }
}

impl ImageForExt for SeasonReference {
    fn image_for(&self) -> ImageFor {
        // Temporary diagnostics: register a simple season label
        crate::infra::image_log::register_media_title(
            self.id.to_uuid(),
            &format!("Season {}", self.season_number.value()),
        );
        image_for(self.id.to_uuid())
            .iid(self.details.primary_poster_iid)
            .skip_request(self.details.primary_poster_iid.is_none())
            .placeholder(Icon::Tv)
    }
}

impl ImageForExt for EpisodeReference {
    fn image_for(&self) -> ImageFor {
        // Optional: register episode label (not typically used for posters)
        crate::infra::image_log::register_media_title(
            self.id.to_uuid(),
            &format!(
                "S{}E{}",
                self.season_number.value(),
                self.episode_number.value()
            ),
        );
        let (width, height) = ImageSize::thumbnail()
            .dimensions()
            .expect("default thumbnail dimensions");
        image_for(self.id.to_uuid())
            .iid(self.details.primary_still_iid)
            .skip_request(self.details.primary_still_iid.is_none())
            .request_size(ImageSize::thumbnail())
            .display_size(width as f32, height as f32)
            .placeholder(Icon::FileImage)
    }
}
