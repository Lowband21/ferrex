//! The rules for signing in, from the server's settings.
//!
//! Older apps read and change them as one record. It is put together here,
//! so that both ways show the same rules.

use crate::infra::config::store::{Author, ChangeError, Store};
use async_trait::async_trait;
use ferrex_core::{
    database::repository_ports::security_settings::{
        SecuritySettingsRepository, SecuritySettingsUpdate,
    },
    domain::users::auth::policy::{
        AuthSecuritySettings, DeviceTrustPolicy, PasswordPolicy,
        PinSecurityPolicy,
    },
    error::{MediaError, Result},
};
use ferrex_settings::{
    Key, Settings, Value,
    catalog::sign_in::{self as rules, SECTION},
    change::Change,
};
use std::sync::Arc;

/// Answers for the record that older code asks the database for.
#[derive(Debug)]
pub struct SignInRules(pub Arc<Store>);

#[async_trait]
impl SecuritySettingsRepository for SignInRules {
    async fn get_settings(&self) -> Result<AuthSecuritySettings> {
        let below = format!("{}.", SECTION.id);
        let last = self.0.history(None).into_iter().find(|entry| {
            entry.steps.iter().any(|step| step.key.starts_with(&below))
        });
        Ok(AuthSecuritySettings {
            updated_at: last.as_ref().map_or_else(Default::default, |e| e.at),
            updated_by: last.and_then(|entry| entry.by.id),
            ..read(&self.0.settings())
        })
    }

    async fn update_settings(
        &self,
        update: SecuritySettingsUpdate,
    ) -> Result<AuthSecuritySettings> {
        let by = Author {
            id: update.updated_by,
            name: "An administrator".into(),
        };
        let changes = changes(&self.0.settings(), &update);
        match self.0.change(None, &changes, &by) {
            Ok(_) => self.get_settings().await,
            Err(ChangeError::Refused(refused)) => {
                let said: Vec<_> = refused
                    .iter()
                    .map(|one| format!("{} {}", one.key, one.message))
                    .collect();
                Err(MediaError::InvalidMedia(said.join("; ")))
            }
            Err(error) => Err(MediaError::Internal(error.to_string())),
        }
    }
}

/// The rules as one record.
pub fn read(settings: &Settings) -> AuthSecuritySettings {
    let get = |key: &Key<bool>| settings.get(key);
    AuthSecuritySettings {
        admin_password_policy: password(
            settings,
            ADMINISTRATORS,
            &rules::ADMIN_LENGTH,
        ),
        user_password_policy: password(settings, EVERYONE, &rules::USER_LENGTH),
        pin_policy: PinSecurityPolicy {
            min_length: settings.get(&rules::PIN_SHORTEST),
            max_length: settings.get(&rules::PIN_LONGEST),
            require_numeric: true,
            reject_repeated_digits: get(&rules::PIN_NO_REPEATS),
            max_consecutive_identical: settings.get(&rules::PIN_REPEATS),
            reject_sequential_digits: get(&rules::PIN_NO_SEQUENCES),
        },
        device_trust_policy: DeviceTrustPolicy {
            remember_device_default: get(&rules::REMEMBER),
            trust_duration_days: settings.get(&rules::REMEMBER_DAYS),
            pin_max_attempts: settings.get(&rules::PIN_TRIES),
            pin_lockout_minutes: settings.get(&rules::PIN_LOCKED_MINUTES),
            admin_pin_unlock_enabled: false,
        },
        ..AuthSecuritySettings::default()
    }
}

fn password(
    settings: &Settings,
    [enforce, upper, lower, number, special]: [&Key<bool>; 5],
    length: &Key<u16>,
) -> PasswordPolicy {
    PasswordPolicy {
        enforce: settings.get(enforce),
        min_length: settings.get(length),
        require_uppercase: settings.get(upper),
        require_lowercase: settings.get(lower),
        require_number: settings.get(number),
        require_special: settings.get(special),
    }
}

