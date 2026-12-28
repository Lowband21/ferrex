//! Authorization code flow with discovery and PKCE. The OIDC library checks
//! the discovery issuer, ID token signature, audience, issuer, expiry and nonce.
//! Never log provider payloads, URLs with parameters, or errors carrying them.
use super::{
    Identity,
    config::{Provider, secure},
};
use crate::infra::errors::{AppError, AppResult};
use axum::http::{Request, Response, StatusCode};
use chrono::{Duration, Utc};
use openidconnect::{
    AccessTokenHash, AsyncHttpClient, AuthType, AuthorizationCode, ClientId,
    ClientSecret, CsrfToken, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
    core::{
        CoreAuthenticationFlow, CoreClient, CoreClientAuthMethod,
        CoreJwsSigningAlgorithm, CoreProviderMetadata,
    },
};
use std::{io, pin::Pin, time::Duration as Timeout};
use url::Url;

pub(super) struct Authorization {
    metadata: CoreProviderMetadata,
    auth_type: AuthType,
    verifier: PkceCodeVerifier,
    nonce: Nonce,
}

fn unavailable() -> AppError {
    AppError::new(
        StatusCode::BAD_GATEWAY,
        "The sign-in provider did not respond as expected",
    )
}

fn invalid() -> AppError {
    AppError::unauthorized("The provider could not verify this sign-in")
}

struct Http {
    client: reqwest::Client,
    local: bool,
}

impl Http {
    fn new(provider: &Provider) -> AppResult<Self> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Timeout::from_secs(10))
            .connect_timeout(Timeout::from_secs(4))
            .build()
            .map_err(|_| unavailable())?;
        Ok(Self {
            client,
            local: provider.issuer.starts_with("http://"),
        })
    }

    fn allowed(&self, url: &Url) -> bool {
        secure(url) && (self.local || url.scheme() == "https")
    }

    async fn send(
        &self,
        request: Request<Vec<u8>>,
    ) -> io::Result<Response<Vec<u8>>> {
        let failure = || io::Error::other("invalid identity provider response");
        let url =
            Url::parse(&request.uri().to_string()).map_err(|_| failure())?;
        if !self.allowed(&url) {
            return Err(failure());
        }
        let (parts, body) = request.into_parts();
        let mut response = self
            .client
            .request(parts.method, url)
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(|_| failure())?;
        let mut out = Response::new(Vec::new());
        *out.status_mut() = response.status();
        *out.headers_mut() = response.headers().clone();
        while let Some(bytes) = response.chunk().await.map_err(|_| failure())? {
            if out.body().len() + bytes.len() > 128 * 1024 {
                return Err(failure());
            }
            out.body_mut().extend_from_slice(&bytes);
        }
        Ok(out)
    }
}

impl<'c> AsyncHttpClient<'c> for Http {
    type Error = io::Error;
    type Future = Pin<
        Box<dyn Future<Output = io::Result<Response<Vec<u8>>>> + Send + 'c>,
    >;
    fn call(&'c self, request: Request<Vec<u8>>) -> Self::Future {
        Box::pin(self.send(request))
    }
}

pub(super) async fn begin(
    provider: &Provider,
    linking: bool,
) -> AppResult<(Authorization, String, String)> {
    let http = Http::new(provider)?;
    let issuer =
        IssuerUrl::new(provider.issuer.clone()).map_err(|_| unavailable())?;
    let metadata = CoreProviderMetadata::discover_async(issuer, &http)
        .await
        .map_err(|_| unavailable())?;
    if !http.allowed(metadata.authorization_endpoint().url())
        || !metadata
            .token_endpoint()
            .is_some_and(|url| http.allowed(url.url()))
    {
        return Err(unavailable());
    }
    // Basic is the discovery default. Some providers explicitly support
    // only client_secret_post. Never send the secret in the browser URL.
    let auth_type = match metadata.token_endpoint_auth_methods_supported() {
        _ if provider.secret.is_none() => AuthType::RequestBody,
        None => AuthType::BasicAuth,
        Some(methods)
            if methods.contains(&CoreClientAuthMethod::ClientSecretBasic) =>
        {
            AuthType::BasicAuth
        }
        Some(methods)
            if methods.contains(&CoreClientAuthMethod::ClientSecretPost) =>
        {
            AuthType::RequestBody
        }
        _ => return Err(unavailable()),
    };
    let client = CoreClient::from_provider_metadata(
        metadata.clone(),
        ClientId::new(provider.client_id.clone()),
        provider.secret.clone().map(ClientSecret::new),
    )
    .set_redirect_uri(
        RedirectUrl::new(provider.redirect_uri()).map_err(|_| unavailable())?,
    );
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let request = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("profile".into()))
        .set_pkce_challenge(challenge);
    // Ask which account is being linked, even with an active SSO session.
    let request = if linking {
        request.add_extra_param("prompt", "select_account")
    } else {
        request
    };
    let (url, state, nonce) = request.url();
    Ok((
        Authorization {
            metadata,
            auth_type,
            verifier,
            nonce,
        },
        state.secret().clone(),
        url.into(),
    ))
}

