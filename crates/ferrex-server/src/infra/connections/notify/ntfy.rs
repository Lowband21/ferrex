//! Messages to a topic of ntfy, whose app shows them on a phone.
//!
//! They are sent as JSON, because headers cannot have every letter:
//! <https://docs.ntfy.sh/publish/#publish-as-json>.

use super::{Message, Target, signed_in, within};
use crate::infra::connections::reach::{self, Failure};
use ferrex_console::connections::Wish;
use serde::{Deserialize, Serialize};
use url::Url;

/// A longer message arrives as a file, which nobody opens on a phone.
const LONGEST: usize = 4_096;

#[derive(Serialize)]
struct Body<'a> {
    topic: &'a str,
    title: String,
    message: String,
    priority: u8,
    tags: [&'static str; 1],
    #[serde(skip_serializing_if = "Option::is_none")]
    click: Option<&'a str>,
}

/// What ntfy says about a message that it took.
#[derive(Deserialize)]
struct Receipt {
    event: String,
}

pub(super) fn check(target: &Target) -> Result<(), String> {
    place(&target.address).map(drop)
}

/// The server and the topic of an address such as `https://ntfy.sh/a-topic`.
fn place(address: &str) -> Result<(Url, String), String> {
    let mut url = reach::web_address(address)?;
    let topic = url.path().trim_matches('/').to_owned();
    if topic.is_empty() {
        return Err("Its address has to end with a topic, as in \
                    https://ntfy.sh/a-topic-that-nobody-guesses"
            .into());
    }
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    if topic.len() > 64 || !topic.chars().all(fits) {
        return Err("A topic has at most 64 letters, digits, - and _".into());
    }
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok((url, topic))
}

pub(super) async fn send(
    target: &Target,
    message: &Message,
    link: Option<&str>,
) -> Result<(), Failure> {
    let (server, topic) = place(&target.address).map_err(Failure::lasting)?;
    let body = Body {
        topic: &topic,
        title: within(&message.title, 250),
        message: within(&message.text, LONGEST),
        priority: match message.what {
            _ if message.urgent => 4,
            // Good news can wait until somebody looks.
            Some(Wish::Well) => 2,
            _ => 3,
        },
        tags: [message.sign()],
        click: link,
    };
    let request = reach::client().post(server).json(&body);
    let request = signed_in(request, target);
    let answer = reach::send(request, reach::SHORT).await?;
    if answer.status.is_success() {
        let receipt = answer.read::<Receipt>();
        if receipt.is_some_and(|receipt| receipt.event == "message") {
            return Ok(());
        }
        return Err(Failure::lasting(
            "What answers there is not ntfy. Check the address",
        ));
    }
    let nobody = target.password.is_empty();
    Err(match answer.status.as_u16() {
        401 | 403 if nobody => Failure::lasting(
            "Only some people may write to this topic. Enter a name and a \
             password, or an access token",
        ),
        401 => Failure::lasting(
            "ntfy does not accept the name and the password, or the token",
        ),
        403 => Failure::lasting("This account may not write to the topic"),
        _ => answer.unexpected(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_server_and_a_topic() {
        let read = |text: &str| {
            place(text).map(|(url, topic)| (url.to_string(), topic))
        };
        let public = ("https://ntfy.sh/".to_owned(), "a_b-1".to_owned());
        assert_eq!(read("https://ntfy.sh/a_b-1/").unwrap(), public);
        let home = ("http://nas:8080/".to_owned(), "a".to_owned());
        assert_eq!(read("nas:8080/a").unwrap(), home);
        for wrong in ["https://ntfy.sh", "https://ntfy.sh/a/b", "nas/a%20b"] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }
}
