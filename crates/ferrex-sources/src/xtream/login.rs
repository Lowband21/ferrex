//! The address of an account, and the two words that open it.

use crate::secret::Secret;
use std::fmt;
use url::Url;

/// Where an account is and how to get in.
///
/// The words are part of every address that the protocol uses. So no address
/// leaves this module but for a request, and [`Login::address`] has none.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    base: Url,
    user: Secret,
    password: Secret,
}

/// Why something is not a login.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadLogin {
    /// No web address, or one of another kind.
    #[error("this is not a web address")]
    Address,
    /// The user name or the password is missing.
    #[error("the user name or the password is missing")]
    Words,
}

impl Login {
    /// Takes what a provider hands out. That is often one long link with the
    /// words in it. They count where `user` or `password` is empty.
    pub fn new(
        address: &str,
        user: &str,
        password: &str,
    ) -> Result<Self, BadLogin> {
        let address = address.trim();
        let mut base = if address.contains("://") {
            Url::parse(address)
        } else {
            Url::parse(&format!("http://{address}"))
        }
        .map_err(|_| BadLogin::Address)?;
        let known = matches!(base.scheme(), "http" | "https");
        if !known || base.host_str().is_none_or(str::is_empty) {
            return Err(BadLogin::Address);
        }
        let word = |given: &str, name: &str| {
            let given = given.trim();
            let mut pairs = base.query_pairs();
            let found = if given.is_empty() {
                pairs
                    .find(|(key, _)| key == name)
                    .map(|(_, word)| word.into_owned())
            } else {
                Some(given.to_owned())
            };
            found.filter(|word| !word.is_empty()).ok_or(BadLogin::Words)
        };
        let user = Secret::new(word(user, "username")?);
        let password = Secret::new(word(password, "password")?);
        base.set_query(None);
        base.set_fragment(None);
        // These would go along with every request.
        base.set_username("").map_err(|()| BadLogin::Address)?;
        base.set_password(None).map_err(|()| BadLogin::Address)?;
        // `get.php` and its like are at the place that is meant.
        let path = base.path();
        let folder = if path.ends_with(".php") {
            path.rsplit_once('/').map_or("", |(folder, _)| folder)
        } else {
            path.trim_end_matches('/')
        };
        let folder = format!("{folder}/");
        base.set_path(&folder);
        Ok(Self {
            base,
            user,
            password,
        })
    }

    /// Where the account is, without the words. Safe to show and to store.
    pub fn address(&self) -> &Url {
        &self.base
    }

    /// The words, to seal them for storage or to keep them out of a log.
    pub fn words(&self) -> [&Secret; 2] {
        [&self.user, &self.password]
    }

