use crate::domains::ui::menu::MenuButton;
use crate::infra::shader_widgets::poster::PosterInstanceKey;

#[derive(Clone, Debug)]
pub enum PosterMenuMessage {
    Close(PosterInstanceKey),
    /// Open the backface menu with the same short-click spin used by pointer input.
    Open(PosterInstanceKey),
    /// The connected dots turn the poster to the highlighted Connections row.
    ShowConnections(PosterInstanceKey),
    /// Initiate flip interaction (single flip or continuous)
    Start(PosterInstanceKey),
    /// User input release
    End(PosterInstanceKey),
    /// Move the keyboard highlight without activating the command.
    Select(PosterInstanceKey, MenuButton),
    /// Button clicked on backface menu
    ButtonClicked(PosterInstanceKey, MenuButton),
}
