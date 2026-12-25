//! Opt-in design data reload around the actual production Iced views.
//!
//! Fixtures are service-isolated, deterministic starting points. They do not
//! claim to implement the proposed end-to-end discovery or authoring journey.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use ferrex_design::{
    DesignBundle, Platform, PublishedDesign, ResolvedDesignBundle,
};
use iced::widget::{button, column, container, pick_list, row, stack, text};
use iced::{Element, Length, Subscription, Task, Theme, window};

use crate::infra::design_preview::{
    DesignPreviewMessage as Message, DesignPreviewState,
    DesignPublicationIdentity,
};
use crate::infra::design_tokens::surfaces::{SURFACE_COLORS, SURFACE_RADII};
use crate::{
    app::{AppConfig, presets::PlayerScenario},
    common::messages::DomainMessage,
    domains::ui::{window_ui::WindowUiMessage, windows::WindowKind},
    state::State,
};

pub const HELP: &str = "Native design preview: --design-bundle <source.json|resolved.json|published-directory> [--design-scenario <preset>] [--design-viewport <WxH>] [--design-capture-dir <directory>] [--design-auto-capture] [--design-session <capture-metadata.json>]. Session checkpoint import is only for DesktopAssistedCuration. Uses isolated fixture services, polls every 500ms, and keeps the last valid revision. Structural code and shader algorithms still require rebuilding.";

const DIMENSIONS: &[&str] = &[
    "font.size.display",
    "font.size.title_lg",
    "font.size.title",
    "font.size.subtitle",
    "font.size.body_lg",
    "font.size.body",
    "font.size.caption",
    "font.size.small",
    "font.size.micro",
    "space.xs",
    "space.sm",
    "space.md",
    "space.lg",
    "space.xl",
    "space.xxl",
    "poster.width",
    "poster.height",
    "poster.gap",
    "poster.corner_radius",
    "detail.page_padding_x",
    "detail.hero_gap",
    "detail.content_max_width",
];

fn supported(name: &str) -> bool {
    DIMENSIONS.contains(&name)
        || matches!(
            name,
            "color.accent"
                | "motion.poster.hover_scale"
                | "motion.poster.hover_ms"
        )
}

fn desktop_surface_supported(name: &str, platform: Platform) -> bool {
    platform == Platform::Desktop
        && (SURFACE_COLORS.contains(&name) || SURFACE_RADII.contains(&name))
}

#[derive(Debug, Clone)]
pub struct DesignPreviewConfig {
    pub bundle: PathBuf,
    pub scenario: PlayerScenario,
    pub viewport: iced::Size,
    pub capture_dir: PathBuf,
    pub auto_capture: bool,
    pub session_checkpoint: Option<PathBuf>,
}

impl DesignPreviewConfig {
    pub fn parse(
        args: impl IntoIterator<Item = String>,
    ) -> Result<Option<Self>, String> {
        let mut args = args.into_iter();
        let mut bundle = None;
        let mut scenario = PlayerScenario::DesktopLibraryHome;
        let mut viewport = iced::Size::new(1280.0, 720.0);
        let mut capture_dir = PathBuf::from("artifacts/design-preview");
        let mut requested = false;
        let mut auto_capture = false;
        let mut session_checkpoint = None;
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("{arg} requires a value. {HELP}"))
            };
            match arg.as_str() {
                "--design-session" => {
                    requested = true;
                    session_checkpoint = Some(PathBuf::from(value()?));
                }
                "--design-auto-capture" => {
                    requested = true;
                    auto_capture = true;
                }
                "--design-bundle" => {
                    requested = true;
                    bundle = Some(PathBuf::from(value()?));
                }
                "--design-scenario" => {
                    requested = true;
                    let name = value()?;
                    scenario = PlayerScenario::parse(&name).ok_or_else(|| format!("Unknown design scenario {name}; use `ferrex-player screenshot list`."))?;
                }
                "--design-viewport" => {
                    requested = true;
                    viewport = parse_viewport(&value()?)?;
                }
                "--design-capture-dir" => {
                    requested = true;
                    capture_dir = PathBuf::from(value()?);
                }
                other if other.starts_with("--design-") => {
                    return Err(format!(
                        "Unknown design option {other}. {HELP}"
                    ));
                }
                _ => {}
            }
        }
        if !requested {
            return Ok(None);
        }
        if session_checkpoint.is_some()
            && scenario != PlayerScenario::DesktopAssistedCuration
        {
            return Err("--design-session requires --design-scenario DesktopAssistedCuration.".into());
        }
        if let Some(path) = &session_checkpoint {
            crate::curation_preview::load_checkpoint(path)?;
        }
        Ok(Some(Self {
            bundle: bundle.ok_or_else(|| {
                format!("--design-bundle is required. {HELP}")
            })?,
            scenario,
            viewport,
            capture_dir,
            auto_capture,
            session_checkpoint,
        }))
    }
}

fn parse_viewport(value: &str) -> Result<iced::Size, String> {
    let invalid = || {
        "Design viewport must be WIDTHxHEIGHT, each between 320 and 7680 logical pixels.".to_string()
    };
    let (width, height) = value.split_once('x').ok_or_else(invalid)?;
    let width: u32 = width.parse().map_err(|_| invalid())?;
    let height: u32 = height.parse().map_err(|_| invalid())?;
    if !(320..=7680).contains(&width) || !(320..=7680).contains(&height) {
        return Err(invalid());
    }
    Ok(iced::Size::new(width as f32, height as f32))
}

fn platform(state: &State) -> Platform {
    if state.interface_mode.is_tenfoot() {
        Platform::DesktopTenfoot
    } else {
        Platform::Desktop
    }
}

