//! The provider is a trust decision made at startup by the operator.
//! In particular, neither the issuer nor any redirect URI comes from a request.
use super::browser;
use ferrex_core::domain::content_access::LibraryAccess;
use std::fs;
use url::Url;

pub(super) struct Provider {
    pub issuer: String,
    pub client_id: String,
    pub secret: Option<String>,
    pub origin: String,
    pub name: String,
    pub new_accounts: Option<LibraryAccess>,
}

pub(super) fn secure(url: &Url) -> bool {
    let local =
        matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && (url.scheme() == "https" || (local && url.scheme() == "http"))
}

impl Provider {
    pub fn load(
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, &'static str> {
        let field = |key| get(key).filter(|s| !s.trim().is_empty());
        let Some(issuer) = field("FERREX_OIDC_ISSUER") else {
            return Ok(None);
        };
        let client_id =
            field("FERREX_OIDC_CLIENT_ID").ok_or("missing client ID")?;
        let public =
            field("FERREX_OIDC_PUBLIC_URL").ok_or("missing public URL")?;
        let issuer_url = Url::parse(&issuer).map_err(|_| "invalid issuer")?;
        let origin = Url::parse(&public).map_err(|_| "invalid public URL")?;
        if !secure(&issuer_url)
            || issuer_url.query().is_some()
            || issuer.len() > 1024
            || issuer.chars().any(char::is_whitespace)
        {
            return Err(
                "issuer must be an HTTPS URL without query or fragment",
            );
        }
        if !secure(&origin) || origin.query().is_some() || origin.path() != "/"
        {
            return Err("public URL must be the HTTPS origin of the console");
        }
        let secret = match (
            field("FERREX_OIDC_CLIENT_SECRET"),
            field("FERREX_OIDC_CLIENT_SECRET_FILE"),
        ) {
            (Some(_), Some(_)) => {
                return Err("provide the client secret only once");
            }
            (None, Some(path)) => {
                let value = fs::read_to_string(path)
                    .map_err(|_| "cannot read client secret file")?;
                let value = value.trim_end_matches(['\r', '\n']);
                if value.is_empty() {
                    return Err("empty client secret file");
                }
                Some(value.to_owned())
            }
            (secret, None) => secret,
        };
        let flag = |key| match field(key).as_deref() {
            None | Some("false" | "0") => Ok(false),
            Some("true" | "1") => Ok(true),
            _ => Err("use true or false for account and library options"),
        };
        let create = flag("FERREX_OIDC_AUTO_CREATE")?;
        let all = flag("FERREX_OIDC_ALL_LIBRARIES")?;
        let new_accounts = match (create, all) {
            (true, true) => Some(LibraryAccess::Everything),
            (true, false) => Some(LibraryAccess::Only(Vec::new())),
            (false, _) => None,
        };
        let name = field("FERREX_OIDC_NAME")
            .unwrap_or_else(|| "OpenID Connect".into());
        if name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("invalid provider name");
        }
        Ok(Some(Self {
            issuer,
            client_id,
            secret,
            origin: origin.origin().ascii_serialization(),
            name,
            new_accounts,
        }))
    }

    pub fn redirect_uri(&self) -> String {
        format!("{}{}", self.origin, browser::OIDC_CALLBACK)
    }

    pub fn https(&self) -> bool {
        self.origin.starts_with("https://")
    }

    pub fn cookie_name(&self) -> &'static str {
        if self.https() {
            "__Host-ferrex_oidc"
        } else {
            "ferrex_oidc"
        }
    }

    pub fn cookie(&self, value: &str, seconds: u64) -> String {
        let secure = if self.https() { "; Secure" } else { "" };
        format!(
            "{}={value}; Path=/; Max-Age={seconds}; HttpOnly; SameSite=Lax{secure}",
            self.cookie_name()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(create: &str, all: &str) -> Provider {
        Provider::load(|key| {
            Some(
                match key {
                    "FERREX_OIDC_ISSUER" => "https://id.example/realm/home",
                    "FERREX_OIDC_CLIENT_ID" => "app",
                    "FERREX_OIDC_PUBLIC_URL" => "https://ferrex.example/",
                    "FERREX_OIDC_AUTO_CREATE" => create,
                    "FERREX_OIDC_ALL_LIBRARIES" => all,
                    _ => return None,
                }
                .into(),
            )
        })
        .unwrap()
        .unwrap()
    }

    #[test]
    fn opt_ins_are_independent_and_cookies_are_host_only() {
        assert!(Provider::load(|_| None).unwrap().is_none());
        assert_eq!(configured("false", "true").new_accounts, None);
        assert_eq!(
            configured("true", "false").new_accounts,
            Some(LibraryAccess::Only(vec![]))
        );
        let provider = configured("true", "true");
        assert_eq!(provider.new_accounts, Some(LibraryAccess::Everything));
        assert_eq!(
            provider.redirect_uri(),
            "https://ferrex.example/api/v1/auth/oidc/callback"
        );
        assert_eq!(
            provider.cookie("v", 300),
            "__Host-ferrex_oidc=v; Path=/; Max-Age=300; HttpOnly; SameSite=Lax; Secure"
        );
    }

    #[test]
    fn insecure_and_ambiguous_endpoints_are_refused() {
        for url in [
            "http://id.example",
            "https://user:pass@host",
            "https://host/#fragment",
            "file:///tmp/key",
        ] {
            assert!(!secure(&Url::parse(url).unwrap()));
        }
        assert!(secure(&Url::parse("http://127.0.0.1:1234").unwrap()));
        assert!(secure(&Url::parse("https://id.example/auth").unwrap()));
        assert!(
            Provider::load(|key| key
                .ends_with("ISSUER")
                .then(|| "https://id.example".into()))
            .is_err()
        );
    }
}
