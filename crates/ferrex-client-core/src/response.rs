//! Response envelopes: the `ApiResponse` of a success and the server's
//! `ApiErrorBody` for everything its `AppError` answers.
//!
//! What the server sends when it refuses (ferrex-server `infra/errors.rs`,
//! `AppError::into_response`, and `infra/http_app.rs`):
//! - Every `AppError` answers `ApiErrorBody::new(status, message)`. Its
//!   reason is in `error.message`: a machine token such as `index_changed`,
//!   or prose. It sets no `error.code`, no retry hint and no `Retry-After`.
//! - The one exception is a 409 whose message is `catalog_index_preparing`.
//!   It answers `ApiErrorBody::catalog_index_preparing()`, which sets
//!   `error.code` too, with `Retry-After: 1`.
//! - The rate limiter answers 429 with an empty body and, when it names a
//!   wait, `Retry-After` in seconds.
//! - Other handlers (the watch handlers) answer plain text, and proxies their
//!   own pages. Those are classified by status alone.
//!
//! Hosts pass the `Retry-After` header in as they received it; this crate
//! reads no other header.
use ferrex_api_types::api::types::{
    ApiErrorBody, ApiErrorDetail, ApiResponse,
    catalog_indices::{
        CATALOG_INDEX_PREPARING, CATALOG_INDEX_RETRY_AFTER_SECONDS,
    },
};
use serde::de::DeserializeOwned;

/// The most bytes of an error body that are read for its reason. Larger
/// error bodies are classified by their status alone.
pub const ERROR_BODY_MAX_BYTES: usize = 64 * 1024;

/// The longest wait a `Retry-After` hint is read as: one day, the longest
/// window of the server's default rate-limit rules (device registration,
/// ferrex-model `rate_limit.rs`). Retrying before the limiter's wait is over
/// counts as another violation, so the bound is no shorter than any wait the
/// server gives. It only keeps a broken value from overflowing a host's timer.
pub const RETRY_AFTER_MAX_SECONDS: u64 = 24 * 60 * 60;

/// Why a response cannot be used.
///
/// It never carries the server's message or body, which can name private
/// media. `code` is the server's reason token when it sent one: `error.code`
/// if set, otherwise `error.message` when that is a token, because the
/// server's `AppError` writes its reason there. Prose never becomes a code.
/// Each endpoint documents the codes it answers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResponseError {
    /// HTTP 409 `catalog_index_preparing`, exactly as the server sends it:
    /// ask again after `retry_after_seconds`, which is always
    /// [`CATALOG_INDEX_RETRY_AFTER_SECONDS`]. A 409 that names this reason
    /// but differs in any part of the body or `Retry-After` is a
    /// [`Self::Conflict`] with no code.
    #[error("the server is still preparing this response")]
    Preparing {
        /// Always [`CATALOG_INDEX_RETRY_AFTER_SECONDS`].
        retry_after_seconds: u64,
    },
    /// HTTP 401.
    #[error("the session is no longer signed in")]
    Unauthorized,
    /// HTTP 403.
    #[error("this account may not read this")]
    Forbidden,
    /// HTTP 404. With no code, the route itself may be missing (an older
    /// server).
    #[error("not found")]
    NotFound {
        /// The server's reason token, if it sent one.
        code: Option<String>,
    },
    /// Any other HTTP 409: the server refused because state changed or it
    /// cannot serve this request. Branch on `code`. Retry unchanged only for
    /// a code the endpoint documents as retryable, never for an unknown code
    /// or none.
    #[error("the server refused the request in its current state")]
    Conflict {
        /// The server's reason token, if it sent one.
        code: Option<String>,
    },
    /// HTTP 429 or 503.
    #[error("the server is busy")]
    Busy {
        /// The response's `Retry-After` in seconds, clamped to
        /// `1..=`[`RETRY_AFTER_MAX_SECONDS`]. None when the header was
        /// absent or not a number of seconds (an HTTP date is not read: this
        /// crate has no clock). The server's own bodies never carry a hint.
        retry_after_seconds: Option<u64>,
    },
    /// Any other refusal, or a status no endpoint answers with.
    #[error("the server refused the request (HTTP {status})")]
    Rejected {
        /// The HTTP status.
        status: u16,
        /// The server's reason token, if it sent one.
        code: Option<String>,
    },
    /// HTTP 5xx other than 503.
    #[error("the server failed (HTTP {status})")]
    ServerFailure {
        /// The HTTP status.
        status: u16,
    },
    /// A success larger than the endpoint's bound.
    #[error("the response is larger than this client reads")]
    TooLarge,
    /// A success whose body is not a valid response of the endpoint.
    #[error("the response could not be read")]
    Malformed,
}