/// Load a complete publication or a standalone source/resolved bundle.
pub fn load_bundle(
    path: &Path,
    platform: Platform,
) -> Result<ResolvedDesignBundle, String> {
    load_design(path, platform).map(|design| design.bundle)
}

struct LoadedDesign {
    bundle: ResolvedDesignBundle,
    publication_identity: Option<DesignPublicationIdentity>,
}

fn load_design(
    path: &Path,
    platform: Platform,
) -> Result<LoadedDesign, String> {
    let mut publication_identity = None;
    let bundle = if path.is_dir() {
        let published =
            PublishedDesign::load(path, platform).map_err(|e| e.to_string())?;
        publication_identity =
            Some(DesignPublicationIdentity::from_published(&published)?);
        published.bundle
    } else {
        let metadata = std::fs::metadata(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if metadata.len() > 1024 * 1024 {
            return Err("Design bundle exceeds the 1 MiB preview limit.".into());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if value.get("tokens").is_some() {
            let source: DesignBundle =
                serde_json::from_value(value).map_err(|e| e.to_string())?;
            source.validate().map_err(|e| e.to_string())?;
            source.resolve(platform).map_err(|e| e.to_string())?
        } else {
            let resolved: ResolvedDesignBundle =
                serde_json::from_value(value).map_err(|e| e.to_string())?;
            resolved.validate().map_err(|e| e.to_string())?;
            resolved
        }
    };
    if bundle.platform != platform {
        return Err(format!(
            "Expected {} bundle, received {}.",
            platform.as_str(),
            bundle.platform.as_str()
        ));
    }
    validate_native_ranges(&bundle)?;
    Ok(LoadedDesign {
        bundle,
        publication_identity,
    })
}

fn validate_native_ranges(bundle: &ResolvedDesignBundle) -> Result<(), String> {
    if bundle
        .color("color.accent")
        .is_some_and(|rgba| rgba[3] != 1.0)
    {
        return Err("color.accent must be opaque: the current desktop accent storage is RGB-only.".into());
    }
    for name in DIMENSIONS
        .iter()
        .copied()
        .chain(SURFACE_RADII.iter().copied())
        .chain(SURFACE_COLORS.iter().copied())
        .chain(["motion.poster.hover_scale", "motion.poster.hover_ms"])
    {
        let found = [
            bundle.colors.contains_key(name),
            bundle.dimensions.contains_key(name),
            bundle.numbers.contains_key(name),
            bundle.durations_ms.contains_key(name),
            bundle.font_families.contains_key(name),
        ];
        let expected = match name {
            name if SURFACE_COLORS.contains(&name) => 0,
            "motion.poster.hover_scale" => 2,
            "motion.poster.hover_ms" => 3,
            _ => 1,
        };
        if found.iter().any(|v| *v)
            && (found.iter().filter(|v| **v).count() != 1 || !found[expected])
        {
            return Err(format!("{name} has the wrong native token type."));
        }
    }
    for (key, min, max) in [
        ("poster.width", 48.0, 600.0),
        ("poster.height", 72.0, 900.0),
        ("poster.gap", 0.0, 128.0),
        ("poster.corner_radius", 0.0, 48.0),
        ("radius.card", 0.0, 48.0),
        ("radius.control", 0.0, 48.0),
        ("detail.page_padding_x", 0.0, 240.0),
        ("detail.hero_gap", 0.0, 160.0),
        ("detail.content_max_width", 320.0, 4096.0),
    ] {
        if let Some(value) = bundle.dimension(key)
            && !(min..=max).contains(&value)
        {
            return Err(format!(
                "{key} must be in {min}..={max} logical units."
            ));
        }
    }
    for (key, value) in &bundle.dimensions {
        if key.starts_with("font.size.") && !(8.0..=96.0).contains(value) {
            return Err(format!("{key} must be in 8..=96 logical units."));
        }
        if key.starts_with("space.") && !(0.0..=256.0).contains(value) {
            return Err(format!("{key} must be in 0..=256 logical units."));
        }
    }
    // Geometry padding is sized for the production hover envelope.
    if let Some(value) = bundle.number("motion.poster.hover_scale")
        && !(1.0..=1.08).contains(&value)
    {
        return Err("motion.poster.hover_scale must be in 1..=1.08 for the current poster clipping envelope.".into());
    }
    if let Some(value) = bundle.duration_ms("motion.poster.hover_ms")
        && !(1.0..=2000.0).contains(&value)
    {
        return Err("motion.poster.hover_ms must be in 1..=2000 ms.".into());
    }
    Ok(())
}

pub(crate) fn boot(
    config: &AppConfig,
    preview: &DesignPreviewConfig,
) -> (State, Task<DomainMessage>) {
    let mut fixture_config = config.clone().with_test_stubs(true);
    fixture_config.server_url = Arc::from("http://127.0.0.1:9");
    boot_from_preset(preview.scenario.build_with_task(&fixture_config), preview)
}

pub(crate) fn boot_from_preset(
    (mut state, task): (State, Task<DomainMessage>),
    preview: &DesignPreviewConfig,
) -> (State, Task<DomainMessage>) {
    state.window_size = preview.viewport;
    state.design_preview = Some(DesignPreviewState {
        path: preview.bundle.clone(),
        capture_dir: preview.capture_dir.clone(),
        scenario: preview.scenario.to_string(),
        generation: 1,
        bundle: None,
        publication_identity: None,
        error: None,
        notice: None,
        capture_pending: false,
        capture_sequence: 0,
        auto_capture: preview.auto_capture,
        auto_capture_due: None,
        applied_at_unix_ms: None,
        atmosphere: (preview.scenario
            == PlayerScenario::DesktopAtmosphereLibrary)
            .then(crate::app::presets::atmosphere::session),
        continuation: (preview.scenario
            == PlayerScenario::DesktopCollectionContinuation)
            .then(crate::app::presets::collection_continuation::session),
        pair: matches!(
            preview.scenario,
            PlayerScenario::DesktopPairDiscovery
                | PlayerScenario::DesktopPairComparison
        )
        .then(crate::app::presets::pair::session),
        curation: if preview.scenario == PlayerScenario::DesktopAssistedCuration
        {
            Some(crate::infra::design_preview::curation::Session::new(
                crate::app::presets::curation_catalog(),
            ))
        } else {
            None
        },
    });
    reload(&mut state, true);
    if let Some(path) = &preview.session_checkpoint {
        match crate::curation_preview::load_checkpoint(path) {
            Ok(session) => {
                let away = session.route
                    == crate::infra::design_preview::curation::Route::Away;
                let inspect = match session.route {
                    crate::infra::design_preview::curation::Route::Detail(
                        id,
                    ) => Some(id),
                    _ => None,
                };
                state.design_preview.as_mut().unwrap().curation = Some(session);
                if let Some(id) = inspect {
                    let _ = crate::domains::ui::update_handlers::handle_view_movie_details(&mut state, id);
                }
                if away {
                    state.domains.ui.state.view =
                        crate::domains::ui::types::ViewState::Library;
                    state.domains.ui.state.scope =
                        crate::domains::ui::shell_ui::Scope::Home;
                    state
                        .tab_manager
                        .set_active_tab(crate::domains::ui::tabs::TabId::Home);
                }
            }
            Err(error) => {
                state.design_preview.as_mut().unwrap().error =
                    Some(format!("Session checkpoint rejected: {error}"))
            }
        }
    }
    let pair_task = if preview.scenario == PlayerScenario::DesktopPairComparison
    {
        crate::pair_preview::update(
            &mut state,
            crate::infra::design_preview::pair::Action::Begin,
        )
    } else {
        Task::none()
    };
    (state, Task::batch([fence(task, 1), pair_task]))
}

fn apply(state: &mut State) {
    let Some(bundle) =
        state.design_preview.as_ref().and_then(|p| p.bundle.clone())
    else {
        return;
    };
    crate::infra::design_preview::set_active(true);
    if let Some([r, g, b, a]) = bundle.color("color.accent") {
        crate::infra::theme::set_accent(iced::Color::from_rgba(r, g, b, a));
    } else {
        crate::infra::theme::reset_accent();
    }
    let hover = bundle
        .number("motion.poster.hover_scale")
        .unwrap_or(crate::infra::constants::layout::animation::HOVER_SCALE);
    crate::infra::shader_widgets::poster::set_hover_scale(hover);
    let hover_ms = bundle
        .duration_ms("motion.poster.hover_ms")
        .map(|v| v.round() as u64)
        .unwrap_or(
            crate::infra::constants::layout::animation::HOVER_TRANSITION_MS,
        );
    crate::infra::shader_widgets::poster::set_hover_transition_ms(hover_ms);
    crate::domains::settings::update::refresh_scaled_runtime(state);
}

fn reload(state: &mut State, explicit: bool) {
    let Some(preview) = state.design_preview.as_ref() else {
        return;
    };
    if preview.capture_pending {
        return;
    }
    let result = load_design(&preview.path, platform(state));
    let preview = state.design_preview.as_mut().unwrap();
    match result {
        Ok(LoadedDesign {
            bundle,
            publication_identity,
        }) => {
            if preview.bundle.as_deref() == Some(&bundle)
                && preview.publication_identity == publication_identity
            {
                preview.error = None;
                if explicit {
                    preview.notice = Some(
                        "Revision unchanged; design publication validated."
                            .into(),
                    );
                }
                return;
            }
            if preview.bundle.as_ref().is_some_and(|old| {
                old.revision == bundle.revision
                    && old.platform == bundle.platform
            }) {
                preview.error = Some("Revision changed in place. Publish a new revision; retaining the last valid bundle.".into());
                return;
            }
            preview.notice = Some(format!("Applied {}", bundle.revision));
            let applied = chrono::Utc::now().timestamp_millis();
            log::info!(
                "design-preview applied revision={} platform={} at_unix_ms={applied}",
                bundle.revision,
                bundle.platform.as_str()
            );
            preview.applied_at_unix_ms = Some(applied);
            preview.auto_capture_due = preview.auto_capture.then(|| {
                std::time::Instant::now() + Duration::from_millis(250)
            });
            preview.bundle = Some(Arc::new(bundle));
            preview.publication_identity = publication_identity;
            preview.error = None;
            apply(state);
        }
        Err(error) => {
            preview.error = Some(format!(
                "{error} Retaining last valid design (or compiled defaults)."
            ));
        }
    }
}

pub(crate) fn fence(
    task: Task<DomainMessage>,
    generation: u64,
) -> Task<DomainMessage> {
    task.map(move |message| {
        DomainMessage::DesignPreview(Message::Routed {
            generation,
            message: Box::new(message),
        })
    })
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    if state.design_preview.is_none() {
        return Task::none();
    }
    match message {
        Message::Atmosphere(action) => {
            return crate::atmosphere_preview::update(state, action);
        }
        Message::CollectionContinuation(action) => {
            return crate::collection_continuation_preview::update(
                state, action,
            );
        }
        Message::Pair(action) => {
            return crate::pair_preview::update(state, action);
        }
        Message::Curation(action) => {
            return crate::curation_preview::update(state, action);
        }
        Message::Poll => {
            reload(state, false);
            if state
                .design_preview
                .as_ref()
                .unwrap()
                .auto_capture_due
                .is_some_and(|due| std::time::Instant::now() >= due)
            {
                state.design_preview.as_mut().unwrap().auto_capture_due = None;
                return update(state, Message::Capture);
            }
        }
        Message::Reload => reload(state, true),
        Message::Reset => {
            let scenario =
                state.design_preview.as_ref().unwrap().scenario.clone();
            return reset(state, &scenario);
        }
        Message::SelectScenario(scenario) => return reset(state, &scenario),
        Message::Routed {
            generation,
            message,
        } => {
            if state.design_preview.as_ref().unwrap().generation == generation {
                return crate::update::update(state, *message);
            }
        }
        Message::Capture => {
            let Some(window) = state.windows.get(WindowKind::Main) else {
                return Task::none();
            };
            let metadata = capture_metadata(state);
            let preview = state.design_preview.as_mut().unwrap();
            if preview.capture_pending {
                return Task::none();
            }
            preview.capture_pending = true;
            let generation = preview.generation;
            return window::screenshot(window).map(move |screenshot| {
                DomainMessage::DesignPreview(Message::Captured {
                    generation,
                    metadata: metadata.clone(),
                    screenshot,
                })
            });
        }
        Message::Captured {
            generation,
            metadata,
            screenshot,
        } => {
            let preview = state.design_preview.as_mut().unwrap();
            if preview.generation != generation {
                return Task::none();
            }
            preview.capture_pending = false;
            preview.capture_sequence += 1;
            let revision = preview.bundle.as_ref().map(|b| b.revision.clone());
            let directory = preview.capture_dir.clone();
            let sequence = preview.capture_sequence;
            let captured_at = chrono::Utc::now();
            // PNG encoding can take seconds at large desktop viewports. The
            // pixels and metadata are already frozen; release the UI/reload
            // lock and encode on the blocking pool.
            return Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        save_capture(
                            &directory,
                            sequence,
                            captured_at,
                            &metadata,
                            &screenshot,
                        )
                    })
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result)
                },
                move |result| {
                    DomainMessage::DesignPreview(Message::CaptureSaved {
                        generation,
                        revision: revision.clone(),
                        result,
                    })
                },
            );
        }
        Message::CaptureSaved {
            generation,
            revision,
            result,
        } => {
            let preview = state.design_preview.as_mut().unwrap();
            if preview.generation != generation
                || preview.bundle.as_ref().map(|b| b.revision.clone())
                    != revision
            {
                return Task::none();
            }
            match result {
                Ok(path) => {
                    log::info!("design-preview captured {}", path.display());
                    preview.notice =
                        Some(format!("Captured {}", path.display()))
                }
                Err(error) => {
                    preview.error = Some(format!("Capture failed: {error}"))
                }
            }
        }
    }
    Task::none()
}

