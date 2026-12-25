//! Messages as JSON for any other program.

use super::{Message, Target, signed_in};
use crate::infra::connections::reach::{self, Failure};
use chrono::SecondsFormat;
use serde_json::json;

pub(super) async fn send(
    target: &Target,
    message: &Message,
    link: Option<&str>,
) -> Result<(), Failure> {
    let url = reach::web_address(&target.address).map_err(Failure::lasting)?;
    // Others rely on these names, so they only ever become more.
    let event = match message.what {
        Some(what) => json!(what),
        None => json!("test"),
    };
    let body = json!({
        "event": event,
        "title": message.title,
        "text": message.text,
        "urgent": message.urgent,
        "at": message.at.to_rfc3339_opts(SecondsFormat::Secs, true),
        "about": message.about,
        "link": link,
    });
    let request = signed_in(reach::client().post(url).json(&body), target);
    let answer = reach::send(request, reach::SHORT).await?;
    if answer.status.is_success() {
        return Ok(());
    }
    Err(answer.unexpected())
}
