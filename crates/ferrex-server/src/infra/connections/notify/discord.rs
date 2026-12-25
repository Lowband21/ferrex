//! Messages into a channel of Discord:
//! <https://docs.discord.com/developers/resources/webhook#execute-webhook>.

use super::{Message, Target, within};
use crate::infra::connections::reach::{self, Answer, Failure};
use axum::http::StatusCode;
use chrono::SecondsFormat;
use ferrex_console::connections::Wish;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

/// What a message may have, with room for what has to be escaped.
const TITLE: usize = 256;
const TEXT: usize = 4_096;

const WHERE: &str = "Copy the address of a webhook from Discord. You find it \
    in the settings of a channel under Integrations";

/// Stands for the secret of a webhook.
const HIDDEN: &str = "...";

/// A message that Discord put into the channel.
#[derive(Deserialize)]
struct Sent {
    #[serde(rename = "id")]
    _id: String,
}

/// Why it did not.
#[derive(Deserialize)]
struct Refusal {
    code: u32,
}

/// The channel is a forum, which only has threads.
const NEEDS_A_THREAD: u32 = 220_001;

pub(super) fn check(target: &Target) -> Result<(), String> {
    let url = reach::web_address(&target.address)?;
    let path: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    match path.as_slice() {
        [.., "webhooks", number, secret]
            if number.bytes().all(|b| b.is_ascii_digit())
                && !number.is_empty()
                && !matches!(*secret, "" | HIDDEN) =>
        {
            Ok(())
        }
        _ => Err(WHERE.into()),
    }
}

/// The address without the part that lets anybody write into the channel.
pub(super) fn shown(address: &str) -> String {
    let Ok(mut url) = reach::web_address(address) else {
        return String::new();
    };
    let path = url.path().trim_end_matches('/').to_owned();
    let (known, _) = path.rsplit_once('/').unwrap_or_default();
    url.set_path(&format!("{known}/{HIDDEN}"));
    url.into()
}

pub(super) async fn send(
    target: &Target,
    message: &Message,
    link: Option<&str>,
) -> Result<(), Failure> {
    let mut url =
        reach::web_address(&target.address).map_err(Failure::lasting)?;
    // Without this, Discord does not say whether it took the message.
    url.query_pairs_mut().append_pair("wait", "true");
    let text = plain(&message.text);
    let whole = embed(message, &within(&text, TEXT), link);
    let mut answer = post(&url, &whole).await?;
    if answer.status == StatusCode::BAD_REQUEST
        && let Some(link) = link
    {
        // It takes no link to a name without a dot, such as `nas`, and no
        // message with one. In the text it takes any.
        let room = TEXT.saturating_sub(link.len() + 2);
        let text = format!("{}\n\n{link}", within(&text, room));
        answer = post(&url, &embed(message, &text, None)).await?;
    }
    if answer.status.is_success() {
        let sent = answer.read::<Sent>().is_some();
        return sent.then_some(()).ok_or_else(|| Failure::lasting(WHERE));
    }
    let code = answer.read::<Refusal>().map(|refusal| refusal.code);
    Err(match answer.status.as_u16() {
        400 if code == Some(NEEDS_A_THREAD) => Failure::lasting(
            "This webhook belongs to a forum. Use one of an ordinary \
             channel, or add ?thread_id= and the number of a thread to its \
             address",
        ),
        401 | 404 => Failure::lasting(
            "Discord does not know this webhook any more. Make a new one \
             there and enter its address",
        ),
        _ => answer.unexpected(),
    })
}

/// What people see in the channel. Its title opens the link.
fn embed(message: &Message, text: &str, link: Option<&str>) -> Value {
    let color = match message.what {
        _ if message.urgent => 0xd9_4f_4f,
        Some(Wish::Well) => 0x4f_a8_6b,
        _ => 0x6b_7a_90,
    };
    let mut embed = json!({
        "title": within(&plain(&message.title), TITLE),
        "description": text,
        "color": color,
        "timestamp": message.at.to_rfc3339_opts(SecondsFormat::Secs, true),
    });
    if let Some(link) = link {
        embed["url"] = link.into();
    }
    embed
}

async fn post(url: &Url, embed: &Value) -> Result<Answer, Failure> {
    let body = json!({
        "username": "Ferrex",
        "embeds": [embed],
        // A film may be called @everyone.
        "allowed_mentions": {"parse": []},
    });
    let request = reach::client().post(url.clone()).json(&body);
    reach::send(request, reach::SHORT).await
}

/// Names are not meant to be formatted.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        if "\\*_~`|>#[]<".contains(letter) {
            out.push('\\');
        }
        out.push(letter);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_address_of_a_webhook_will_do() {
        let target = |address: &str| Target {
            name: "Channel".into(),
            by: ferrex_console::connections::By::Discord,
            address: address.into(),
            user: String::new(),
            password: String::new(),
            from: String::new(),
            to: Vec::new(),
            wants: [].into(),
        };
        for right in [
            "https://discord.com/api/webhooks/12/a-B_c",
            "https://discord.com/api/v10/webhooks/12/abc?thread_id=3",
        ] {
            assert_eq!(check(&target(right)), Ok(()), "{right}");
        }
        for wrong in [
            "https://discord.com/channels/12/34",
            "https://discord.com/api/webhooks/12",
            "https://discord.com/api/webhooks/12/",
            &shown("https://discord.com/api/webhooks/12/abc?thread_id=3"),
        ] {
            assert!(check(&target(wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_name_is_not_formatted() {
        assert_eq!(
            plain("*batteries not included"),
            "\\*batteries not included"
        );
    }
}