fn reset(state: &mut State, name: &str) -> Task<DomainMessage> {
    let Some(scenario) = PlayerScenario::parse(name) else {
        return Task::none();
    };
    let mut preview = state.design_preview.as_ref().unwrap().clone();
    if preview.capture_pending {
        return Task::none();
    }
    preview.scenario = scenario.to_string();
    preview.atmosphere = (scenario == PlayerScenario::DesktopAtmosphereLibrary)
        .then(crate::app::presets::atmosphere::session);
    preview.continuation = (scenario
        == PlayerScenario::DesktopCollectionContinuation)
        .then(crate::app::presets::collection_continuation::session);
    preview.pair = matches!(
        scenario,
        PlayerScenario::DesktopPairDiscovery
            | PlayerScenario::DesktopPairComparison
    )
    .then(crate::app::presets::pair::session);
    preview.curation = if scenario == PlayerScenario::DesktopAssistedCuration {
        Some(crate::infra::design_preview::curation::Session::new(
            crate::app::presets::curation_catalog(),
        ))
    } else {
        None
    };
    preview.generation += 1;
    preview.notice = Some("Scenario reset; fixture services active.".into());
    let generation = preview.generation;
    let viewport = state.window_size;
    let scaling_context = state.domains.ui.state.scaling_context;
    let main = state.windows.get(WindowKind::Main);
    let search = state.windows.get(WindowKind::Search);
    let overlay = state.windows.get(WindowKind::PlayerOverlay);
    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    let compositor = state.domains.player.state.mpv_vulkan_compositor.clone();
    let config = AppConfig::new("http://127.0.0.1:9")
        .with_test_stubs(true)
        .with_tenfoot_mode(state.interface_mode.is_tenfoot());
    let (mut next, task) = scenario.build_with_task(&config);
    next.window_size = viewport;
    next.domains.ui.state.scaling_context = scaling_context;
    next.design_preview = Some(preview);
    if let Some(id) = main {
        next.windows.set(WindowKind::Main, id);
    }
    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    {
        next.domains.player.state.mpv_vulkan_compositor = compositor;
    }
    *state = next;
    reload(state, true);
    apply(state);
    let resize = crate::update::update(
        state,
        DomainMessage::Ui(WindowUiMessage::WindowResized(viewport).into()),
    );
    let pair_task = if scenario == PlayerScenario::DesktopPairComparison {
        crate::pair_preview::update(
            state,
            crate::infra::design_preview::pair::Action::Begin,
        )
    } else {
        Task::none()
    };
    Task::batch([
        fence(task, generation),
        pair_task,
        resize,
        search.map(window::close).unwrap_or_else(Task::none),
        overlay.map(window::close).unwrap_or_else(Task::none),
    ])
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    let generation = state.design_preview.as_ref().unwrap().generation;
    Subscription::batch([
        crate::domains::ui::messages::subscriptions::subscription_with_keyboard(
            state, state.design_preview.as_ref().unwrap().curation.is_none()
                && !crate::pair_preview::owns_keyboard(state)
                && !crate::collection_continuation_preview::owns_keyboard(state),
        )
            .with(generation)
            .map(|(generation, message)| {
                DomainMessage::DesignPreview(Message::Routed {
                    generation,
                    message: Box::new(message),
                })
            }),
        iced::time::every(Duration::from_millis(500))
            .map(|_| DomainMessage::DesignPreview(Message::Poll)),
    ])
}

