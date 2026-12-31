//! Films whose files turn out to have another title, or come from another
//! library.

use std::collections::BTreeMap;

use uuid::Uuid;

use super::{
    Change, Tx, changed, lock_catalog, number, remove_files, series, set_media,
};
use crate::{
    database::repositories::{
        match_verdicts::{Chosen, Was, chosen_on, same_film},
        watch_status::carried::{self, Move, Watchable},
    },
    domain::scan::actors::provider::evidence::Subject,
    error::Result,
    types::media::MovieReference,
};

/// A film file that had another title until now, or was in another library.
pub(crate) struct FilmChange {
    old: Was,
    library: Uuid,
    /// Those that get the title.
    files: Vec<Uuid>,
    /// The old film has other files, too.
    stays: bool,
    /// The old film itself has the title now.
    renamed: bool,
    /// An entry of an origin was taken for the old film.
    was_wrong: bool,
}

/// Makes room for a film if its file had another title until now, or is still
/// in a library that has none of its folders any more. This comes before the
/// film is stored, and [`FilmChange::finish`] comes after that.
pub(crate) async fn prepare(
    tx: &mut Tx<'_>,
    movie: &MovieReference,
) -> Result<Option<FilmChange>> {
    let library = movie.library_id.to_uuid();
    let path = movie.file.path.to_string_lossy();
    let path: &str = &path;
    let tmdb_id = number(movie.tmdb_id)?;
    let file = sqlx::query!(
        r#"
        SELECT file.id, file.library_id, film.id AS "film?",
               film.tmdb_id AS "tmdb_id?", file.origin_id
        FROM ferrex.media_files file
        LEFT JOIN ferrex.movie_references film
          ON film.id = file.media_id AND film.library_id = file.library_id
        WHERE file.file_path = $2
          AND CASE WHEN file.library_id = $1 THEN film.id IS NOT NULL AND film.tmdb_id IS DISTINCT FROM $3
              ELSE ferrex.place_in(file.library_id, $2) = $2 END
        "#,
        library,
        path,
        tmdb_id,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(file) = file else { return Ok(None) };
    let Some(old) = file.film else {
        // It was an episode there, and nothing about that is true for a film.
        series::take_over(tx, library, None, path).await?;
        remove_files(tx, &[file.id]).await?;
        return Ok(None);
    };
    let is_here = file.library_id == library;
    let was_wrong = file.origin_id.is_some() && file.tmdb_id != Some(tmdb_id);

    // Whoever stores a title locks its files first, then the catalog, and then
    // the title and accounts. What people decided comes after that.
    let (files, stays) = files_of(tx, old, movie, was_wrong).await?;
    lock_catalog(tx).await?;
    let film = sqlx::query_scalar!(
        "SELECT tmdb_id FROM ferrex.movie_references WHERE id = $1 FOR UPDATE",
        old,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let old = match film {
        Some(Some(now)) if now == tmdb_id && is_here => return Ok(None),
        Some(None) => return Err(changed()),
        Some(Some(now)) => Was {
            id: old,
            tmdb_id: now.unsigned_abs(),
        },
        None => return Err(changed()),
    };
    let known = sqlx::query_scalar!(
        "SELECT id FROM ferrex.movie_references
         WHERE library_id = $1 AND tmdb_id = $2 FOR UPDATE",
        library,
        tmdb_id,
    )
    .fetch_optional(&mut **tx)
    .await?;
    carried::lock_accounts(tx).await?;
    if !is_here {
        // This library has decided for itself what they are.
        sqlx::query!(
            "DELETE FROM ferrex.match_decisions
             WHERE file_id = ANY($1) AND library_id = $2",
            &files,
            file.library_id,
        )
        .execute(&mut **tx)
        .await?;
    }
    let renamed = is_here && !stays && known.is_none();
    if renamed {
        sqlx::query!(
            "UPDATE ferrex.movie_references SET tmdb_id = $2 WHERE id = $1",
            old.id,
            tmdb_id,
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(Some(FilmChange {
        old,
        library,
        files,
        stays,
        renamed,
        was_wrong,
    }))
}

/// Takes film files out of the library, because nobody knows any more what they
/// are.
pub(crate) async fn take_away(
    tx: &mut Tx<'_>,
    library: Uuid,
    paths: &[String],
) -> Result<()> {
    let files = sqlx::query!(
        r#"
        SELECT file.id, file.media_id AS film,
               file.is_available AND file.file_path <> ALL($2) AS "stays!"
        FROM ferrex.media_files file
        WHERE file.media_id IN (
            SELECT film.id
            FROM ferrex.media_files gone
            JOIN ferrex.movie_references film ON film.id = gone.media_id
            WHERE gone.library_id = $1 AND gone.file_path = ANY($2)
        )
        ORDER BY file.id
        FOR UPDATE OF file
        "#,
        library,
        paths,
    )
    .fetch_all(&mut **tx)
    .await?;
    lock_catalog(tx).await?;
    let mut films: BTreeMap<_, (Vec<_>, bool)> = BTreeMap::new();
    for file in files {
        let (going, stays) = films.entry(file.film).or_default();
        if file.stays {
            *stays = true;
        } else {
            going.push(file.id);
        }
    }
    for (film, (going, stays)) in films {
        if stays {
            leave(tx, film, &going).await?;
        } else {
            remove(tx, film).await?;
        }
        remove_files(tx, &going).await?;
    }
    Ok(())
}

/// Locks the files of a film. Returns those that go where this one goes, and
/// whether there are others. Versions of the film beside it go along, unless
/// somebody wants another title for them, or they are still in another library.
/// A file that is gone does not hold a film back.
///
/// If an entry of an origin `was_wrong`, it goes alone. Each of them says for
/// itself which film it is, and every other file, even one that is gone, is
/// still of the old one.
async fn files_of(
    tx: &mut Tx<'_>,
    film: Uuid,
    movie: &MovieReference,
    was_wrong: bool,
) -> Result<(Vec<Uuid>, bool)> {
    let library = movie.library_id.to_uuid();
    let path = movie.file.path.to_string_lossy();
    let files = sqlx::query!(
        r#"
        SELECT id, file_path, library_id,
               is_available AND (
                   missing_since IS NULL
                   OR ferrex.place_in(library_id, file_path) <> file_path
               ) AS "counts!"
        FROM ferrex.media_files
        WHERE media_id = $1
        ORDER BY id
        FOR UPDATE
        "#,
        film,
    )
    .fetch_all(&mut **tx)
    .await?;
    if !files.iter().any(|file| file.file_path == path) {
        return Err(changed());
    }
    let (mut going, mut stays) = (Vec::new(), false);
    for file in files {
        let chosen =
            chosen_on(tx, library, Subject::Film, &file.file_path).await?;
        let goes = match chosen {
            _ if file.file_path == path => true,
            _ if was_wrong => false,
            _ if !file.counts => true,
            _ if file.library_id != library => false,
            Some(chosen) => chosen.tmdb_id == Some(movie.tmdb_id),
            None => same_film(&file.file_path, &path),
        };
        if goes {
            going.push(file.id);
        } else {
            stays = true;
        }
    }
    Ok((going, stays))
}

/// Lets a film go by one of its other files.
async fn leave(tx: &mut Tx<'_>, film: Uuid, files: &[Uuid]) -> Result<()> {
    sqlx::query!(
        r#"
        UPDATE ferrex.movie_references film
        SET file_id = (
            SELECT file.id
            FROM ferrex.media_files file
            WHERE file.media_id = film.id AND file.id <> ALL($2)
            ORDER BY file.is_available DESC, file.origin_id IS NOT NULL,
                     file.discovered_at DESC, file.id
            LIMIT 1
        )
        WHERE film.id = $1 AND film.file_id = ANY($2)
        "#,
        film,
        files,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn remove(tx: &mut Tx<'_>, film: Uuid) -> Result<()> {
    sqlx::query!("DELETE FROM ferrex.movie_references WHERE id = $1", film)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The title that somebody chose for a film file. No other one can be stored
/// from then on.
pub(crate) async fn chosen(
    tx: &mut Tx<'_>,
    movie: &MovieReference,
) -> Result<Option<Chosen>> {
    let path = movie.file.path.to_string_lossy();
    let library = movie.library_id.to_uuid();
    let chosen = chosen_on(tx, library, Subject::Film, &path).await?;
    let wanted = chosen.as_ref().and_then(|chosen| chosen.tmdb_id);
    if wanted.is_some_and(|wanted| wanted != movie.tmdb_id) {
        return Err(changed());
    }
    Ok(chosen)
}

/// The id for a film that the library does not have yet. One that comes back
/// gets the id that it had.
pub(crate) async fn id_for(
    tx: &mut Tx<'_>,
    movie: &MovieReference,
    chosen: Option<&Chosen>,
) -> Result<Uuid> {
    let new = movie.id.to_uuid();
    let Some((_, was)) = chosen.and_then(Chosen::back) else {
        return Ok(new);
    };
    let is_taken = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT FROM ferrex.movie_references WHERE id = $1
        ) AS "taken!"
        "#,
        was.id,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(if is_taken { new } else { was.id })
}

impl FilmChange {
    /// Takes everything else to the film that the file has now.
    pub(crate) async fn finish(
        self,
        tx: &mut Tx<'_>,
        film: Was,
        chosen: Option<&Chosen>,
    ) -> Result<()> {
        if !self.renamed {
            set_media(tx, &self.files, film.id, self.library).await?;
        }
        if self.was_wrong && self.stays {
            // Nobody can say whether somebody has seen this one or a file that
            // really is the old film, so everything stays with that.
            return leave(tx, self.old.id, &self.files).await;
        }
        let change = Change {
            old: self.old,
            new: film.id,
            library: self.library,
            seasons: Vec::new(),
            moves: vec![Move {
                from: Watchable::film(self.old.id, self.old.tmdb_id),
                into: Watchable::film(film.id, film.tmdb_id),
            }],
            stays: self.stays,
            is_elsewhere: false,
        };
        change.carry(tx, chosen).await?;
        if self.stays {
            leave(tx, self.old.id, &self.files).await?;
        } else if !self.renamed {
            remove(tx, self.old.id).await?;
        }
        Ok(())
    }
}
