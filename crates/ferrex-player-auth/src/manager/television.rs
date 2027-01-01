//! One signed TV authorization on the current endpoint. Only public progress
//! reaches the UI. Credentials and proofs stay with the normal session owner.
use super::{
    ApiClient, AuthManager, DeviceAuthResponse, PlayerAuthResult, SigningKey,
    Uuid,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::Utc;
use ed25519_dalek::Signer;
use ferrex_core::{
    api::{routes::v1::auth::tv, types::tv_authorization::*},
    domain::users::auth::domain::services::{
        tv_action_proof, tv_create_proof, tv_decimal, tv_digest,
    },
    player_prelude::ApiResponse,
};
use reqwest::{Method, RequestBuilder, StatusCode, header};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{
        Notify,
        mpsc::{self, UnboundedReceiver, UnboundedSender},
    },
    time::{Instant, sleep_until},
};

/// A code is short-lived but still private. Neither it nor the invite should
/// be printed by the player message trace.
#[derive(Clone)]
pub enum Progress {
    Code { code: String, server: Uuid },
    Finishing,
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code { .. } => f.write_str("TV approval code"),
            Self::Finishing => f.write_str("Completing TV sign-in"),
        }
    }
}

impl Progress {
    pub fn link(&self) -> Option<String> {
        match self {
            Self::Code { code, server } => Some(format!(
                "ferrex://tv-authorize?version=1&server_id={server}&code={code}"
            )),
            Self::Finishing => None,
        }
    }
}

/// No server error body or transport detail is passed to the sign-in screen.
#[derive(Debug, thiserror::Error, Clone, Copy, Eq, PartialEq)]
pub enum Failure {
    #[error(
        "This server could not start phone sign-in. Try again or use your password."
    )]
    Unavailable,
    #[error("The sign-in request was declined on the phone.")]
    Declined,
    #[error("The code expired. Start again for a new code.")]
    Expired,
    #[error("Sign-in was cancelled.")]
    Cancelled,
    #[error(
        "The TV did not receive a usable sign-in. The server cancelled it. Try again."
    )]
    Lost,
    #[error(
        "Could not confirm the sign-in result. Check Devices on your phone before starting again."
    )]
    Unconfirmed,
    #[error("Too many attempts. Wait before starting again.")]
    Limited,
}

const WAITING: u8 = 0;
const CANCELLED: u8 = 1;
const FINISHING: u8 = 2;

#[derive(Debug, Default)]
struct Gate {
    phase: AtomicU8,
    wake: Notify,
}

/// Lives exactly as long as the corresponding sign-in screen.
#[derive(Debug)]
pub struct Control(Arc<Gate>);