const ADMINISTRATORS: [&Key<bool>; 5] = [
    &rules::ADMIN_RULES,
    &rules::ADMIN_UPPERCASE,
    &rules::ADMIN_LOWERCASE,
    &rules::ADMIN_NUMBER,
    &rules::ADMIN_SPECIAL,
];
const EVERYONE: [&Key<bool>; 5] = [
    &rules::USER_RULES,
    &rules::USER_UPPERCASE,
    &rules::USER_LOWERCASE,
    &rules::USER_NUMBER,
    &rules::USER_SPECIAL,
];

/// What has to change so that the settings say the same as the record.
pub(super) fn changes(
    settings: &Settings,
    wanted: &SecuritySettingsUpdate,
) -> Vec<Change> {
    let mut all = Vec::new();
    let mut switch = |key: &Key<bool>, on: bool| {
        all.push((key.name(), Value::Switch(on)));
    };
    for (keys, policy) in [
        (ADMINISTRATORS, &wanted.admin_password_policy),
        (EVERYONE, &wanted.user_password_policy),
    ] {
        let [enforce, upper, lower, number, special] = keys;
        switch(enforce, policy.enforce);
        switch(upper, policy.require_uppercase);
        switch(lower, policy.require_lowercase);
        switch(number, policy.require_number);
        switch(special, policy.require_special);
    }
    let (pin, trust) = (&wanted.pin_policy, &wanted.device_trust_policy);
    switch(&rules::PIN_NO_REPEATS, pin.reject_repeated_digits);
    switch(&rules::PIN_NO_SEQUENCES, pin.reject_sequential_digits);
    switch(&rules::REMEMBER, trust.remember_device_default);
    for (key, number) in [
        (
            &rules::ADMIN_LENGTH,
            wanted.admin_password_policy.min_length,
        ),
        (&rules::USER_LENGTH, wanted.user_password_policy.min_length),
        (&rules::PIN_SHORTEST, pin.min_length),
        (&rules::PIN_LONGEST, pin.max_length),
        (&rules::PIN_REPEATS, pin.max_consecutive_identical),
        (&rules::REMEMBER_DAYS, trust.trust_duration_days),
        (&rules::PIN_LOCKED_MINUTES, trust.pin_lockout_minutes),
    ] {
        all.push((key.name(), Value::Number(number.into())));
    }
    let tries = Value::Number(trust.pin_max_attempts.into());
    all.push((rules::PIN_TRIES.name(), tries));

    all.into_iter()
        .filter(|(key, value)| {
            let setting = ferrex_settings::catalog::find(key);
            setting.is_some_and(|setting| settings.value(setting) != *value)
        })
        .map(|(key, value)| Change {
            key: key.into(),
            value: Some(value),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_and_the_older_record_have_the_same_defaults() {
        let ours = read(&Settings::default());
        let theirs = AuthSecuritySettings::default();
        assert_eq!(ours.admin_password_policy, theirs.admin_password_policy);
        assert_eq!(ours.user_password_policy, theirs.user_password_policy);
        assert_eq!(ours.pin_policy, theirs.pin_policy);
        assert_eq!(ours.device_trust_policy, theirs.device_trust_policy);
    }

    #[tokio::test]
    async fn an_older_app_changes_the_same_rules() {
        let home = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(home.path().into()));
        let rules = SignInRules(Arc::clone(&store));
        let mut wanted = rules.get_settings().await.unwrap();
        wanted.user_password_policy.enforce = true;
        wanted.user_password_policy.min_length = 12;
        wanted.device_trust_policy.trust_duration_days = 90;
        let update = SecuritySettingsUpdate {
            admin_password_policy: wanted.admin_password_policy.clone(),
            user_password_policy: wanted.user_password_policy.clone(),
            pin_policy: wanted.pin_policy.clone(),
            device_trust_policy: wanted.device_trust_policy.clone(),
            updated_by: None,
        };
        let after = rules.update_settings(update.clone()).await.unwrap();
        assert_eq!(after.user_password_policy, wanted.user_password_policy);
        assert_eq!(after.device_trust_policy, wanted.device_trust_policy);
        // Only what differs is written down.
        assert_eq!(store.history(None)[0].steps.len(), 3);
        assert!(changes(&store.settings(), &update).is_empty());
    }
}
