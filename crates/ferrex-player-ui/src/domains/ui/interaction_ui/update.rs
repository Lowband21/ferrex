use iced::Task;

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::{
        interaction_ui::InteractionMessage,
        motion_controller,
        update_handlers::{home_focus, scroll_updates},
        utils::bump_keep_alive,
    },
    state::State,
};

pub fn update_interaction_ui(
    state: &mut State,
    message: InteractionMessage,
) -> DomainUpdateResult {
    match message {
        InteractionMessage::TabGridScrolled(viewport) => {
            bump_keep_alive(state);
            let task =
                scroll_updates::handle_tab_grid_scrolled(state, viewport);
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        InteractionMessage::KineticScroll(inner) => {
            let task = motion_controller::update::update(state, inner);
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        InteractionMessage::DetailViewScrolled(viewport) => {
            super::super::connections::credits::moved(state);
            bump_keep_alive(state);
            DomainUpdateResult::task(
                scroll_updates::handle_detail_view_scrolled(state, viewport)
                    .map(DomainMessage::Ui),
            )
        }
        InteractionMessage::HomeScrolled(viewport) => DomainUpdateResult::task(
            {
                bump_keep_alive(state);
                home_focus::handle_home_scrolled(state, viewport)
            }
            .map(DomainMessage::Ui),
        ),
        InteractionMessage::HomeFocusNext => DomainUpdateResult::task(
            home_focus::handle_home_focus_next(state).map(DomainMessage::Ui),
        ),
        InteractionMessage::HomeFocusPrev => DomainUpdateResult::task(
            home_focus::handle_home_focus_prev(state).map(DomainMessage::Ui),
        ),
        InteractionMessage::HomeFocusTick(now) => DomainUpdateResult::task(
            home_focus::handle_home_focus_tick(state, now)
                .map(DomainMessage::Ui),
        ),
        InteractionMessage::MouseMoved => {
            let now = std::time::Instant::now();
            state.domains.ui.state.carousel_focus.record_mouse_move(now);
            DomainUpdateResult::task(Task::none())
        }
        InteractionMessage::DetailMenu(open) => {
            state.domains.ui.state.navigation.detail_menu =
                open.filter(|_| !state.interface_mode.is_tenfoot());
            DomainUpdateResult::task(Task::none())
        }
        InteractionMessage::DetailMenuSelected(command) => {
            let open = state.domains.ui.state.navigation.detail_menu.take();
            if open.is_some() && !state.interface_mode.is_tenfoot() {
                return DomainUpdateResult::task(Task::done(
                    DomainMessage::Ui(*command),
                ));
            }
            DomainUpdateResult::task(Task::none())
        }
        InteractionMessage::MediaFocus(id) => {
            if !state.interface_mode.is_tenfoot() {
                state.domains.ui.state.navigation.remember_media_focus(id);
            }
            DomainUpdateResult::task(Task::none())
        }
        InteractionMessage::MediaHovered(instance_key) => {
            state.domains.ui.state.hovered_media_id = Some(instance_key);
            DomainUpdateResult::task(Task::none())
        }
        InteractionMessage::MediaUnhovered(instance_key) => {
            if state.domains.ui.state.hovered_media_id.as_ref()
                == Some(&instance_key)
            {
                state.domains.ui.state.hovered_media_id = None;
            }
            DomainUpdateResult::task(Task::none())
        }
    }
}
