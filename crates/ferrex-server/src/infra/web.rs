//! The console for browsers: the files that `ferrex-web` is built to, and the
//! headers that keep everything else out of its pages.
//!
//! The package names the folder in `FERREX_WEB_DIR`. A server without it
//! works as before and says where to look instead.

use axum::{
    Router,
    body::Bytes,
    extract::Path as Segment,
    http::{
        HeaderMap, HeaderName, HeaderValue, StatusCode,
        header::{
            ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING,
            CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
            REFERRER_POLICY, VARY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
        },
    },
    response::{IntoResponse, Response},
    routing::get,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};
use tracing::{info, warn};

const NONE: &str = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
<title>Ferrex</title><p>This is a Ferrex server without its browser console. \
Look after it with the Ferrex app on a computer.";

/// Only what comes from this server may run, be shown or be asked.
const POLICY: &str = "default-src 'none'; \
    script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; \
    img-src 'self' data:; font-src 'self'; connect-src 'self'; \
    manifest-src 'self'; form-action 'self'; base-uri 'none'; \
    frame-ancestors 'none'";

/// One file, as it is and smaller.
#[derive(Debug, Clone, Default)]
struct File {
    plain: Bytes,
    gzip: Option<Bytes>,
    brotli: Option<Bytes>,
    kind: &'static str,
}

/// Everything that a browser needs, held in memory: it is a few megabytes.
#[derive(Debug, Default)]
struct Console {
    /// The page, with a mark that changes with it.
    page: Option<(File, String)>,
    /// Everything else. A name belongs to one content for ever.
    assets: BTreeMap<String, File>,
}

impl Console {
    fn read(folder: &Path) -> io::Result<Self> {
        let page = file(&folder.join("index.html"))?;
        let mark = Sha256::digest(&page.plain);
        let mark = format!("\"{mark:x}\"");
        let mut assets = BTreeMap::new();
        for entry in fs::read_dir(folder.join("assets"))? {
            let path = entry?.path();
            let name = path.file_name().and_then(|name| name.to_str());
            let smaller =
                |name: &str| name.ends_with(".gz") || name.ends_with(".br");
            if let Some(name) = name.filter(|name| !smaller(name)) {
                assets.insert(name.to_owned(), file(&path)?);
            }
        }
        Ok(Self {
            page: Some((page, mark)),
            assets,
        })
    }

    fn page(&self, headers: &HeaderMap) -> Response {
        let Some((page, mark)) = &self.page else {
            let kind = HeaderValue::from_static("text/html; charset=utf-8");
            return ([(CONTENT_TYPE, kind)], NONE).into_response();
        };
        let known = headers.get(IF_NONE_MATCH);
        let known = known.and_then(|value| value.to_str().ok());
        if known.is_some_and(|known| known.contains(mark.as_str())) {
            return StatusCode::NOT_MODIFIED.into_response();
        }
        let mut response = page.answer(headers);
        let headers = response.headers_mut();
        // The next version is there with the next visit.
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        if let Ok(mark) = HeaderValue::from_str(mark) {
            headers.insert(ETAG, mark);
        }
        response
    }

    fn asset(&self, name: &str, headers: &HeaderMap) -> Response {
        let Some(file) = self.assets.get(name) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let mut response = file.answer(headers);
        let ever = "public, max-age=31536000, immutable";
        let ever = HeaderValue::from_static(ever);
        response.headers_mut().insert(CACHE_CONTROL, ever);
        response
    }
}

impl File {
    fn answer(&self, headers: &HeaderMap) -> Response {
        let takes = headers.get(ACCEPT_ENCODING);
        let takes = takes.and_then(|value| value.to_str().ok()).unwrap_or("");
        let takes = |name: &str| {
            let mut all = takes.split(',').map(str::trim);
            all.any(|one| one.split(';').next() == Some(name))
        };
        let (body, encoding) = match (&self.brotli, &self.gzip) {
            (Some(body), _) if takes("br") => (body, Some("br")),
            (_, Some(body)) if takes("gzip") => (body, Some("gzip")),
            _ => (&self.plain, None),
        };
        let mut response = body.clone().into_response();
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(self.kind));
        headers.insert(VARY, HeaderValue::from_static("accept-encoding"));
        if let Some(encoding) = encoding {
            let encoding = HeaderValue::from_static(encoding);
            headers.insert(CONTENT_ENCODING, encoding);
        }
        response
    }
}