impl Control {
    /// Once credential admission has begun the UI waits for its result.
    pub fn cancel(&self) -> bool {
        match self.0.phase.compare_exchange(
            WAITING,
            CANCELLED,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                self.0.wake.notify_one();
                true
            }
            Err(phase) => phase == CANCELLED,
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Owned by the one task allowed to submit a redemption.
#[derive(Debug)]
pub struct Login {
    gate: Arc<Gate>,
    updates: UnboundedSender<Progress>,
}

pub fn channel() -> (Control, Login, UnboundedReceiver<Progress>) {
    let (updates, rx) = mpsc::unbounded_channel();
    let gate = Arc::new(Gate::default());
    (Control(gate.clone()), Login { gate, updates }, rx)
}

impl Login {
    fn cancelled(&self) -> bool {
        self.gate.phase.load(Ordering::Acquire) == CANCELLED
    }

    fn finish(&self) -> Result<(), Failure> {
        self.gate
            .phase
            .compare_exchange(
                WAITING,
                FINISHING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|_| Failure::Cancelled)?;
        let _ = self.updates.send(Progress::Finishing);
        Ok(())
    }

    async fn wait(&self, until: Instant) {
        if !self.cancelled() {
            tokio::select! {
                _ = self.gate.wake.notified() => (),
                _ = sleep_until(until) => (),
            }
        }
    }
}

#[derive(Deserialize)]
struct Redemption {
    status: TvStatus,
    credentials: Option<DeviceAuthResponse>,
}

#[derive(Debug)]
enum WireError {
    BadReply,
    Retry(Duration),
}

impl From<WireError> for Failure {
    fn from(error: WireError) -> Self {
        match error {
            WireError::Retry(_) => Self::Limited,
            WireError::BadReply => Self::Unavailable,
        }
    }
}

async fn read<R: DeserializeOwned>(
    request: RequestBuilder,
) -> Result<R, WireError> {
    let mut reply = request
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| WireError::BadReply)?;
    if reply.status() == StatusCode::TOO_MANY_REQUESTS {
        let seconds = reply
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
            .unwrap_or(5)
            .clamp(1, 300);
        return Err(WireError::Retry(Duration::from_secs(seconds)));
    }
    if !reply.status().is_success() {
        return Err(WireError::BadReply);
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::<u8>::new());
    while let Some(chunk) =
        reply.chunk().await.map_err(|_| WireError::BadReply)?
    {
        if chunk.len() > 64 * 1024 - bytes.len() {
            return Err(WireError::BadReply);
        }
        bytes.extend_from_slice(&chunk);
    }
    let envelope = serde_json::from_slice::<ApiResponse<R>>(bytes.as_slice())
        .map_err(|_| WireError::BadReply)?;
    if envelope.status != "success" || envelope.error.is_some() {
        return Err(WireError::BadReply);
    }
    envelope.data.ok_or(WireError::BadReply)
}

fn valid_code(code: &str) -> bool {
    code.len() == 8
        && code
            .bytes()
            .all(|c| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&c))
}

fn valid(status: &TvStatus) -> bool {
    !status.challenge_id.is_nil()
        && tv_decimal(&status.revision).is_ok()
        && (1..=60).contains(&status.poll_interval_seconds)
}

fn follows(status: &TvStatus, previous: &TvStatus) -> bool {
    if !valid(status) || status.challenge_id != previous.challenge_id {
        return false;
    }
    let (Ok(revision), Ok(old)) =
        (tv_decimal(&status.revision), tv_decimal(&previous.revision))
    else {
        return false;
    };
    revision > old || (revision == old && status.state == previous.state)
}

struct Challenge<'a> {
    api: &'a ApiClient,
    key: SigningKey,
    create: TvCreate,
    digest: String,
}