pub(super) async fn verify(
    provider: &Provider,
    auth: Authorization,
    code: String,
) -> AppResult<Identity> {
    let http = Http::new(provider)?;
    let client = CoreClient::from_provider_metadata(
        auth.metadata,
        ClientId::new(provider.client_id.clone()),
        provider.secret.clone().map(ClientSecret::new),
    )
    .set_redirect_uri(
        RedirectUrl::new(provider.redirect_uri()).map_err(|_| unavailable())?,
    );
    let client = client.set_auth_type(auth.auth_type);
    let tokens = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|_| unavailable())?
        .set_pkce_verifier(auth.verifier)
        .request_async(&http)
        .await
        .map_err(|_| unavailable())?;
    let token = tokens.id_token().ok_or_else(invalid)?;
    use CoreJwsSigningAlgorithm::{
        EcdsaP256Sha256, EcdsaP384Sha384, RsaSsaPkcs1V15Sha256,
        RsaSsaPkcs1V15Sha384, RsaSsaPkcs1V15Sha512, RsaSsaPssSha256,
        RsaSsaPssSha384, RsaSsaPssSha512,
    };
    let verifier = client.id_token_verifier().set_allowed_algs([
        RsaSsaPkcs1V15Sha256,
        RsaSsaPkcs1V15Sha384,
        RsaSsaPkcs1V15Sha512,
        RsaSsaPssSha256,
        RsaSsaPssSha384,
        RsaSsaPssSha512,
        EcdsaP256Sha256,
        EcdsaP384Sha384,
    ]);
    let claims = token
        .claims(&verifier, &auth.nonce)
        .map_err(|_| invalid())?;
    let now = Utc::now();
    if claims.issuer().as_str() != provider.issuer
        || claims
            .authorized_party()
            .is_some_and(|party| party.as_str() != provider.client_id)
        || (claims.audiences().len() > 1 && claims.authorized_party().is_none())
        || claims.issue_time() > now + Duration::seconds(60)
        || claims.issue_time() < now - Duration::minutes(10)
    {
        return Err(invalid());
    }
    if let Some(expected) = claims.access_token_hash() {
        let actual = AccessTokenHash::from_token(
            tokens.access_token(),
            token.signing_alg().map_err(|_| invalid())?,
            token.signing_key(&verifier).map_err(|_| invalid())?,
        )
        .map_err(|_| invalid())?;
        if actual != *expected {
            return Err(invalid());
        }
    }
    let subject = claims.subject().as_str();
    if subject.is_empty()
        || subject.len() > 255
        || !subject.is_ascii()
        || subject.bytes().any(|c| c.is_ascii_control())
    {
        return Err(invalid());
    }
    let name = claims
        .preferred_username()
        .map(|s| s.as_str())
        .or_else(|| claims.name()?.get(None).map(|s| s.as_str()))
        .filter(|s| {
            !s.is_empty() && s.len() <= 100 && !s.chars().any(char::is_control)
        })
        .map(str::to_owned);
    Ok(Identity {
        issuer: provider.issuer.clone(),
        subject: subject.to_owned(),
        name,
    })
}