fn file(path: &Path) -> io::Result<File> {
    let smaller = |end: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        fs::read(PathBuf::from(name)).ok().map(Bytes::from)
    };
    let kind = match path.extension().and_then(|end| end.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        Some("webmanifest") => "application/manifest+json",
        _ => "application/octet-stream",
    };
    Ok(File {
        plain: fs::read(path)?.into(),
        gzip: smaller(".gz"),
        brotli: smaller(".br"),
        kind,
    })
}

/// The console from the folder that the package names, if it does.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let folder = std::env::var_os("FERREX_WEB_DIR").map(PathBuf::from);
    from(folder.as_deref())
}

/// The console from a folder.
pub fn from<S: Clone + Send + Sync + 'static>(
    folder: Option<&Path>,
) -> Router<S> {
    let console = match folder.map(Console::read) {
        Some(Ok(console)) => {
            info!(files = console.assets.len(), "the console is at /");
            console
        }
        Some(Err(error)) => {
            warn!(%error, ?folder, "the browser console cannot be read");
            Console::default()
        }
        None => Console::default(),
    };
    let console = Arc::new(console);
    let page = {
        let console = Arc::clone(&console);
        move |headers: HeaderMap| async move { console.page(&headers) }
    };
    let asset = move |Segment(name): Segment<String>, headers: HeaderMap| async move {
        console.asset(&name, &headers)
    };
    Router::new()
        .route("/", get(page))
        .route("/assets/{name}", get(asset))
        .layer(axum::middleware::map_response(protect))
}

async fn protect(mut response: Response) -> Response {
    let headers = response.headers_mut();
    let strict: [(HeaderName, &str); 4] = [
        (CONTENT_SECURITY_POLICY, POLICY),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (X_FRAME_OPTIONS, "DENY"),
        (REFERRER_POLICY, "no-referrer"),
    ];
    for (name, value) in strict {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn ask(app: &Router, path: &str, more: &[(&str, &str)]) -> Response {
        let mut request = Request::builder().uri(path);
        for (name, value) in more {
            request = request.header(*name, *value);
        }
        let request = request.body(Body::empty()).unwrap();
        app.clone().oneshot(request).await.unwrap()
    }

    fn header(response: &Response, name: HeaderName) -> &str {
        let value = response.headers().get(name);
        value.map_or("", |value| value.to_str().unwrap())
    }

    #[tokio::test]
    async fn the_page_is_asked_for_again_and_its_parts_are_kept() {
        let folder = tempfile::tempdir().unwrap();
        let put = |name: &str, text: &str| {
            fs::write(folder.path().join(name), text).unwrap();
        };
        fs::create_dir(folder.path().join("assets")).unwrap();
        put("index.html", "<html>");
        put("assets/console-1.wasm", "plain");
        put("assets/console-1.wasm.gz", "small");
        let app: Router = from(Some(folder.path()));

        let page = ask(&app, "/", &[]).await;
        assert_eq!(header(&page, CACHE_CONTROL), "no-cache");
        let policy = header(&page, CONTENT_SECURITY_POLICY);
        assert!(!policy.contains("unsafe-inline"), "{policy}");
        let mark = header(&page, ETAG).to_owned();
        let again = ask(&app, "/", &[("if-none-match", &mark)]).await;
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
        put("index.html", "<html lang>");
        let next: Router = from(Some(folder.path()));
        let next = ask(&next, "/", &[("if-none-match", &mark)]).await;
        assert_eq!(next.status(), StatusCode::OK, "there is a new version");

        let path = "/assets/console-1.wasm";
        let part = ask(&app, path, &[("accept-encoding", "gzip, br")]).await;
        assert_eq!(header(&part, CONTENT_TYPE), "application/wasm");
        assert_eq!(header(&part, CONTENT_ENCODING), "gzip");
        assert!(header(&part, CACHE_CONTROL).contains("immutable"));
        let part = ask(&app, path, &[]).await;
        assert_eq!(header(&part, CONTENT_ENCODING), "");
        for missing in ["/assets/console-1.wasm.gz", "/assets/..%2Findex.html"]
        {
            let answer = ask(&app, missing, &[]).await;
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{missing}");
        }
    }

    #[tokio::test]
    async fn a_server_without_the_files_says_so() {
        let app: Router = from(None);
        let page = ask(&app, "/", &[]).await;
        assert_eq!(page.status(), StatusCode::OK);
        assert!(header(&page, CONTENT_TYPE).starts_with("text/html"));
    }
}
