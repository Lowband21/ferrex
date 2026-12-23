//! Setup wizard for first-run admin creation
//!
//! A card carousel-style wizard with horizontal sliding transitions.

pub(super) mod native_body;
mod navigation;
mod steps;

use crate::common::messages::DomainMessage;
use crate::domains::auth::security::secure_credential::SecureCredential;
use crate::domains::auth::types::{
    PinEntryTarget, SetupClaimStatus, SetupStep, TransitionDirection,
};
use crate::domains::ui::views::auth::components::auth_container;
use crate::domains::ui::views::components::primitives::{
    PinnedPanel, form_surface,
};
use crate::state::State;
use iced::widget::{responsive, scrollable};
use iced::{Element, Length};

/// Main setup wizard view
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_setup_wizard<'a>(
    state: &'a State,
    current_step: &SetupStep,
    username: &'a str,
    password: &'a SecureCredential,
    confirm_password: &'a SecureCredential,
    display_name: &'a str,
    setup_token: &'a str,
    show_password: bool,
    claim_code: Option<&'a str>,
    claim_status: &'a SetupClaimStatus,
    claim_loading: bool,
    pin: &'a SecureCredential,
    confirm_pin: &'a SecureCredential,
    pin_entry_target: PinEntryTarget,
    error: Option<&'a str>,
    loading: bool,
    setup_token_required: bool,
    _transition_direction: &TransitionDirection,
    _transition_progress: f32,
) -> Element<'a, DomainMessage> {
    let current_step = *current_step;
    responsive(move |bounds| {
        let compact = state
            .domains
            .ui
            .state
            .size_provider
            .viewport(bounds.width, bounds.height)
            .design_height
            < 360.0;
        let fonts = &state.domains.ui.state.size_provider.font;
        let spacing_tokens = &state.domains.ui.state.size_provider.spacing;

        // Build progress indicator
        let progress = navigation::view_progress_indicator(
            &current_step,
            setup_token_required,
            fonts,
            !state.interface_mode.is_tenfoot(),
        );

        // Build step content
        let step_content: Element<'a, DomainMessage> = match current_step {
            SetupStep::Welcome if !state.interface_mode.is_tenfoot()=>steps::desktop_welcome(fonts),
            SetupStep::Welcome => steps::view_welcome_step(fonts),
            SetupStep::Account => steps::view_account_step(
                username,
                display_name,
                password,
                confirm_password,
                show_password,
                error,
                state,
            ),
            SetupStep::SetupToken => {
                steps::view_setup_token_step(setup_token, error, state)
            }
            SetupStep::DeviceClaim => steps::view_device_claim_step(
                state,
                claim_code,
                claim_status,
                claim_loading,
                error,
                fonts,
            ),
            SetupStep::Pin => steps::view_pin_step(
                state,
                pin,
                confirm_pin,
                pin_entry_target,
                error,
            ),
            SetupStep::Complete => steps::view_complete_step(error, fonts),
        };

        // Make step content scrollable for overflow handling
        let scrollable_content=scrollable(step_content);
        let scrollable_content=if state.interface_mode.is_tenfoot(){
            scrollable_content
        }else{
            scrollable_content.direction(crate::domains::ui::views::components::primitives::form_scrollbar(&state.domains.ui.state.size_provider))
        }
            .width(Length::Fill)
            .id("auth-setup-step-body")
            .height(Length::Shrink);
        let scrollable_content =
            native_body::observe(scrollable_content.into(),Some(current_step));

        // Build navigation buttons
        let pin_policy = (&state.domains.auth.state.pin_policy).into();
        let pin_can_submit =
            crate::domains::auth::pin_policy::pin_pair_satisfies_policy(
                pin.as_str(),
                confirm_pin.as_str(),
                pin_policy,
            );
        let nav_buttons = navigation::view_navigation_buttons(
            &current_step,
            setup_token_required,
            loading,
            pin_can_submit,
            state,
        );

        // Measure navigation before the scrolling body, so large text and short
        // windows keep Back/Continue reachable without changing the draft tree.
        let content = PinnedPanel::new(scrollable_content, nav_buttons)
            .header(progress)
            .spacing(if compact {
                spacing_tokens.sm
            } else {
                spacing_tokens.md
            });
        let card = form_surface(content, &state.domains.ui.state.size_provider)
            .padding(if compact {
                spacing_tokens.sm
            } else {
                spacing_tokens.lg
            });

        auth_container(card, &state.domains.ui.state.size_provider)
            .padding(if compact {
                spacing_tokens.sm
            } else {
                spacing_tokens.md
            })
            .into()
    })
    .into()
}