impl Challenge<'_> {
    fn post(&self, route: &str, status: &TvStatus) -> RequestBuilder {
        self.api.tv_sign_in_request(
            Method::POST,
            &route.replace("{id}", &status.challenge_id.to_string()),
        )
    }

    async fn create(&self) -> Result<TvCreated, Failure> {
        let send = || {
            read::<TvCreated>(
                self.api
                    .tv_sign_in_request(Method::POST, tv::REQUESTS)
                    .header(header::USER_AGENT, &self.create.device.user_agent)
                    .header(
                        "X-Device-ID",
                        self.create.device.device_id.to_string(),
                    )
                    .json(&self.create),
            )
        };
        // A lost create response is recoverable only with the very same
        // request, including its create_id, secret, timestamp and proof.
        let reply = match send().await {
            Err(WireError::BadReply) => send().await?,
            other => other?,
        };
        if !valid(&reply.status)
            || reply.request_digest != self.digest
            || (reply.status.state == TvState::Pending
                && !reply.code.as_deref().is_some_and(valid_code))
        {
            return Err(Failure::Unavailable);
        }
        Ok(reply)
    }

    async fn poll(&self, status: &TvStatus) -> Result<TvStatus, WireError> {
        let next: TvStatus =
            read(self.post(tv::STATUS, status).json(&TvPoll {
                poll_secret: self.create.poll_secret.clone(),
            }))
            .await?;
        if !follows(&next, status) {
            return Err(WireError::BadReply);
        }
        Ok(next)
    }

    fn action(
        &self,
        kind: &str,
        status: &TvStatus,
        redeem: Option<Uuid>,
    ) -> Result<TvAction, Failure> {
        let mut action = TvAction {
            server_id: self.create.server_id,
            create_id: self.create.create_id,
            action_id: Uuid::now_v7(),
            expected_revision: status.revision.clone(),
            request_digest: self.digest.clone(),
            poll_secret: self.create.poll_secret.clone(),
            original_redeem_id: redeem,
            signature: String::new(),
        };
        let proof = tv_action_proof(kind, status.challenge_id, &action)
            .map_err(|_| Failure::Unavailable)?;
        action.signature = BASE64.encode(self.key.sign(&proof).to_bytes());
        Ok(action)
    }

    /// Cancel the pending challenge or abandon exactly our credential delivery.
    /// A stale approval can race Cancel. Read its current revision before
    /// attempting to finish an uncertain operation.
    async fn close(&self, status: TvStatus, redeem: Option<Uuid>) -> bool {
        // Bound the uninterruptible part of a sign-in even when a server
        // advertises a long Retry-After. Never retry ahead of that deadline.
        tokio::time::timeout(
            Duration::from_secs(30),
            self.close_inner(status, redeem),
        )
        .await
        .unwrap_or(false)
    }

    async fn close_inner(
        &self,
        mut status: TvStatus,
        redeem: Option<Uuid>,
    ) -> bool {
        for attempt in 0..3 {
            let (route, kind, target, binding) = match status.state {
                TvState::Pending | TvState::Approved => {
                    (tv::CANCEL, "cancel", TvState::Cancelled, None)
                }
                TvState::Issued if redeem.is_some() => {
                    (tv::ABANDON, "abandon", TvState::Abandoned, redeem)
                }
                TvState::Issued => return false,
                _ => return true,
            };
            // After a lost redemption we don't know whether it was issued.
            // Poll before signing a terminal action against an old revision.
            let mut pause = interval(&status);
            if !(attempt == 0
                && redeem.is_some()
                && status.state == TvState::Approved)
            {
                let Ok(action) = self.action(kind, &status, binding) else {
                    return false;
                };
                match read::<TvStatus>(self.post(route, &status).json(&action))
                    .await
                {
                    Ok(answer)
                        if follows(&answer, &status)
                            && answer.state == target =>
                    {
                        return true;
                    }
                    Err(WireError::Retry(after)) => pause = pause.max(after),
                    _ => (),
                }
            }
            if attempt < 2 {
                tokio::time::sleep(pause).await;
                match self.poll(&status).await {
                    Ok(current) => status = current,
                    Err(WireError::Retry(after)) => {
                        tokio::time::sleep(after).await
                    }
                    Err(_) => (),
                }
            }
        }
        false
    }
}

fn interval(status: &TvStatus) -> Duration {
    Duration::from_secs(status.poll_interval_seconds.into())
}

fn remaining(status: &TvStatus) -> Duration {
    (status.expires_at - Utc::now())
        .to_std()
        .unwrap_or_default()
}

