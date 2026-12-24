use axum::{Extension, Json};
use ferrex_core::{
    api::{ApiResponse, types::native_capabilities::*},
    domain::content_access::AuthorizedCorpus,
};
use uuid::Uuid;

pub async fn get(
    Extension(c): Extension<AuthorizedCorpus>,
) -> Json<ApiResponse<NativeCapabilities>> {
    Json(ApiResponse::success(capabilities(c.server_id())))
}

/// What this server offers native clients; only the server ID depends on
/// the account's authority.
pub(crate) fn capabilities(server_id: Uuid) -> NativeCapabilities {
    NativeCapabilities {
        artwork: Some(ArtworkServiceCapabilities {
            version: ferrex_core::api::types::artwork::ARTWORK_VERSION,
            source_metadata_version: Some(ferrex_core::api::types::artwork::ARTWORK_SOURCE_METADATA_VERSION),
        }),
        schema_version: 1,
        server_id,
        home: Some(HomeServiceCapabilities {
            version: 1,
            channel_resume_version: Some(1),
            row_sources: Some(ferrex_core::domain::home::source_support(true)),
        }),
        history: Some(HistoryCapability {
            version: 1,
            import_version: 1,
        }),
        discovery_progress: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Query, http::Uri};
    use ferrex_client_core::home::HomeCapabilities;
    use ferrex_core::api::{routes::v1, types::home::HomeQuery};

    /// The native clients choose their Home read from this answer with
    /// ferrex-client-core. Each read it can choose must be one the Home
    /// handler's own extractor accepts (HomeQuery refuses unknown keys) with
    /// values its `read` admits. The test gate leaves ferrex-server out, so
    /// this runs by hand: `cargo test -p ferrex-server --lib client_core`.
    #[test]
    fn client_core_chooses_home_reads_this_server_accepts() {
        let server_id = Uuid::from_u128(0x5e);
        let current = capabilities(server_id);
        let mut legacy = capabilities(server_id);
        legacy.home.as_mut().expect("Home").row_sources = None;
        for (answer, sources_version, channel_resume_version) in
            [(current, Some(2), Some(1)), (legacy, None, None)]
        {
            let body = serde_json::to_vec(&ApiResponse::success(answer))
                .expect("capabilities serialise");
            let decoded = HomeCapabilities::decode(200, None, &body)
                .expect("client-core reads the capabilities");
            assert_eq!(decoded.server_id, server_id.to_string());
            let read = decoded.read.expect("this server's Home is readable");
            let uri: Uri = read.path.parse().expect("a path and query");
            assert_eq!(uri.path(), v1::home::ROOT);
            let Query(query) = Query::<HomeQuery>::try_from_uri(&uri)
                .expect("the Home handler's extractor reads the query");
            assert!(query.include_hidden);
            assert_eq!(query.limit, Some(read.item_limit));
            assert!((1..=40).contains(&read.item_limit));
            assert_eq!(query.sources_version, sources_version);
            assert_eq!(query.channel_resume_version, channel_resume_version);
            assert_eq!(read.sources_version, sources_version.unwrap_or(1));
            assert_eq!(read.channel_resume_version, channel_resume_version);
        }
    }
}