/// The `data` of a success envelope, or why the response cannot be used.
///
/// `retry_after` is the response's `Retry-After` header as the host received
/// it, or None.
pub fn decode<T: DeserializeOwned>(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
    max_bytes: usize,
) -> Result<T, ResponseError> {
    if !(200..300).contains(&status) {
        return Err(classify(status, retry_after, body));
    }
    if body.len() > max_bytes {
        return Err(ResponseError::TooLarge);
    }
    match serde_json::from_slice::<ApiResponse<T>>(body) {
        Ok(ApiResponse {
            status,
            data: Some(data),
            ..
        }) if status == "success" => Ok(data),
        _ => Err(ResponseError::Malformed),
    }
}

/// The `data` of a success envelope as JSON, for a decoder that adjusts it
/// before the server's type reads it (its response tolerance, which lives
/// here rather than in ferrex-api-types, whose Deserialize impls the server
/// shares). None when `data` is null or absent, which some endpoints answer
/// for "nothing" (Android reads those with `allowNullData`).
pub(crate) fn decode_json(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
    max_bytes: usize,
) -> Result<Option<serde_json::Value>, ResponseError> {
    if !(200..300).contains(&status) {
        return Err(classify(status, retry_after, body));
    }
    if body.len() > max_bytes {
        return Err(ResponseError::TooLarge);
    }
    match serde_json::from_slice::<ApiResponse<serde_json::Value>>(body) {
        Ok(ApiResponse { status, data, .. }) if status == "success" => {
            Ok(data.filter(|data| !data.is_null()))
        }
        _ => Err(ResponseError::Malformed),
    }
}

