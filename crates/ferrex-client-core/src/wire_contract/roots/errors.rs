//! The body of every `AppError` refusal (refutation B3), classified with its
//! status and `Retry-After`. The bytes come from `server.rs`, which builds
//! them with the server's own constructors; ferrex-server's
//! `client_core_classifies_what_app_error_writes` checks that against the
//! real `AppError`.
use crate::{
    response::{ResponseError, classify},
    server::{Answer, app_error},
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::api::types::catalog_indices::CATALOG_INDEX_PREPARING;

pub(super) fn root() -> Root {
    Root {
        name: "errors",
        what: "every AppError refusal, ApiErrorBody (response::classify)",
        fixtures,
        decode,
        enums: Vec::new,
        refused: &[],
        checked: &[],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

fn decode(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<String, ResponseError> {
    Ok(format!("{:#?}\n", classify(status, retry_after, body)))
}

fn fixture(
    name: &'static str,
    answer: Answer,
    retry_after: Option<&'static str>,
) -> Fixture {
    assert_eq!(answer.retry_after.as_deref(), retry_after, "{name}");
    Fixture {
        name,
        status: answer.status,
        retry_after,
        body: serde_json::from_slice(&answer.body)
            .expect("an AppError body is JSON"),
    }
}

fn fixtures() -> Vec<Fixture> {
    vec![
        fixture("reason_token", app_error(409, "index_changed"), None),
        fixture("reason_prose", app_error(404, "Media not found"), None),
        fixture(
            "catalog_index_preparing",
            app_error(409, CATALOG_INDEX_PREPARING),
            Some("1"),
        ),
    ]
}
