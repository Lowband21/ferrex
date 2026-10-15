//! Stable identity of a server-ordered Home row and its retained carousel.
use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RowKey {
    pub carousel: CarouselKey,
    pub query: String,
}
