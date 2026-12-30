//! Only constants chosen by the protocol implementation become XML names.
//! All text, including track titles and identifiers, is escaped as data.
use super::*;
use std::fmt::Write;

fn escaped(value: &str, into: &mut String) {
    for c in value.chars() {
        match c {
            '&' => into.push_str("&amp;"),
            '<' => into.push_str("&lt;"),
            '>' => into.push_str("&gt;"),
            '"' => into.push_str("&quot;"),
            '\'' => into.push_str("&apos;"),
            '\n' | '\t' | '\r' => into.push(c),
            '\u{fffe}' | '\u{ffff}' => {}
            _ if !c.is_control() => into.push(c),
            _ => {}
        }
    }
}

fn xml(name: &str, value: &Value, into: &mut String) {
    if let Value::Array(values) = value {
        for entry in values {
            xml(name, entry, into);
        }
        return;
    }
    if value.is_null() {
        return;
    }
    let _ = write!(into, "<{name}");
    if name == "subsonic-response" {
        into.push_str(" xmlns=\"http://subsonic.org/restapi\"");
    }
    let mut nested = false;
    if let Some(fields) = value.as_object() {
        for (key, v) in fields {
            if v.is_null() {
                continue;
            }
            if v.is_array()
                || v.is_object()
                || matches!(key.as_str(), "value" | "versions")
            {
                nested = true;
                continue;
            }
            let _ = write!(into, " {key}=\"");
            if let Some(text) = v.as_str() {
                escaped(text, into);
            } else {
                let _ = write!(into, "{v}");
            }
            into.push('"');
        }
        if !nested {
            into.push_str("/>");
            return;
        }
        into.push('>');
        for (key, v) in fields {
            if key == "value" {
                escaped(v.as_str().unwrap_or_default(), into);
            } else if v.is_array() || v.is_object() {
                xml(key, v, into);
            }
        }
    } else {
        into.push('>');
        if let Some(text) = value.as_str() {
            escaped(text, into);
        } else {
            let _ = write!(into, "{value}");
        }
    }
    let _ = write!(into, "</{name}>");
}

fn response(result: Reply<Value>) -> Value {
    let mut data = json!({"status":"ok","version":"1.16.1","type":"ferrex",
        "serverVersion":env!("CARGO_PKG_VERSION"),"openSubsonic":true});
    match result {
        Ok(Value::Object(fields)) => {
            for (key, value) in fields {
                data[key] = value;
            }
        }
        Ok(_) => {}
        Err(code) => {
            data["status"] = json!("failed");
            let msg = match code {
                10 => "A required parameter is missing or invalid",
                40 => "Invalid or revoked Music key",
                41 | 42 => "Create a Music API key in Ferrex Connections",
                43 => "Multiple authentication mechanisms supplied",
                50 => "Read-only Music access",
                70 => "Requested music not found",
                _ => "Operation unavailable",
            };
            data["error"] = json!({"code":code,"message":msg});
        }
    }
    data
}

pub(super) fn metadata(format: &str, result: Reply<Value>) -> Response {
    let data = response(result);
    if format == "json" {
        return Json(json!({"subsonic-response":data})).into_response();
    }
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    xml("subsonic-response", &data, &mut out);
    (
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        out,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_bridge_escapes_names_and_reports_auth_errors_in_both_formats() {
        let mut out = String::new();
        xml(
            "subsonic-response",
            &response(Ok(json!({"searchResult3":{"song":[
                {"title":"A < B & \"C\""},{"title":"D"}
            ]}}))),
            &mut out,
        );
        assert!(out.contains("A &lt; B &amp; &quot;C&quot;"));
        assert_eq!(out.matches("<song ").count(), 2);
        let error = response(Err(43));
        assert_eq!(error["status"], "failed");
        assert_eq!(error["error"]["code"], 43);
    }
}

/// Stream the entries of one OpenSubsonic playlist without materializing
/// a full JSON or XML tree for a large smart selection. The metadata and
/// each entry use the same encoders as a regular response.
pub(super) struct Playlist {
    json: bool,
    first: bool,
}
impl Playlist {
    pub(super) fn begin(json: bool, mut info: Value) -> Reply<(Self, String)> {
        let head = if json {
            let mut outer =
                json!({"subsonic-response":response(Ok(Value::Null))})
                    .to_string();
            let mut attributes = info.to_string();
            if !outer.ends_with("}}") || attributes.pop() != Some('}') {
                return Err(0);
            }
            outer.truncate(outer.len() - 2);
            outer.push_str(",\"playlist\":");
            outer.push_str(&attributes);
            outer.push_str(",\"entry\":[");
            outer
        } else {
            let mut outer =
                String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
            info["entry"] = json!([]);
            xml(
                "subsonic-response",
                &response(Ok(json!({"playlist":info}))),
                &mut outer,
            );
            let tail = "</playlist></subsonic-response>";
            if !outer.ends_with(tail) {
                return Err(0);
            }
            outer.truncate(outer.len() - tail.len());
            outer
        };
        Ok((Self { json, first: true }, head))
    }
    pub(super) fn entry(&mut self, track: Value, out: &mut String) {
        if self.json {
            if !self.first {
                out.push(',');
            }
            let _ = write!(out, "{track}");
        } else {
            xml("entry", &track, out);
        }
        self.first = false;
    }
    pub(super) fn end(&self) -> &'static str {
        if self.json {
            "]}}}"
        } else {
            "</playlist></subsonic-response>"
        }
    }
}
