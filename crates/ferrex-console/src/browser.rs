//! How a browser signs in.
//!
//! An app keeps the tokens of its sign-in. A browser gets them as cookies
//! that no script can read, so that its pictures and downloads are allowed as
//! well and a mistake in a page cannot give them away.

use crate::access::Access;
use serde::{Deserialize, Serialize};

/// Signs in with a [`Login`]. The answer is a [`Person`].
pub const LOGIN: &str = "/api/v1/auth/browser/login";
/// Goes on with a sign-in that has run out. The answer is a [`Person`].
pub const GO_ON: &str = "/api/v1/auth/browser/refresh";
/// Tells the [`Person`] who is signed in. Deleting it signs them out.
pub const SESSION: &str = "/api/v1/auth/browser/session";

/// Current sign-in methods and changes to the signed-in account.
pub const SECURITY: &str = "/api/v1/auth/security";
/// Request a short-lived authenticator enrollment.
pub const ENROLL: &str = "/api/v1/auth/security/enroll";
/// Whether this server offers federated sign-in.
pub const PROVIDER: &str = "/api/v1/auth/oidc";
/// Start a browser sign-in.
pub const OIDC_LOGIN: &str = "/api/v1/auth/oidc/login";
/// Start linking the signed-in account.
pub const OIDC_LINK: &str = "/api/v1/auth/oidc/link";
/// Start a player sign-in in an external browser.
pub const OIDC_PLAYER: &str = "/api/v1/auth/oidc/player";
/// The exact return address registered with the provider.
pub const OIDC_CALLBACK: &str = "/api/v1/auth/oidc/callback";

/// The header of every request that our own pages make.
///
/// Cookies are sent to all programs on the same machine, and along with
/// everything that the pages of those programs ask of us. They cannot add
/// this header, so nothing is changed without it.
pub const OURS: &str = "x-ferrex-console";

/// A name and a password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// The name of the account.
    pub username: String,
    /// Its password.
    pub password: String,
    /// A current authenticator code or one unused recovery code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub two_factor_code: Option<String>,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// Who is signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// What they are called.
    pub name: String,
    /// What they may do on the server.
    pub access: Access,
}

/// Browsers by what is in their names for themselves. Most of them claim to
/// be others as well, so the first one that fits counts.
const BROWSERS: [(&str, &str); 11] = [
    ("Edg/", "Edge"),
    ("EdgA/", "Edge"),
    ("EdgiOS/", "Edge"),
    ("OPR/", "Opera"),
    ("SamsungBrowser/", "Samsung Internet"),
    ("Vivaldi/", "Vivaldi"),
    ("FxiOS/", "Firefox"),
    ("Firefox/", "Firefox"),
    ("CriOS/", "Chrome"),
    ("Chrome/", "Chrome"),
    ("Safari/", "Safari"),
];

/// What browsers run on, by the same names: for people, and as a platform.
const SYSTEMS: [(&str, &str, &str); 7] = [
    ("iPhone", "iPhone", "ios"),
    ("iPad", "iPad", "ios"),
    ("Android", "Android", "android"),
    ("Windows", "Windows", "windows"),
    ("CrOS", "ChromeOS", "chromeos"),
    ("Macintosh", "Mac", "macos"),
    ("Linux", "Linux", "linux"),
];

/// Whether something calls itself the way that all browsers do.
fn is_browser(agent: &str) -> bool {
    agent.starts_with("Mozilla/")
}

fn system(agent: &str) -> Option<(&'static str, &'static str)> {
    let mut all = SYSTEMS.into_iter();
    let found = all.find(|(sign, ..)| agent.contains(sign))?;
    Some((found.1, found.2))
}

/// What to call a program that says about itself that it is `agent`, as in
/// `Firefox on Linux`.
pub fn program(agent: &str) -> String {
    if !is_browser(agent) {
        // A name, its version and what else it wants to tell.
        let name = agent.split('/').next().unwrap_or_default().trim();
        return if name.is_empty() { UNNAMED } else { name }.into();
    }
    let mut all = BROWSERS.into_iter();
    let name = all.find(|(sign, _)| agent.contains(sign));
    let name = name.map_or("Browser", |(_, name)| name);
    match system(agent) {
        Some((system, _)) => format!("{name} on {system}"),
        None => name.into(),
    }
}

/// What to call a program that says nothing about itself.
pub const UNNAMED: &str = "Unknown app";

/// The platform that a browser runs on, if it says so.
pub fn platform(agent: &str) -> Option<&'static str> {
    let found = is_browser(agent).then(|| system(agent)).flatten();
    found.map(|(_, platform)| platform)
}

/// The name of a device on record. A browser has none, so there is what it
/// says about itself, which nobody wants to read.
pub fn device(noted: &str) -> String {
    if is_browser(noted) {
        program(noted)
    } else {
        noted.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_has_a_name_that_people_know() {
        let apple = "AppleWebKit/605.1.15 (KHTML, like Gecko)";
        let chrome = "AppleWebKit/537.36 (KHTML, like Gecko) \
                      Chrome/143.0.0.0";
        for (agent, name, platform) in [
            (
                "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 \
                 Firefox/146.0"
                    .to_owned(),
                "Firefox on Linux",
                Some("linux"),
            ),
            (
                format!(
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) {chrome} \
                     Safari/537.36"
                ),
                "Chrome on Windows",
                Some("windows"),
            ),
            (
                format!(
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) {chrome} \
                     Safari/537.36 Edg/143.0.0.0"
                ),
                "Edge on Windows",
                Some("windows"),
            ),
            (
                format!(
                    "Mozilla/5.0 (Linux; Android 10; K) {chrome} Mobile \
                     Safari/537.36"
                ),
                "Chrome on Android",
                Some("android"),
            ),
            (
                format!(
                    "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) \
                     {apple} Version/18.5 Mobile/15E148 Safari/604.1"
                ),
                "Safari on iPhone",
                Some("ios"),
            ),
            (
                format!(
                    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) {apple} \
                     Version/18.5 Safari/605.1.15"
                ),
                "Safari on Mac",
                Some("macos"),
            ),
            ("Mozilla/5.0 (compatible)".into(), "Browser", None),
        ] {
            assert_eq!(program(&agent), name, "{agent}");
            assert_eq!(super::platform(&agent), platform, "{agent}");
            assert_eq!(device(&agent), name, "{agent}");
        }
    }

    #[test]
    fn another_program_has_the_name_that_it_gives() {
        for (agent, name) in [
            ("curl/8.17.0", "curl"),
            ("Ferrex test", "Ferrex test"),
            ("Kodi/21.2 (Linux; Android 11)", "Kodi"),
            ("/8.17.0", UNNAMED),
            ("", UNNAMED),
        ] {
            assert_eq!(program(agent), name);
            assert_eq!(super::platform(agent), None);
        }
        // Somebody chose this name for their television.
        assert_eq!(device("TV/Living room"), "TV/Living room");
    }
}
