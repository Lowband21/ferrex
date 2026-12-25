//! Passwords, PINs and how long devices stay signed in.

use super::Rule;

section! {
    "sign_in", "Signing in", "What passwords and PINs have to look like, and how long devices stay signed in.";

    ADMIN_RULES: bool = "sign_in.administrators.enforce" {
        "Rules for administrators' passwords",
        "Applies the rules below when an administrator chooses a password.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    ADMIN_LENGTH: u16 = "sign_in.administrators.length" {
        "Shortest administrator password",
        "Long passwords protect better than unusual characters.",
        Kind::Number { min: 1, max: 128, unit: "characters", automatic: false },
        Fallback::Number(8),
    }
    ADMIN_UPPERCASE: bool = "sign_in.administrators.uppercase" {
        "Needs an uppercase letter",
        "For administrators.",
        Kind::Switch,
        Fallback::Switch(true),
    }
    ADMIN_LOWERCASE: bool = "sign_in.administrators.lowercase" {
        "Needs a lowercase letter",
        "For administrators.",
        Kind::Switch,
        Fallback::Switch(true),
    }
    ADMIN_NUMBER: bool = "sign_in.administrators.number" {
        "Needs a number",
        "For administrators.",
        Kind::Switch,
        Fallback::Switch(true),
    }
    ADMIN_SPECIAL: bool = "sign_in.administrators.special" {
        "Needs a special character",
        "For administrators.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    USER_RULES: bool = "sign_in.everyone.enforce" {
        "Rules for everyone's passwords",
        "Applies the rules below when anyone else chooses a password.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    USER_LENGTH: u16 = "sign_in.everyone.length" {
        "Shortest password",
        "For everyone who is not an administrator.",
        Kind::Number { min: 1, max: 128, unit: "characters", automatic: false },
        Fallback::Number(8),
    }
    USER_UPPERCASE: bool = "sign_in.everyone.uppercase" {
        "Needs an uppercase letter",
        "For everyone who is not an administrator.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    USER_LOWERCASE: bool = "sign_in.everyone.lowercase" {
        "Needs a lowercase letter",
        "For everyone who is not an administrator.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    USER_NUMBER: bool = "sign_in.everyone.number" {
        "Needs a number",
        "For everyone who is not an administrator.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    USER_SPECIAL: bool = "sign_in.everyone.special" {
        "Needs a special character",
        "For everyone who is not an administrator.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    PIN_SHORTEST: u16 = "sign_in.pin.shortest" {
        "Shortest PIN",
        "A PIN only works on a device that is already signed in.",
        Kind::Number { min: 4, max: 16, unit: "digits", automatic: false },
        Fallback::Number(4),
    }
    PIN_LONGEST: u16 = "sign_in.pin.longest" {
        "Longest PIN",
        "Televisions make long PINs tedious.",
        Kind::Number { min: 4, max: 16, unit: "digits", automatic: false },
        Fallback::Number(8),
    }
    PIN_NO_REPEATS: bool = "sign_in.pin.no_repeats" {
        "Refuse repeated digits",
        "Such as 1111.",
        Kind::Switch,
        Fallback::Switch(true),
    }
    PIN_REPEATS: u16 = "sign_in.pin.repeats" {
        "Same digit in a row",
        "How often a digit may follow itself when repeated digits are refused.",
        Kind::Number { min: 1, max: 15, unit: "times", automatic: false },
        Fallback::Number(2),
        level: Level::Advanced,
    }
    PIN_NO_SEQUENCES: bool = "sign_in.pin.no_sequences" {
        "Refuse sequences",
        "Such as 1234.",
        Kind::Switch,
        Fallback::Switch(true),
    }
    PIN_TRIES: u8 = "sign_in.pin.tries" {
        "Tries before a PIN is locked",
        "Counted for each device.",
        Kind::Number { min: 1, max: 10, unit: "tries", automatic: false },
        Fallback::Number(3),
    }
    PIN_LOCKED_MINUTES: u16 = "sign_in.pin.locked_minutes" {
        "Lock a PIN for",
        "The password still works meanwhile.",
        Kind::Number { min: 1, max: 1_440, unit: "minutes", automatic: false },
        Fallback::Number(5),
    }
    REMEMBER: bool = "sign_in.devices.remember" {
        "Suggest staying signed in",
        "What the sign-in form suggests. People can still choose.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    REMEMBER_DAYS: u16 = "sign_in.devices.days" {
        "Stay signed in for",
        "Counted from the last use of the device.",
        Kind::Number { min: 1, max: 365, unit: "days", automatic: false },
        Fallback::Number(30),
    }
}

pub(super) const RULES: &[Rule] = &[
    Rule {
        key: "sign_in.pin.longest",
        broken: |settings| {
            settings.get(&PIN_LONGEST) < settings.get(&PIN_SHORTEST)
        },
        message: "must not be shorter than the shortest PIN",
    },
    Rule {
        key: "sign_in.pin.repeats",
        broken: |settings| {
            settings.get(&PIN_NO_REPEATS)
                && settings.get(&PIN_REPEATS) >= settings.get(&PIN_SHORTEST)
        },
        message: "has to be less than the length of the shortest PIN",
    },
];