impl AuthManager {
    async fn tv_challenge(
        &self,
        name: String,
        epoch: u64,
    ) -> Result<(Challenge<'_>, Duration), Failure> {
        let api = &self.api_client;
        let caps: TvCapabilities =
            read(api.tv_sign_in_request(Method::GET, tv::CAPABILITIES)).await?;
        if !api.matches_server(caps.server_id)
            || !caps.enabled
            || caps.protocol_version != 1
            || caps.proof_format != "ferrex-tv-proof-v1"
            || caps.key_algorithm != "ed25519"
            || !(1..=600).contains(&caps.challenge_ttl_seconds)
            || !(1..=60).contains(&caps.poll_interval_seconds)
        {
            return Err(Failure::Unavailable);
        }
        let _setup = self.device_setup.lock().await;
        self.check_epoch(epoch).map_err(|_| Failure::Cancelled)?;
        let identity = self
            .get_or_create_device_identity()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let info = Self::device_info_for_identity(&identity);
        let key = self
            .ensure_device_signing_key()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let mut secret = zeroize::Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *secret).map_err(|_| Failure::Unavailable)?;
        let mut create = TvCreate {
            server_id: caps.server_id,
            create_id: Uuid::now_v7(),
            issued_at_ms: Utc::now().timestamp_millis().to_string(),
            device: TvDevice {
                device_id: identity.id,
                key_algorithm: "ed25519".to_owned(),
                public_key: BASE64.encode(key.verifying_key().to_bytes()),
                device_name: if name.trim().is_empty() {
                    info.device_name
                } else {
                    name.trim().chars().take(128).collect()
                },
                platform: info.platform,
                hardware_id: info.hardware_id,
                app_version: info.app_version,
                // Profile lookup has no User-Agent. Keep the server's canonical
                // fallback so it recognizes the same device on its next boot.
                user_agent: "Unknown".to_owned(),
                remember_device: true,
            },
            poll_secret: BASE64.encode(&*secret),
            signature: String::new(),
        };
        let proof =
            tv_create_proof(&create).map_err(|_| Failure::Unavailable)?;
        create.signature = BASE64.encode(key.sign(&proof).to_bytes());
        let mut digest = String::with_capacity(64);
        for byte in tv_digest(&proof) {
            use std::fmt::Write;
            write!(&mut digest, "{byte:02x}").expect("writing to a string");
        }
        Ok((
            Challenge {
                api,
                key,
                create,
                digest,
            },
            Duration::from_secs(caps.challenge_ttl_seconds.into()),
        ))
    }

    /// Report the challenge, poll at the advertised interval and exchange a
    /// single approval. The UI never sees a bearer, device key or poll secret.
    pub async fn sign_in_with_phone(
        &self,
        name: String,
        login: Login,
    ) -> Result<PlayerAuthResult, Failure> {
        if login.cancelled() || self.api_client.is_retired() {
            return Err(Failure::Cancelled);
        }
        let epoch = self.begin_session().await;
        let (request, ttl) = self.tv_challenge(name, epoch).await?;
        if login.cancelled() || self.check_epoch(epoch).is_err() {
            return Err(Failure::Cancelled);
        }
        let mut deadline = Instant::now() + ttl;
        let created = request.create().await?;
        let mut status = created.status;
        let mut pause = interval(&status);
        let mut code = created.code;
        loop {
            if login.cancelled() || self.check_epoch(epoch).is_err() {
                request.close(status, None).await;
                return Err(Failure::Cancelled);
            }
            match status.state {
                TvState::Denied => return Err(Failure::Declined),
                TvState::Expired => return Err(Failure::Expired),
                TvState::Cancelled | TvState::Abandoned => {
                    return Err(Failure::Cancelled);
                }
                TvState::AuthorityUnavailable => {
                    return Err(Failure::Unavailable);
                }
                TvState::Issued => return Err(Failure::Unconfirmed),
                TvState::Pending | TvState::Approved => (),
            }
            deadline = deadline.min(Instant::now() + remaining(&status));
            if Instant::now() >= deadline {
                return Err(Failure::Expired);
            }
            if status.state == TvState::Approved {
                break;
            }
            if let Some(code) = code.take() {
                let _ = login.updates.send(Progress::Code {
                    code,
                    server: request.create.server_id,
                });
            }
            login.wait(deadline.min(Instant::now() + pause)).await;
            if login.cancelled() || self.check_epoch(epoch).is_err() {
                continue;
            }
            if Instant::now() >= deadline {
                return Err(Failure::Expired);
            }
            match request.poll(&status).await {
                Ok(next) => {
                    pause = interval(&next);
                    status = next;
                }
                Err(WireError::Retry(after)) => {
                    pause = after.max(interval(&status))
                }
                Err(WireError::BadReply) => {
                    pause = interval(&status).max(Duration::from_secs(5))
                }
            }
        }
        if login.finish().is_err() || self.check_epoch(epoch).is_err() {
            request.close(status, None).await;
            return Err(Failure::Cancelled);
        }
        let action = request.action("redeem", &status, None)?;
        let response: Result<Redemption, _> =
            read(request.post(tv::REDEEM, &status).json(&action)).await;
        match response {
            Ok(reply)
                if follows(&reply.status, &status)
                    && reply.status.state == TvState::Issued =>
            {
                status = reply.status;
                if let Some(credentials) = reply.credentials
                    && let Some(user) =
                        validate_delivery(&credentials, &request.create.device)
                    && self.check_epoch(epoch).is_ok()
                    && let Ok(result) = self
                        .admit_device_login(
                            credentials,
                            true,
                            epoch,
                            Some(user),
                        )
                        .await
                {
                    return Ok(result);
                }
            }
            Err(WireError::Retry(delay))
                if delay <= Duration::from_secs(10) =>
            {
                tokio::time::sleep(delay).await
            }
            Err(WireError::Retry(_)) => return Err(Failure::Unconfirmed),
            _ => (),
        }
        // Retrying redemption cannot deliver a lost token. Revoke the issued
        // family using the original action ID, or cancel an unconsumed grant.
        if request.close(status, Some(action.action_id)).await {
            Err(Failure::Lost)
        } else {
            Err(Failure::Unconfirmed)
        }
    }
}

