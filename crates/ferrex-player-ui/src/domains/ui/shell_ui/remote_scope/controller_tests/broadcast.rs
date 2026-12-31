use super::*;

/// Drive the production Channels view using only a remote, from the
/// search keyboard through a real guide cell into the series editor.
#[tokio::test]
async fn broadcast_remote_returns_to_the_selected_programme_after_a_rule_draft()
{
    use super::SpatialAction::{Activate, Back, Move};
    use super::SpatialDirection::{Down, Right};
    use crate::domains::ui::{channels::broadcast, types::ViewState};
    let mut state = Box::new(
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await,
    );
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Channels;
    let (guide, station, programme) = broadcast::tests::fixture();
    state.domains.ui.state.channels.broadcast = guide;
    let mut frame = Frame::new(state).await;
    frame.size = Size::new(1440., 900.);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.));
    async fn settle(f: &mut Frame) {
        for _ in 0..2 {
            f.layout_tick().await;
        }
    }
    async fn press(f: &mut Frame, action: SpatialAction) {
        f.controller(action).await;
        settle(f).await;
    }
    settle(&mut frame).await;
    frame.assert_focused("live-find");
    press(&mut frame, Activate).await;
    frame.assert_focused("live-key-0-0");
    press(&mut frame, Back).await;
    frame.assert_focused("live-find");
    let row = Id::from(format!("live-station-{station}"));
    for _ in 0..3 {
        press(&mut frame, Move(Down)).await;
        if frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.focused && n.id == row)
        {
            break;
        }
    }
    frame.assert_focused(row);
    press(&mut frame, Move(Right)).await;
    frame.assert_focused(Id::from(format!("live-watch-{station}")));
    press(&mut frame, Move(Right)).await;
    let tile = Id::from(format!("live-{programme}"));
    frame.assert_focused(tile.clone());
    press(&mut frame, Activate).await;
    frame.assert_focused("live-watch");
    press(&mut frame, Move(Right)).await;
    frame.assert_focused("live-once");
    press(&mut frame, Move(Right)).await;
    frame.assert_focused("live-series");
    press(&mut frame, Activate).await;
    frame.assert_native_action_visible(&Id::from("live-new"));
    press(&mut frame, Back).await;
    frame.assert_focused("live-series");
    press(&mut frame, Back).await;
    frame.assert_focused(tile);
}
