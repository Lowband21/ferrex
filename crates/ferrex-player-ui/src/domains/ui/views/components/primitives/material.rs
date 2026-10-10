use crate::infra::shader_widgets::material::AtmosphereMaterial;
use iced::{
    Element, Length,
    widget::{Stack, shader},
};

/// Content dictates measurement; the decoration follows it and never owns input.
pub fn material_surface<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    material: AtmosphereMaterial,
) -> Element<'a, Message> {
    Stack::new()
        .push(content)
        .push_under(shader(material).width(Length::Fill).height(Length::Fill))
        .clip(true)
        .into()
}
