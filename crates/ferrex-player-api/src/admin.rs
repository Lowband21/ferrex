//! Login-scoped administration transport. Writes are dispatched exactly once.
use crate::{ApiClient, api_client::NativeLineage, history::Delivery};
use reqwest::Method;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone)]
pub struct AdminSession {
    client: ApiClient,
    lineage: NativeLineage,
}
impl std::fmt::Debug for AdminSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AdminSession(<login scoped>)")
    }
}
#[derive(Debug, Clone)]
pub struct AdminError {
    pub status: Option<u16>,
    pub message: String,
    pub uncertain: bool,
}
impl std::fmt::Display for AdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
#[derive(Debug, Clone, Deserialize)]
pub struct ManagedUser {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub is_active: bool,
    pub roles: Vec<String>,
    pub session_count: usize,
}
#[derive(Deserialize)]
struct UserPage {
    users: Vec<ManagedUser>,
    total: usize,
}
impl ApiClient {
    pub fn admin_session(&self) -> Result<AdminSession, AdminError> {
        Ok(AdminSession {
            client: self.clone(),
            lineage: self.capture_personal_lineage().map_err(|_| {
                AdminError {
                    status: None,
                    message: "Sign in again to manage this account.".into(),
                    uncertain: false,
                }
            })?,
        })
    }
}
impl AdminSession {
    pub fn is_current(&self) -> bool {
        self.is_current_for(&self.client)
    }
    /// Match the originating client and login, including its endpoint lifetime.
    pub fn is_current_for(&self, client: &ApiClient) -> bool {
        client
            .check_native_lineage(&self.lineage, Delivery::ReadOnly)
            .is_ok()
    }
    pub async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, AdminError> {
        let mutation = method != Method::GET;
        let error = |message: &str, uncertain| AdminError {
            status: None,
            message: message.into(),
            uncertain,
        };
        if !self.is_current() {
            return Err(error(
                "Account or server changed. Reopen this page.",
                false,
            ));
        }
        let token =
            self.client.get_token().await.ok_or_else(|| {
                error("Sign in again with your password.", false)
            })?;
        let mut builder = self
            .lineage
            .client
            .request(method, self.client.build_url(path))
            .bearer_auth(token.access_token)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            builder = builder.json(&body);
        }
        if !self.is_current() {
            return Err(error(
                "Account or server changed. Reopen this page.",
                false,
            ));
        }
        let mut response = builder.send().await.map_err(|_| error("Connection interrupted. Refresh to check the saved state before trying again.", mutation))?;
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| {
            error(
                "Response interrupted. Refresh to check the saved state.",
                mutation,
            )
        })? {
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                return Err(error("Server response is too large.", mutation));
            }
            bytes.extend_from_slice(&chunk);
        }
        if !self.is_current() {
            return Err(error(
                "Account or server changed. This result was discarded.",
                mutation,
            ));
        }
        let value: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).map_err(|_| error("Server returned an unreadable response. Refresh to check the saved state.", mutation))?
        };
        if !status.is_success()
            || value
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s != "success")
            || value.get("error").is_some_and(|e| !e.is_null())
        {
            let message = if status.as_u16() == 401 {
                "Sign in again with your password.".into()
            } else {
                value
                    .get("error")
                    .and_then(|error| {
                        error.as_str().or_else(|| {
                            error.get("message").and_then(Value::as_str)
                        })
                    })
                    .or_else(|| value.get("message").and_then(Value::as_str))
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        format!(
                            "Request failed ({}). Refresh before retrying.",
                            status.as_u16()
                        )
                    })
            };
            return Err(AdminError {
                status: Some(status.as_u16()),
                message,
                uncertain: mutation
                    && (status.is_server_error() || status.is_success()),
            });
        }
        let payload = if value.get("status").is_some() {
            value.get("data").cloned().unwrap_or(Value::Null)
        } else {
            value
        };
        serde_json::from_value(payload).map_err(|_| error("Server returned an unexpected response. Refresh to check the saved state.", mutation))
    }
    pub async fn users(&self) -> Result<Vec<ManagedUser>, AdminError> {
        let mut users = Vec::new();
        loop {
            let page: UserPage = self.request(Method::GET, &format!("/api/v1/users?include_inactive=true&limit=1000&offset={}", users.len()), None).await?;
            let count = page.users.len();
            users.extend(page.users);
            if users.len() >= page.total || count == 0 {
                return Ok(users);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    fn server(
        status: u16,
        body: &str,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let body = body.to_owned();
        let thread = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut data = [0u8; 8192];
            let _ = socket.read(&mut data).unwrap();
            write!(socket,"HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        });
        (url, thread)
    }
    async fn authenticated(url: String) -> ApiClient {
        let client = ApiClient::new(url);
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "test-access".into(),
                refresh_token: "test-refresh".into(),
                expires_in: 3600,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        client
    }
    #[tokio::test]
    async fn writes_never_refresh_or_replay_and_http200_failure_is_not_success()
    {
        let (url, server) = server(401, r#"{"error":"expired"}"#);
        let client = authenticated(url).await;
        let refreshes = Arc::new(AtomicUsize::new(0));
        let count = refreshes.clone();
        client
            .set_refresh_callback(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                async { anyhow::bail!("must not refresh a password write") }
            })
            .await;
        let result: Result<Value, _> = client
            .admin_session()
            .unwrap()
            .request(
                Method::PUT,
                "/api/v1/users/me",
                Some(json!({"new_password":"transient"})),
            )
            .await;
        assert_eq!(result.unwrap_err().status, Some(401));
        assert_eq!(refreshes.load(Ordering::SeqCst), 0);
        server.join().unwrap();
        let (url, server) = self::server(
            200,
            r#"{"status":"error","error":"failed_to_refresh_library_scan_runtime"}"#,
        );
        let client = authenticated(url).await;
        let result: Result<Value, _> = client
            .admin_session()
            .unwrap()
            .request(Method::PUT, "/api/v1/libraries/test", Some(json!({})))
            .await;
        assert!(result.unwrap_err().uncertain);
        server.join().unwrap();
        let (url, server) = self::server(
            409,
            r#"{"error":{"message":"Email already exists","status":409}}"#,
        );
        let client = authenticated(url).await;
        let result: Result<Value, _> = client
            .admin_session()
            .unwrap()
            .request(Method::POST, "/api/v1/users", Some(json!({})))
            .await;
        let error = result.unwrap_err();
        assert_eq!(error.message, "Email already exists");
        assert!(!error.uncertain);
        server.join().unwrap();
    }
    #[tokio::test]
    async fn raw_and_no_content_responses_and_changed_login_are_handled() {
        let (url, server) = server(200, r#"[{"id":"session"}]"#);
        let client = authenticated(url).await;
        let value: Value = client
            .admin_session()
            .unwrap()
            .request(Method::GET, "/api/v1/users/sessions", None)
            .await
            .unwrap();
        assert_eq!(value[0]["id"], "session");
        server.join().unwrap();
        let (url, server) = self::server(204, "");
        let client = authenticated(url).await;
        let session = client.admin_session().unwrap();
        let value: Value = session
            .request(Method::DELETE, "/api/v1/users/sessions/test", None)
            .await
            .unwrap();
        assert!(value.is_null());
        server.join().unwrap();
        client.set_token(None).await;
        let result: Result<Value, _> = session
            .request(Method::PUT, "/api/v1/users/me", Some(json!({})))
            .await;
        assert!(!result.unwrap_err().uncertain);
    }
}
