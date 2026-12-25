#![cfg(feature = "database")]
//! What TMDB itself says to a key that it does not know. This needs the
//! network, so it only runs when somebody asks for it:
//!
//!     cargo test -p ferrex-core --test tmdb_refusal -- --ignored

use ferrex_core::infra::media::providers::tmdb_api_provider::{
    MetadataChoice, ProviderError, TmdbApiProvider,
};

fn is_refused<T>(answer: Result<T, ProviderError>) -> bool {
    match answer {
        Err(ProviderError::InvalidApiKey) => true,
        Err(other) => panic!("{other}"),
        Ok(_) => false,
    }
}

#[tokio::test]
#[ignore = "asks TMDB"]
async fn a_wrong_key_is_refused_by_that_name_in_every_answer() {
    let key = "0123456789abcdef0123456789abcdef";
    // Once it has heard a refusal, a provider answers by itself for a while.
    let tmdb = || {
        TmdbApiProvider::with(MetadataChoice {
            api_key: Some(key.into()),
            ..MetadataChoice::default()
        })
    };
    assert!(is_refused(tmdb().try_key(key).await));
    // Some requests go through a library, and others are our own.
    let title = "Metropolis";
    let films = tmdb();
    assert!(is_refused(
        films.search_movies(title, None, None, None).await
    ));
    let series = tmdb();
    assert!(is_refused(
        series.search_series(title, None, None, None).await
    ));
    assert!(is_refused(tmdb().get_movie(19, None).await));
    let years = tmdb();
    let year = years.discover_movies_by_year(1927, 1, None, None);
    assert!(is_refused(year.await));
}