/// Classify a non-success response by its status, its `Retry-After` header
/// and, when the body is the server's `ApiErrorBody` for this status, its
/// reason.
pub fn classify(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> ResponseError {
    let detail = (body.len() <= ERROR_BODY_MAX_BYTES)
        .then(|| serde_json::from_slice::<ApiErrorBody>(body).ok())
        .flatten()
        .map(|body| body.error)
        // AppError always writes the response's own status here; a body that
        // disagrees did not come from it for this response.
        .filter(|detail| detail.status == status);
    let code = detail
        .as_ref()
        .map(|detail| detail.code.as_deref().unwrap_or(&detail.message))
        .filter(|reason| reason_token(reason))
        .map(str::to_owned);
    match status {
        401 => ResponseError::Unauthorized,
        403 => ResponseError::Forbidden,
        404 => ResponseError::NotFound { code },
        409 if code.as_deref() == Some(CATALOG_INDEX_PREPARING) => {
            if detail.is_some_and(|detail| preparing(&detail, retry_after)) {
                ResponseError::Preparing {
                    retry_after_seconds: CATALOG_INDEX_RETRY_AFTER_SECONDS,
                }
            } else {
                // Never hand a host the token it would retry on.
                ResponseError::Conflict { code: None }
            }
        }
        409 => ResponseError::Conflict { code },
        429 | 503 => ResponseError::Busy {
            retry_after_seconds: retry_after.and_then(delay_seconds),
        },
        500..=599 => ResponseError::ServerFailure { status },
        _ => ResponseError::Rejected { status, code },
    }
}

/// The server's preparing answer and nothing else: the body
/// `ApiErrorBody::catalog_index_preparing()` writes and the `Retry-After`
/// `AppError::into_response` sets with it, compared as received. This is at
/// least as strict as the clients it replaces: Android's `classifyIndexError`
/// requires the code, the message, the body's retry value and the header
/// `"1"`; the desktop's `HistoryError::http` requires the code,
/// `error.status` and the retry value.
fn preparing(detail: &ApiErrorDetail, retry_after: Option<&str>) -> bool {
    *detail == ApiErrorBody::catalog_index_preparing().error
        && retry_after
            == Some(CATALOG_INDEX_RETRY_AFTER_SECONDS.to_string().as_str())
}

/// `Retry-After` as delay-seconds (RFC 9110 10.2.3), clamped to
/// `1..=RETRY_AFTER_MAX_SECONDS`. An HTTP date, or anything other than
/// digits, is no hint.
fn delay_seconds(header: &str) -> Option<u64> {
    let digits = header.trim_matches([' ', '\t']);
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(
        || {
            digits
                .parse::<u64>()
                .unwrap_or(u64::MAX)
                .clamp(1, RETRY_AFTER_MAX_SECONDS)
        },
    )
}

/// A machine token such as `index_changed`: a lowercase letter, then
/// lowercase letters, digits and underscores, with at least one underscore
/// and at most 64 bytes. Every reason token the server writes has that
/// shape; prose (sentences, titles, paths, single words) does not.
fn reason_token(reason: &str) -> bool {
    (1..=64).contains(&reason.len())
        && reason.starts_with(|c: char| c.is_ascii_lowercase())
        && reason.contains('_')
        && reason
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Answer, app_error, rate_limited};

    fn conflict(code: &str) -> ResponseError {
        ResponseError::Conflict {
            code: Some(code.into()),
        }
    }

    #[test]
    fn the_servers_reasons_reach_the_host_as_codes() {
        let preparing = ResponseError::Preparing {
            retry_after_seconds: CATALOG_INDEX_RETRY_AFTER_SECONDS,
        };
        let cases = [
            // Every refusal of the catalog index endpoint
            // (ferrex-core repositories/indices/catalog.rs and indices.rs,
            // ferrex-server handlers/media/catalog_indices.rs).
            (app_error(409, CATALOG_INDEX_PREPARING), preparing),
            (
                app_error(409, "index_upgrade_required"),
                conflict("index_upgrade_required"),
            ),
            (app_error(409, "index_changed"), conflict("index_changed")),
            (
                app_error(409, "index_account_changed"),
                conflict("index_account_changed"),
            ),
            (
                app_error(409, "catalog_authority_changed"),
                conflict("catalog_authority_changed"),
            ),
            (
                app_error(409, "catalog_index_changed"),
                conflict("catalog_index_changed"),
            ),
            (
                app_error(409, "catalog_index_changed_or_timeout"),
                conflict("catalog_index_changed_or_timeout"),
            ),
            (
                app_error(409, "catalog_index_timeout"),
                conflict("catalog_index_timeout"),
            ),
            (
                app_error(400, "nil index request id"),
                ResponseError::Rejected {
                    status: 400,
                    code: None,
                },
            ),
            (
                app_error(404, "index_scope_unavailable"),
                ResponseError::NotFound {
                    code: Some("index_scope_unavailable".into()),
                },
            ),
            // An older server without the route: axum's empty 404.
            (
                Answer {
                    status: 404,
                    retry_after: None,
                    body: Vec::new(),
                },
                ResponseError::NotFound { code: None },
            ),
            // Other families' reasons keep their status's variant.
            (
                app_error(400, "invalid_media_reference_request"),
                ResponseError::Rejected {
                    status: 400,
                    code: Some("invalid_media_reference_request".into()),
                },
            ),
            (
                app_error(401, "session_unavailable"),
                ResponseError::Unauthorized,
            ),
            (
                app_error(403, "device_registration_required_or_ineligible"),
                ResponseError::Forbidden,
            ),
            (
                app_error(503, "serialization_failure"),
                ResponseError::Busy {
                    retry_after_seconds: None,
                },
            ),
            (
                app_error(429, "capacity_exceeded"),
                ResponseError::Busy {
                    retry_after_seconds: None,
                },
            ),
            (
                app_error(500, "media_card_result_shape"),
                ResponseError::ServerFailure { status: 500 },
            ),
            (
                app_error(410, "Discovery retired"),
                ResponseError::Rejected {
                    status: 410,
                    code: None,
                },
            ),
        ];
        for (answer, expected) in cases {
            assert_eq!(answer.classify(), expected, "{answer:?}");
            assert_eq!(answer.decode(), Err(expected));
        }
    }

    #[test]
    fn prose_never_becomes_a_code() {
        for (answer, expected) in [
            (
                app_error(400, "Private Movie Title (2024)"),
                ResponseError::Rejected {
                    status: 400,
                    code: None,
                },
            ),
            (
                app_error(404, "Media not found"),
                ResponseError::NotFound { code: None },
            ),
            // A lone word, as MediaError::NotFound("user") answers.
            (
                app_error(404, "user"),
                ResponseError::NotFound { code: None },
            ),
            (
                app_error(404, "/srv/media/private_title.mkv"),
                ResponseError::NotFound { code: None },
            ),
            (
                app_error(409, "Revision changed"),
                ResponseError::Conflict { code: None },
            ),
            // A token followed by prose is not a token (handlers/media/
            // catalog_indices.rs, the media reference size refusal).
            (
                app_error(
                    400,
                    "media_reference_response_too_large; request fewer identities",
                ),
                ResponseError::Rejected {
                    status: 400,
                    code: None,
                },
            ),
            (
                app_error(409, &"a_".repeat(33)),
                ResponseError::Conflict { code: None },
            ),
            // Text bodies and proxy pages are judged by status alone.
            (
                Answer {
                    status: 404,
                    retry_after: None,
                    body: b"Media not found".to_vec(),
                },
                ResponseError::NotFound { code: None },
            ),
            (
                Answer {
                    status: 502,
                    retry_after: None,
                    body: b"<html>index_changed</html>".to_vec(),
                },
                ResponseError::ServerFailure { status: 502 },
            ),
            (
                Answer {
                    status: 304,
                    retry_after: None,
                    body: Vec::new(),
                },
                ResponseError::Rejected {
                    status: 304,
                    code: None,
                },
            ),
        ] {
            assert_eq!(answer.classify(), expected, "{answer:?}");
        }
        // A body whose status is not the response's is not this response's
        // AppError body: the 400 below carries the server's 409 body.
        let mut moved = app_error(409, "index_changed");
        moved.status = 400;
        assert_eq!(
            moved.classify(),
            ResponseError::Rejected {
                status: 400,
                code: None
            }
        );
        // The server answers its preparing text under another status as an
        // ordinary reason (its own errors.rs test pins these bytes).
        assert_eq!(
            app_error(400, CATALOG_INDEX_PREPARING).classify(),
            ResponseError::Rejected {
                status: 400,
                code: Some(CATALOG_INDEX_PREPARING.into())
            }
        );
    }

    #[test]
    fn preparing_is_only_the_servers_exact_answer() {
        let exact = app_error(409, CATALOG_INDEX_PREPARING);
        assert_eq!(
            exact.classify(),
            ResponseError::Preparing {
                retry_after_seconds: 1
            }
        );
        // Each near miss differs from the server's answer in one part.
        let header = |value: Option<&str>| Answer {
            retry_after: value.map(str::to_owned),
            ..exact.clone()
        };
        let body = |edit: fn(&mut ApiErrorDetail)| {
            let mut body = ApiErrorBody::catalog_index_preparing();
            edit(&mut body.error);
            Answer {
                body: serde_json::to_vec(&body).unwrap(),
                ..exact.clone()
            }
        };
        let mut padded = exact.clone();
        padded.body.resize(ERROR_BODY_MAX_BYTES + 1, b' ');
        for (name, answer) in [
            ("no header", header(None)),
            ("header 0", header(Some("0"))),
            ("header 2", header(Some("2"))),
            ("header 01", header(Some("01"))),
            ("header padded", header(Some(" 1"))),
            ("header date", header(Some("Wed, 21 Oct 2026 07:28:00 GMT"))),
            ("no body hint", body(|e| e.retry_after_seconds = None)),
            ("body hint 0", body(|e| e.retry_after_seconds = Some(0))),
            (
                "body hint max",
                body(|e| e.retry_after_seconds = Some(u64::MAX)),
            ),
            ("no code", body(|e| e.code = None)),
            (
                "other message",
                body(|e| e.message = "index_changed".into()),
            ),
            ("body status", body(|e| e.status = 400)),
            ("oversized body", padded),
        ] {
            assert_eq!(
                answer.classify(),
                ResponseError::Conflict { code: None },
                "{name}"
            );
        }
        // `error.code` names the reason when set, whatever the message says.
        assert_eq!(
            body(|e| e.code = Some("index_changed".into())).classify(),
            conflict("index_changed")
        );
    }

    #[test]
    fn busy_reads_retry_after_seconds_within_bounds() {
        let busy = |seconds| ResponseError::Busy {
            retry_after_seconds: seconds,
        };
        assert_eq!(rate_limited(Some(30)).classify(), busy(Some(30)));
        assert_eq!(rate_limited(None).classify(), busy(None));
        assert_eq!(rate_limited(Some(0)).classify(), busy(Some(1)));
        assert_eq!(
            rate_limited(Some(86_400)).classify(),
            busy(Some(RETRY_AFTER_MAX_SECONDS))
        );
        assert_eq!(
            rate_limited(Some(u64::MAX)).classify(),
            busy(Some(RETRY_AFTER_MAX_SECONDS))
        );
        for (header, expected) in [
            (" 7 ", Some(7)),
            ("99999999999999999999999", Some(RETRY_AFTER_MAX_SECONDS)),
            ("", None),
            ("+7", None),
            ("-7", None),
            ("7.5", None),
            ("Wed, 21 Oct 2026 07:28:00 GMT", None),
        ] {
            assert_eq!(
                classify(429, Some(header), b""),
                busy(expected),
                "{header:?}"
            );
        }
        // A 503 reads the same header.
        assert_eq!(
            Answer {
                retry_after: Some("5".into()),
                ..app_error(503, "serialization_failure")
            }
            .classify(),
            busy(Some(5))
        );
    }

    #[test]
    fn success_needs_the_success_envelope() {
        let ok = br#"{"status":"success","data":[1,2]}"#;
        assert_eq!(decode::<Vec<u8>>(200, None, ok, 1 << 20), Ok(vec![1, 2]));
        assert_eq!(
            decode::<Vec<u8>>(200, None, ok, ok.len() - 1),
            Err(ResponseError::TooLarge)
        );
        for body in [
            &br#"{"status":"error","data":[1]}"#[..],
            br#"{"status":"success"}"#,
            br#"{"status":"success","data":"x"}"#,
            br#"[1,2]"#,
            br#"{"error":{"message":"m","status":500}}"#,
            b"",
            b"\xff\xfe",
        ] {
            assert_eq!(
                decode::<Vec<u8>>(200, None, body, 1 << 20),
                Err(ResponseError::Malformed),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
    }
}
