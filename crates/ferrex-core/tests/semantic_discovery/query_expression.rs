use super::*;
use ferrex_core::{
    database::repository_ports::query::QueryRepository,
    query::{
        expression::*,
        types::{MediaQuery, Pagination},
    },
};
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn shared_expression_authorization_pagination_and_unknown_negation(
    pool: PgPool,
) {
    let f = fixture(&pool, 35).await;
    let hidden = fixture(&pool, 3).await;
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT id,tmdb_id,title FROM movie_references ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for (id, tmdb_id, title) in &rows {
        let data = json!({"id":tmdb_id,"title":title,"release_date":"1985-01-01","crew":[{"id":7,"name":"A Director","job":"Director","department":"Directing"},{"id":8,"name":"A Producer","job":"Producer","department":"Production"}],"metadata_coverage":[{"field":"title","scope":"movie"},{"field":"release_date","scope":"movie"},{"field":"crew","scope":"movie"}]});
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())").bind(id).bind(tmdb_id).bind(data).execute(&pool).await.unwrap();
    }
    let repo = PostgresQueryRepository::new(pool.clone());
    let expression=compile_builder("era(1980,1989) and credit(person=7,kind='crew',job='Director') and not credit(person=7,kind='crew',job='Producer')").unwrap();
    let query = MediaQuery {
        expression: Some(expression.clone()),
        pagination: Pagination {
            offset: 0,
            limit: 100,
        },
        ..Default::default()
    };
    assert!(
        repo.query_media(&query).await.is_err(),
        "uncapability-gated legacy query must reject AST"
    );
    let all = repo
        .query_media_authorized(&query, &f.corpus)
        .await
        .unwrap();
    assert_eq!(
        all.len(),
        35,
        "all qualifying matches survive the legacy default count"
    );
    let page = repo
        .query_media_authorized(
            &MediaQuery {
                pagination: Pagination {
                    offset: 12,
                    limit: 9,
                },
                ..query.clone()
            },
            &f.corpus,
        )
        .await
        .unwrap();
    assert_eq!(
        page.iter().map(|v| v.id).collect::<Vec<_>>(),
        all[12..21].iter().map(|v| v.id).collect::<Vec<_>>()
    );
    let ids: Vec<_> = all.iter().map(|v| v.id).collect();
    let projected = repo.query_metadata_for_ids(&f.corpus, &ids).await.unwrap();
    assert_eq!(projected.len(), 35);
    assert!(
        projected
            .iter()
            .all(|(_, m)| expression.evaluate(m).truth == TruthValue::True),
        "Discover and library evaluate identical metadata and expression"
    );
    let hidden_id = hidden.request.pinned_media_ids[0];
    assert!(
        repo.query_metadata_for_ids(&f.corpus, &[hidden_id])
            .await
            .unwrap()
            .is_empty()
    );
    let unknown = repo
        .query_media_authorized(
            &MediaQuery {
                expression: Some(
                    compile_builder("not eq('keyword','war')").unwrap(),
                ),
                ..query.clone()
            },
            &f.corpus,
        )
        .await
        .unwrap();
    assert!(
        unknown.is_empty(),
        "unfetched keyword absence cannot satisfy NOT"
    );
    let mut tx = pool.begin().await.unwrap();
    let exact=ferrex_core::database::repositories::query_expression::query_metadata_for_ids_in_connection(&mut tx,&f.corpus,&ids[..2]).await.unwrap();
    assert_eq!(exact.len(), 2);
    tx.rollback().await.unwrap();
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(ids[0].as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        repo.query_metadata_for_ids(&f.corpus, &ids[..1])
            .await
            .unwrap()
            .is_empty(),
        "availability fencing applies during revalidation"
    );
}