    /// Whether an address has the user name or the password in it.
    pub fn is_in(&self, address: &str) -> bool {
        let Ok(url) = Url::parse(address) else {
            return false;
        };
        let words = self.words().map(Secret::reveal);
        // As they stand in a path.
        let coded = words.map(|word| {
            let mut url = self.base.clone();
            url.path_segments_mut().ok()?.push(word);
            url.path_segments()?.next_back().map(str::to_owned)
        });
        let is_coded = |part: &str| {
            coded.iter().flatten().any(|word| {
                let rest = part.strip_prefix(word.as_str());
                rest.is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with('.')
                })
            })
        };
        !url.username().is_empty()
            || url.path().split('/').any(is_coded)
            || url.query_pairs().any(|(_, word)| words.contains(&&*word))
    }

    /// The address that answers questions.
    pub(super) fn question(
        &self,
        action: Option<&str>,
        more: &[(&'static str, String)],
    ) -> Url {
        let mut url = self.base.clone();
        url.set_path(&format!("{}player_api.php", self.base.path()));
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("username", self.user.reveal());
        pairs.append_pair("password", self.password.reveal());
        if let Some(action) = action {
            pairs.append_pair("action", action);
        }
        pairs.extend_pairs(more);
        drop(pairs);
        url
    }

    /// Guide export with the same credentials and base path as the API.
    pub(super) fn xmltv(&self) -> Url {
        let mut url = self.question(None, &[]);
        url.set_path(&format!("{}xmltv.php", self.base.path()));
        url
    }

    /// The address of something to play, unless `key` or `container` is no
    /// name for a file.
    pub(super) fn media(
        &self,
        folder: &str,
        key: &str,
        container: &str,
    ) -> Option<Url> {
        let plain = |word: &str, longest| {
            let fits = |one: u8| {
                one.is_ascii_alphanumeric() || one == b'-' || one == b'_'
            };
            !word.is_empty() && word.len() <= longest && word.bytes().all(fits)
        };
        if !plain(key, 128) || !plain(container, 8) {
            return None;
        }
        let mut url = self.base.clone();
        url.path_segments_mut().ok()?.pop_if_empty().extend([
            folder,
            self.user.reveal(),
            self.password.reveal(),
            &format!("{key}.{container}"),
        ]);
        Some(url)
    }
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("address", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_read_however_it_was_handed_out() {
        let plain =
            Login::new("http://tv.example.org:8080", "ann", "s e/c").unwrap();
        for (address, user, password) in [
            ("tv.example.org:8080", " ann ", "s e/c"),
            ("http://tv.example.org:8080/", "ann", "s e/c"),
            (
                "http://tv.example.org:8080/get.php?username=ann&password=s%20e%2Fc&type=m3u_plus",
                "",
                "",
            ),
            (
                "http://tv.example.org:8080/player_api.php?username=bob",
                "ann",
                "s e/c",
            ),
            ("http://bob:x@tv.example.org:8080/#top", "ann", "s e/c"),
        ] {
            let read = Login::new(address, user, password);
            assert_eq!(read.as_ref(), Ok(&plain), "{address}");
        }
        let below =
            Login::new("https://example.org/tv/get.php", "a", "b").unwrap();
        assert_eq!(below.address().as_str(), "https://example.org/tv/");
        for (address, user, bad) in [
            ("ftp://example.org", "ann", BadLogin::Address),
            ("", "ann", BadLogin::Address),
            ("http://", "ann", BadLogin::Address),
            ("http://example.org", "", BadLogin::Words),
        ] {
            assert_eq!(Login::new(address, user, "x"), Err(bad), "{address}");
        }
    }

    #[test]
    fn the_words_are_in_requests_and_nowhere_else() {
        let login =
            Login::new("http://tv.example.org/tv/", "ann", "s e/c").unwrap();
        let url = login.media("movie", "7", "mkv").unwrap();
        assert_eq!(url.path(), "/tv/movie/ann/s%20e%2Fc/7.mkv");
        let more = [("category_id", "1&action=x".to_owned())];
        let url = login.question(Some("get_vod_streams"), &more);
        assert_eq!(url.path(), "/tv/player_api.php");
        let pairs: Vec<_> = url.query_pairs().collect();
        assert_eq!(pairs.len(), 4);
        assert_eq!(pairs[1].1, "s e/c");
        assert_eq!(pairs[3].1, "1&action=x");
        for shown in [format!("{login:?}"), login.address().to_string()] {
            assert!(
                !shown.contains("ann") && !shown.contains("s%20e"),
                "{shown}"
            );
        }
    }

    #[test]
    fn a_picture_does_not_give_the_login_away() {
        let login = Login::new("http://tv.example.org", "ann", "s e/c");
        let login = login.unwrap();
        for tells in [
            "http://tv.example.org/images/ann/s%20e%2Fc/7.jpg",
            "http://tv.example.org/images/s%20e%2Fc.jpg",
            "http://tv.example.org/image?id=7&password=s+e%2Fc",
            "http://ann@tv.example.org/7.jpg",
        ] {
            assert!(login.is_in(tells), "{tells}");
        }
        for plain in ["http://tv.example.org/annie/7.jpg?size=ann1", "", "x"] {
            assert!(!login.is_in(plain), "{plain}");
        }
    }

    #[test]
    fn a_key_cannot_lead_somewhere_else() {
        let login = Login::new("http://tv.example.org", "ann", "x").unwrap();
        for (key, container) in [
            ("../../admin", "mkv"),
            ("7?x=1", "mkv"),
            ("7/8", "mkv"),
            ("", "mkv"),
            ("7", ""),
            ("7", "mkv/../x"),
            ("7", "verylongone"),
        ] {
            assert_eq!(
                login.media("movie", key, container),
                None,
                "{key} {container}"
            );
        }
    }
}