pub(crate) fn view<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage, Theme>,
) -> Element<'a, DomainMessage, Theme> {
    let preview = state.design_preview.as_ref().unwrap();
    let content = crate::curation_preview::view(state, content);
    if preview.atmosphere.is_some() {
        let rail = container(row![text("Native study · curated local assets · deterministic directions").size(11), button(text("Capture").size(11)).padding([2,8]).on_press(DomainMessage::DesignPreview(Message::Capture)), button(text("Reset").size(11)).padding([2,8]).on_press(DomainMessage::DesignPreview(Message::Reset))].spacing(14)).padding([2,12]).width(Length::Fill).style(container::dark);
        return column![container(content).height(Length::Fill), rail]
            .height(Length::Fill)
            .into();
    }
    let current = PlayerScenario::parse(&preview.scenario);
    let controls = row![
        text(if preview.pair.is_some() {
            "Prototype · authored connections · isolated collection API"
        } else if preview.curation.is_some() {
            "Design preview · SIMULATED AUTHORING · Tab / Shift+Tab · Enter · Esc · local session"
        } else {
            "Design preview · fixture"
        })
        .size(13),
        pick_list(PlayerScenario::ALL.to_vec(), current, |s| {
            DomainMessage::DesignPreview(Message::SelectScenario(s.to_string()))
        })
        .text_size(13)
        .width(220),
        button("Reload")
            .on_press(DomainMessage::DesignPreview(Message::Reload)),
        button("Reset").on_press(DomainMessage::DesignPreview(Message::Reset)),
        button("Capture").on_press_maybe(
            (!preview.capture_pending)
                .then_some(DomainMessage::DesignPreview(Message::Capture))
        ),
    ]
    .spacing(8)
    .align_y(iced::Alignment::Center)
    .wrap();
    let revision = preview
        .bundle
        .as_ref()
        .map(|b| {
            format!(
                "{} · {} · {}",
                b.revision,
                b.platform.as_str(),
                b.source.reference
            )
        })
        .unwrap_or_else(|| "Compiled defaults (no valid design loaded)".into());
    let status = preview
        .error
        .as_deref()
        .or(preview.notice.as_deref())
        .unwrap_or("Watching design bundle");
    let panel = container(
        column![controls, text(revision).size(12), text(status).size(12)]
            .spacing(3),
    )
    .padding(8)
    .style(container::dark)
    .width(Length::Fill);
    if preview.curation.is_some()
        || preview.pair.is_some()
        || preview.continuation.is_some()
        || state.interface_mode.is_tenfoot()
    {
        // Keep review chrome outside the measured keyboard viewport. An overlay
        // would hide a correctly revealed bottom-row control at small sizes.
        return column![container(content).height(Length::Fill), panel]
            .height(Length::Fill)
            .into();
    }
    stack![
        content,
        container(panel)
            .height(Length::Fill)
            .align_bottom(Length::Fill)
    ]
    .into()
}

