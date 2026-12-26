//! One selection owner per authenticated shell, independent of tabs.
use serde::{Deserialize, Serialize};

/// Maximum number of keys a viewer can select at once.
pub const MAX_SELECTION: usize = 500;

/// A snapshot the host can use to highlight rows and report overflow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SelectionView {
    /// Selected item identifiers in selection order.
    pub keys: Vec<String>,
    /// Starting point for the next range selection, if one is set.
    pub anchor: Option<String>,
    /// The last operation tried to add an item beyond [`MAX_SELECTION`].
    pub limit_reached: bool,
}

/// Tracks the active selection across tabs in the same context.
#[derive(Debug, Clone, Default)]
pub struct MultiSelection {
    context: Option<String>,
    view: SelectionView,
}
impl MultiSelection {
    /// A new account/server or collection clears the previous selection. Merely
    /// changing a tab does not construct a second owner.
    pub fn set_context(&mut self, context: String) -> SelectionView {
        if self.context.as_ref() != Some(&context) {
            self.clear();
            self.context = Some(context);
        }
        self.view()
    }

    /// Remove the selection, range anchor and limit warning.
    pub fn clear(&mut self) -> SelectionView {
        self.view = SelectionView::default();
        self.view()
    }

    /// Copy the current selection for display.
    pub fn view(&self) -> SelectionView {
        self.view.clone()
    }
    /// Ctrl toggles, Shift replaces with a contiguous range, Ctrl+Shift adds a
    /// range. Phone long-press/taps in selection mode use toggle=true.
    pub fn activate(
        &mut self,
        key: String,
        ordered: Vec<String>,
        toggle: bool,
        range: bool,
    ) -> SelectionView {
        if !ordered.contains(&key) {
            return self.view();
        }
        self.view.limit_reached = false;
        if range {
            let end = ordered.iter().position(|k| k == &key).unwrap();
            let anchored = self
                .view
                .anchor
                .as_ref()
                .and_then(|a| ordered.iter().position(|k| k == a));
            // A range with no usable anchor starts one at the clicked row, so
            // the next Shift-click extends from it.
            let start = anchored.unwrap_or_else(|| {
                self.view.anchor = Some(key.clone());
                end
            });
            if !toggle {
                self.view.keys.clear();
            }
            for k in &ordered[start.min(end)..=start.max(end)] {
                if !self.view.keys.contains(k) {
                    if self.view.keys.len() == MAX_SELECTION {
                        self.view.limit_reached = true;
                        break;
                    }
                    self.view.keys.push(k.clone());
                }
            }
        } else {
            if toggle && self.view.keys.contains(&key) {
                self.view.keys.retain(|k| k != &key);
            } else {
                if !toggle {
                    self.view.keys.clear();
                }
                if self.view.keys.len() == MAX_SELECTION {
                    self.view.limit_reached = true;
                } else {
                    self.view.keys.push(key.clone());
                }
            }
            self.view.anchor = Some(key);
        }
        self.view()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rows() -> Vec<String> {
        ["a", "b", "c", "d", "e"].map(str::to_owned).to_vec()
    }
    #[test]
    fn modifiers_keep_a_stable_range_anchor() {
        let mut s = MultiSelection::default();
        s.activate("b".into(), rows(), true, false);
        assert_eq!(
            s.activate("d".into(), rows(), false, true).keys,
            ["b", "c", "d"]
        );
        assert_eq!(
            s.activate("e".into(), rows(), false, true).keys,
            ["b", "c", "d", "e"]
        );
        assert_eq!(
            s.activate("c".into(), rows(), true, false).keys,
            ["b", "d", "e"]
        );
    }
    #[test]
    fn first_range_click_sets_the_anchor() {
        let mut s = MultiSelection::default();
        s.activate("b".into(), rows(), false, true);
        assert_eq!(
            s.activate("d".into(), rows(), false, true).keys,
            ["b", "c", "d"]
        );
    }
    #[test]
    fn stale_rows_and_limit_do_not_fabricate_selection() {
        let mut s = MultiSelection::default();
        assert!(
            s.activate("missing".into(), rows(), true, false)
                .keys
                .is_empty()
        );
        let rows = (0..600).map(|n| n.to_string()).collect::<Vec<_>>();
        s.activate("0".into(), rows.clone(), true, false);
        let view = s.activate("599".into(), rows, false, true);
        assert_eq!(view.keys.len(), 500);
        assert!(view.limit_reached);
        s.set_context("other account".into());
        assert!(s.view().keys.is_empty());
    }
}