fn validate_delivery(
    response: &DeviceAuthResponse,
    expected: &TvDevice,
) -> Option<Uuid> {
    use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
    let token = &response.token;
    let user = token.user_id?;
    let registration = response.device_registration.as_ref()?;
    (!user.is_nil()
        && !token.access_token.trim().is_empty()
        && !token.refresh_token.trim().is_empty()
        && token.scope == SessionScope::Full
        && token.session_id.is_some_and(|id| !id.is_nil())
        && token.device_session_id == Some(registration.id)
        && !registration.id.is_nil()
        && registration.device_id == expected.device_id
        && !registration.revoked
        && registration.user_id == user
        && registration.platform == expected.platform)
        .then_some(user)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_and_admission_cannot_both_win() {
        let (control, login, _) = channel();
        assert!(control.cancel());
        assert_eq!(login.finish(), Err(Failure::Cancelled));
        let (control, login, _) = channel();
        login.finish().unwrap();
        assert!(!control.cancel());
        let (control, login, _) = channel();
        drop(control);
        assert!(login.cancelled());
    }

    #[test]
    fn only_canonical_codes_and_server_bound_links_leave_the_auth_service() {
        let code = "A2ZH40WB";
        assert!(valid_code(code));
        for bad in ["1234567", "123456789", "ABCIO0L1", "abcd1234", "12 34-56"]
        {
            assert!(!valid_code(bad));
        }
        let id = Uuid::now_v7();
        let step = Progress::Code {
            code: code.into(),
            server: id,
        };
        assert_eq!(
            step.link().unwrap(),
            format!(
                "ferrex://tv-authorize?version=1&server_id={id}&code={code}"
            )
        );
        assert!(!format!("{step:?}").contains(code));
        assert_eq!(Progress::Finishing.link(), None);
    }

    #[test]
    fn foreign_stale_and_conflicting_statuses_do_not_advance() {
        let mut previous = TvStatus {
            challenge_id: Uuid::now_v7(),
            revision: "1".into(),
            state: TvState::Pending,
            poll_interval_seconds: 5,
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_until: None,
        };
        let mut next = previous.clone();
        next.state = TvState::Approved;
        assert!(!follows(&next, &previous));
        next.revision = "2".into();
        assert!(follows(&next, &previous));
        assert!(!follows(&previous, &next));
        previous.challenge_id = Uuid::now_v7();
        assert!(!follows(&next, &previous));
        next.poll_interval_seconds = 0;
        assert!(!valid(&next));
    }
}
