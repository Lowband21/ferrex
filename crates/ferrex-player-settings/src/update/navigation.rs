//! Settings navigation reducers.

use crate::state::{SecurityState, SettingsSection};

use super::{SettingsEffect, SettingsUpdate};

/// Change the active settings section, and ask for what it shows.
pub fn navigate(
    current_section: &mut SettingsSection,
    security: &mut SecurityState,
    section: SettingsSection,
) -> SettingsUpdate {
    *current_section = section;

    if section == SettingsSection::Security {
        security.checking_pin_status = true;
        SettingsUpdate::effect(SettingsEffect::CheckUserHasPin)
    } else {
        leave_security(security);
        SettingsUpdate::none()
    }
}

/// Close Security's password and PIN forms and drop their drafts. Every
/// switch to another settings section calls this, including the ones that
/// never reach [`navigate`].
pub fn leave_security(security: &mut SecurityState) {
    security.clear_sensitive_data();
    security.pin_error = None;
    security.pin_loading = false;
    security.password_show = false;
    security.showing_password_change = false;
    security.showing_pin_change = false;
}