pub fn capture_metadata(state: &State) -> String {
    let preview = state.design_preview.as_ref().unwrap();
    let names: Vec<&str> = preview
        .bundle
        .as_ref()
        .into_iter()
        .flat_map(|b| {
            b.colors
                .keys()
                .chain(b.dimensions.keys())
                .chain(b.numbers.keys())
                .chain(b.durations_ms.keys())
                .chain(b.font_families.keys())
                .map(String::as_str)
        })
        .collect();
    let applied_tokens: Vec<_> = names
        .iter()
        .copied()
        .filter(|name| {
            supported(name) || desktop_surface_supported(name, platform(state))
        })
        .collect();
    let unsupported_tokens: Vec<_> = names
        .iter()
        .copied()
        .filter(|name| {
            !supported(name)
                && !desktop_surface_supported(name, platform(state))
        })
        .collect();
    let component_coverage = |extra: &[&str], visible: bool| {
        let consumes = |name: &&str| {
            desktop_surface_supported(name, platform(state))
                || (platform(state) == Platform::Desktop
                    && extra.contains(name))
        };
        serde_json::json!({
            "scope": "desktop semantic surface adapter; other platform layouts remain unchanged",
            "visible_in_state": visible,
            "applied_tokens": names.iter().copied().filter(consumes).collect::<Vec<_>>(),
            "unsupported_tokens": names.iter().copied().filter(|name| !consumes(name)).collect::<Vec<_>>(),
        })
    };
    serde_json::json!({
        "schema_version": 1, "scenario": preview.scenario, "generation": preview.generation,
        "viewport": {"width": state.window_size.width, "height": state.window_size.height},
        "user_scale": state.domains.ui.state.scaling_context.effective_scale(),
        "applied_at_unix_ms": preview.applied_at_unix_ms,
        "design": preview.bundle.as_deref(), "fixture_services": true,
        "publication_identity": preview.publication_identity,
        "atmosphere": preview.atmosphere, "assisted_curation": preview.curation, "pair_discovery": preview.pair, "collection_continuation": preview.continuation,
        "applied_tokens": applied_tokens, "unsupported_tokens": unsupported_tokens,
        "component_token_coverage": {
            "ferrex.search.desktop": component_coverage(&[], state.domains.search.state.presentation.is_open()),
            "ferrex.collectionSave.desktop": component_coverage(&["font.size.title", "font.size.body_lg", "font.size.body", "font.size.caption", "space.sm", "space.md", "space.lg"], state.domains.ui.state.collection_save.visible),
        },
        "coverage": "accent; font.size.* via SizeProvider; space.*; poster geometry and SDF text scale; detail typography/padding/gap/max width; poster hover scale/duration; desktop Search/Save semantic palette and card/control radii",
        "unsupported": "font families/atlas; arbitrary scene conversion; colors and geometry outside selected adapters; Search ten-foot palette adaptation; shader algorithms/flip physics; new navigation and backend workflows"
    }).to_string()
}

fn save_capture(
    dir: &Path,
    sequence: u64,
    captured_at: chrono::DateTime<chrono::Utc>,
    metadata: &str,
    screenshot: &window::Screenshot,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = format!(
        "native-{}-{sequence}",
        captured_at.format("%Y%m%dT%H%M%S%.3fZ")
    );
    let path = dir.join(format!("{name}.png"));
    let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut encoder =
        png::Encoder::new(file, screenshot.size.width, screenshot.size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(screenshot.as_ref())
        .map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    let mut metadata: serde_json::Value =
        serde_json::from_str(metadata).map_err(|e| e.to_string())?;
    metadata["physical_width"] = screenshot.size.width.into();
    metadata["physical_height"] = screenshot.size.height.into();
    metadata["scale_factor"] = screenshot.scale_factor.into();
    metadata["capture_received_at_unix_ms"] =
        captured_at.timestamp_millis().into();
    std::fs::write(
        dir.join(format!("{name}.json")),
        serde_json::to_vec_pretty(&metadata).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> DesignBundle {
        serde_json::from_str(include_str!("../../../design/tokens.json"))
            .unwrap()
    }

    fn write(path: &Path, bundle: &DesignBundle) {
        std::fs::write(path, serde_json::to_vec(bundle).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn directory_reload_retains_complete_identity_and_recovers_atomically()
     {
        use ferrex_design::{DesignManifest, StoryContract, publish};
        let dir = tempfile::tempdir().unwrap();
        let mut bundle = source();
        let mut story: StoryContract = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "id": "inspection", "title": "Inspect title",
            "platforms": ["desktop"], "initial_state": "browse",
            "states": [{"id": "browse", "label": "Library", "component_ids": []}],
            "transitions": [], "acceptance": ["Retain exact caller"]
        })).unwrap();
        let mut manifest = DesignManifest {
            schema_version: 1,
            bundle_revision: bundle.revision.clone(),
            source: bundle.source.clone(),
            story_ids: vec![story.id.clone()],
            component_ids: vec![],
            mappings: vec![],
            unsupported_properties: vec![
                "Story graphs are provenance only".into(),
            ],
        };
        let pointer =
            publish(dir.path(), &bundle, &manifest, &[story.clone()]).unwrap();
        let snapshot = dir.path().join(pointer.snapshot);
        let manifest_path = snapshot.join("manifest.json");
        let stories_path = snapshot.join("stories.json");
        let source_path = snapshot.join("bundle.json");
        let manifest_bytes = std::fs::read(&manifest_path).unwrap();
        let story_bytes = std::fs::read(&stories_path).unwrap();
        let source_bytes = std::fs::read(&source_path).unwrap();
        let preview = DesignPreviewConfig {
            bundle: dir.path().to_path_buf(),
            scenario: PlayerScenario::DesktopMovieDetail,
            viewport: iced::Size::new(720.0, 1280.0),
            capture_dir: dir.path().to_path_buf(),
            auto_capture: false,
            session_checkpoint: None,
        };
        let (mut state, _) =
            boot(&AppConfig::new("http://fixture.invalid"), &preview);
        let accepted = state
            .design_preview
            .as_ref()
            .unwrap()
            .publication_identity
            .clone()
            .unwrap();
        let native_bundle = state
            .design_preview
            .as_ref()
            .unwrap()
            .bundle
            .clone()
            .unwrap();
        let size = state.domains.ui.state.size_provider.font.title;
        let applied_at =
            state.design_preview.as_ref().unwrap().applied_at_unix_ms;

        // Object ordering/whitespace are not a new semantic publication.
        let mut reordered: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).unwrap();
        reordered.as_object_mut().unwrap().sort_keys();
        std::fs::write(&manifest_path, serde_json::to_vec(&reordered).unwrap())
            .unwrap();
        reload(&mut state, true);
        assert!(state.design_preview.as_ref().unwrap().error.is_none());
        assert_eq!(
            state.design_preview.as_ref().unwrap().applied_at_unix_ms,
            applied_at
        );

        // Both individually valid contract-only changes must be rejected when
        // a revision has already been accepted, even with identical tokens.
        story.title = "Changed story without a new publication".into();
        std::fs::write(
            &stories_path,
            serde_json::to_vec(&[story.clone()]).unwrap(),
        )
        .unwrap();
        reload(&mut state, true);
        assert!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("changed in place")
        );
        assert_eq!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .publication_identity
                .as_ref(),
            Some(&accepted)
        );

        // Even source metadata excluded from resolved native values belongs
        // to the complete accepted publication.
        std::fs::write(&stories_path, &story_bytes).unwrap();
        bundle.tokens.get_mut("color.accent").unwrap().description =
            Some("Changed source description".into());
        write(&source_path, &bundle);
        let changed_source =
            load_design(dir.path(), Platform::Desktop).unwrap();
        assert_eq!(changed_source.bundle, *native_bundle);
        assert_eq!(
            changed_source
                .publication_identity
                .as_ref()
                .unwrap()
                .stories_sha256,
            accepted.stories_sha256
        );
        assert_ne!(
            changed_source
                .publication_identity
                .as_ref()
                .unwrap()
                .source_bundle_sha256,
            accepted.source_bundle_sha256
        );
        reload(&mut state, true);
        assert!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("changed in place")
        );
        assert_eq!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .publication_identity
                .as_ref(),
            Some(&accepted)
        );
        std::fs::write(&source_path, &source_bytes).unwrap();
        std::fs::write(&stories_path, &story_bytes).unwrap();
        manifest
            .unsupported_properties
            .push("New manifest scope".into());
        std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        reload(&mut state, true);
        assert!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("changed in place")
        );
        assert_eq!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .publication_identity
                .as_ref(),
            Some(&accepted)
        );

        // Invalid manifests, invalid graphs, and incomplete writes keep both
        // the accepted native values and their original complete identity.
        manifest.bundle_revision = "wrong-manifest-revision".into();
        std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        reload(&mut state, true);
        assert!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("stale manifest")
        );
        std::fs::write(&manifest_path, &manifest_bytes).unwrap();
        story.initial_state = "missing".into();
        std::fs::write(
            &stories_path,
            serde_json::to_vec(&[story.clone()]).unwrap(),
        )
        .unwrap();
        reload(&mut state, true);
        assert!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("unknown initial state")
        );
        std::fs::write(&stories_path, b"{incomplete").unwrap();
        reload(&mut state, true);
        assert!(state.design_preview.as_ref().unwrap().error.is_some());
        assert!(Arc::ptr_eq(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .bundle
                .as_ref()
                .unwrap(),
            &native_bundle
        ));
        assert_eq!(state.domains.ui.state.size_provider.font.title, size);
        let metadata: serde_json::Value =
            serde_json::from_str(&capture_metadata(&state)).unwrap();
        assert_eq!(
            metadata["publication_identity"],
            serde_json::to_value(&accepted).unwrap()
        );

        // Restoring the accepted package clears errors without reapplying it.
        std::fs::write(&stories_path, &story_bytes).unwrap();
        reload(&mut state, true);
        assert!(state.design_preview.as_ref().unwrap().error.is_none());
        assert_eq!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .publication_identity
                .as_ref(),
            Some(&accepted)
        );
        assert_eq!(
            state.design_preview.as_ref().unwrap().applied_at_unix_ms,
            applied_at
        );

        // A proper new revision may change contracts without changing any
        // platform tokens. Its complete identity is accepted and captured.
        bundle.revision = "publication-contract-v2".into();
        manifest.bundle_revision = bundle.revision.clone();
        story.initial_state = "browse".into();
        publish(dir.path(), &bundle, &manifest, &[story]).unwrap();
        reload(&mut state, true);
        let current = state.design_preview.as_ref().unwrap();
        assert!(current.error.is_none());
        let next = current.publication_identity.as_ref().unwrap();
        assert_eq!(next.revision, "publication-contract-v2");
        assert_ne!(next.manifest_sha256, accepted.manifest_sha256);
        assert_ne!(next.stories_sha256, accepted.stories_sha256);
        let mut next_native_values =
            current.bundle.as_ref().unwrap().as_ref().clone();
        next_native_values.revision = native_bundle.revision.clone();
        assert_eq!(next_native_values, *native_bundle);
        let metadata: serde_json::Value =
            serde_json::from_str(&capture_metadata(&state)).unwrap();
        assert_eq!(
            metadata["publication_identity"],
            serde_json::to_value(next).unwrap()
        );
        assert_eq!(metadata["design"]["revision"], "publication-contract-v2");
        crate::infra::design_preview::set_active(false);
        crate::infra::theme::reset_accent();
        crate::infra::shader_widgets::poster::set_text_scale(1.0);
        crate::infra::shader_widgets::poster::set_hover_scale(
            crate::infra::constants::layout::animation::HOVER_SCALE,
        );
        crate::infra::shader_widgets::poster::set_hover_transition_ms(
            crate::infra::constants::layout::animation::HOVER_TRANSITION_MS,
        );
    }

    #[test]
    fn viewport_and_cli_reject_invalid_geometry_before_boot() {
        for invalid in ["0x720", "1280xNaN", "-1x720", "8000x720", "1280x0"] {
            assert!(parse_viewport(invalid).is_err(), "{invalid}");
        }
        assert_eq!(
            parse_viewport("720x1280").unwrap(),
            iced::Size::new(720.0, 1280.0)
        );
        assert!(
            DesignPreviewConfig::parse([
                "--design-scenario".into(),
                "DesktopMovieDetail".into()
            ])
            .is_err()
        );
        assert!(
            DesignPreviewConfig::parse(["--10ft".into()])
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn native_contract_rejects_lossy_alpha_and_wrong_semantic_type() {
        let mut bundle = source().resolve(Platform::Desktop).unwrap();
        bundle
            .colors
            .insert("color.accent".into(), "#FFCC3300".into());
        assert!(
            validate_native_ranges(&bundle)
                .unwrap_err()
                .contains("RGB-only")
        );
        bundle
            .colors
            .insert("color.accent".into(), "#FFCC33FF".into());
        bundle.dimensions.remove("font.size.body");
        bundle.numbers.insert("font.size.body".into(), 18.0);
        assert!(
            validate_native_ranges(&bundle)
                .unwrap_err()
                .contains("wrong native token type")
        );
    }

    #[tokio::test]
    async fn reload_keeps_last_valid_design_and_reset_fences_old_fixture_tasks()
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("design.json");
        let mut bundle = source();
        write(&path, &bundle);
        let config = AppConfig::new("http://preview-must-not-contact.invalid");
        let preview = DesignPreviewConfig {
            bundle: path.clone(),
            scenario: PlayerScenario::DesktopMovieDetail,
            viewport: iced::Size::new(720.0, 1280.0),
            capture_dir: dir.path().to_path_buf(),
            auto_capture: false,
            session_checkpoint: None,
        };
        let (mut state, _) = boot(&config, &preview);
        assert_eq!(state.server_url, "http://127.0.0.1:9");
        assert!(
            state.disk_image_cache.is_none()
                && state.disk_media_repo_cache.is_none()
        );
        assert!(
            state
                .domains
                .user_management
                .state
                .user_admin_service
                .is_none()
        );
        assert!(Arc::ptr_eq(
            &state.api_service,
            &state.domains.settings.api_service
        ));
        let main = window::Id::unique();
        state.windows.set(WindowKind::Main, main);
        assert!(state.design_preview.as_ref().unwrap().error.is_none());

        state.domains.ui.state.scaling_context.set_user_scale(1.5);
        bundle.revision = "runtime-test-v2".into();
        bundle.tokens.get_mut("font.size.title").unwrap().value =
            serde_json::json!({"value": 30, "unit": "logical"});
        bundle.tokens.get_mut("poster.width").unwrap().value =
            serde_json::json!({"value": 240, "unit": "logical"});
        write(&path, &bundle);
        reload(&mut state, true);
        assert_eq!(state.domains.ui.state.size_provider.font.title, 45.0);
        assert_eq!(state.domains.ui.state.scaled_layout.poster_width, 360.0);
        let home_rail = state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&crate::domains::ui::views::virtual_carousel::types::CarouselKey::HomeRow("recently_added_movies".into()))
            .expect("seeded home poster rail");
        assert_eq!(
            home_rail.item_width,
            state.domains.ui.state.scaled_layout.container_width,
            "virtualized Home stride must follow the rendered poster width"
        );
        assert_eq!(
            home_rail.item_spacing,
            state.domains.ui.state.scaled_layout.poster_gap
        );
        let plan =
            crate::domains::ui::views::detail::solve_detail_layout_from_runtime(
                720.0,
                1280.0,
                80.0,
                state.interface_mode,
                &state.domains.ui.state.size_provider,
                &state.domains.ui.state.scaled_layout,
            );
        assert!(plan.content_width > 0.0 && plan.content_width <= 720.0);
        assert_eq!(state.window_size, preview.viewport);

        bundle.revision = "runtime-test-invalid".into();
        bundle.tokens.get_mut("poster.width").unwrap().value =
            serde_json::json!({"value": 0, "unit": "logical"});
        write(&path, &bundle);
        reload(&mut state, true);
        assert_eq!(
            state
                .design_preview
                .as_ref()
                .unwrap()
                .bundle
                .as_ref()
                .unwrap()
                .revision,
            "runtime-test-v2"
        );
        assert_eq!(state.domains.ui.state.scaled_layout.poster_width, 360.0);
        assert!(state.design_preview.as_ref().unwrap().error.is_some());
        std::fs::write(&path, b"{incomplete").unwrap();
        reload(&mut state, true);
        assert_eq!(state.domains.ui.state.size_provider.font.title, 45.0);

        let old_generation = state.design_preview.as_ref().unwrap().generation;
        let _ = reset(&mut state, "DesktopSeriesDetail");
        assert_eq!(state.windows.get(WindowKind::Main), Some(main));
        assert_eq!(state.window_size, preview.viewport);
        assert_eq!(
            state.design_preview.as_ref().unwrap().scenario,
            "DesktopSeriesDetail"
        );
        let stale = DomainMessage::Ui(
            WindowUiMessage::WindowResized(iced::Size::new(999.0, 333.0))
                .into(),
        );
        let _ = update(
            &mut state,
            Message::Routed {
                generation: old_generation,
                message: Box::new(stale),
            },
        );
        assert_eq!(
            state.window_size, preview.viewport,
            "a previous scenario cannot resize the replacement"
        );
        let notice = state.design_preview.as_ref().unwrap().notice.clone();
        let _ = update(
            &mut state,
            Message::CaptureSaved {
                generation: old_generation,
                revision: Some("runtime-test-v2".into()),
                result: Err("old encoding failed".into()),
            },
        );
        assert_eq!(state.design_preview.as_ref().unwrap().notice, notice);

        let metadata: serde_json::Value =
            serde_json::from_str(&capture_metadata(&state)).unwrap();
        assert_eq!(metadata["design"]["revision"], "runtime-test-v2");
        assert!(metadata["publication_identity"].is_null());
        assert_eq!(metadata["viewport"]["width"], 720.0);
        state.design_preview = None;
        crate::infra::design_preview::set_active(false);
        use crate::domains::ui::theme::{self, MediaServerTheme};
        assert_eq!(theme::design_accent(), MediaServerTheme::ACCENT);
        assert_eq!(
            theme::design_accent_hover(),
            MediaServerTheme::ACCENT_HOVER
        );
        assert_eq!(theme::design_accent_glow(), MediaServerTheme::ACCENT_GLOW);
        assert_eq!(
            MediaServerTheme::theme_for_state(&state, None)
                .palette()
                .primary,
            MediaServerTheme::ACCENT
        );
        crate::infra::theme::reset_accent();
        crate::infra::shader_widgets::poster::set_text_scale(1.0);
        crate::infra::shader_widgets::poster::set_hover_scale(
            crate::infra::constants::layout::animation::HOVER_SCALE,
        );
        crate::infra::shader_widgets::poster::set_hover_transition_ms(
            crate::infra::constants::layout::animation::HOVER_TRANSITION_MS,
        );
    }
}
