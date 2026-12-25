//! Films whose files turn out to have another title.

use std::collections::BTreeMap;

use uuid::Uuid;

use super::{
    Change, Tx, changed, lock_catalog, number, remove_files, set_media,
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

/// A film file that had another title until now.
pub(crate) struct FilmChange {
    old: Was,
    /// Those that get the title.
    files: Vec<Uuid>,
    /// The old film has other files, too.
    stays: bool,
    /// The old film itself has the title now.
    renamed: bool,
}

/// Makes room for a film if its file had another title until now. This comes
/// before the film is stored, and [`FilmChange::finish`] comes after that.
pub(crate) async fn prepare(
    tx: &mut Tx<'_>,
    movie: &MovieReference,
) -> Result<Option<FilmChange>> {
    let library = movie.library_id.to_uuid();
    let path = movie.file.path.to_string_lossy();
    let path: &str = &path;
    let tmdb_id = number(movie.tmdb_id)?;
    let old = sqlx::query_scalar!(
        r#"
        SELECT film.id
        FROM ferrex.media_files file
        JOIN ferrex.movie_references film
          ON film.id = file.media_id AND film.library_id = file.library_id
        WHERE file.library_id = $1 AND file.file_path = $2
          AND film.tmdb_id <> $3
        "#,
        library,
        path,
        tmdb_id,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(old) = old else { return Ok(None) };

    // Whoever stores a title locks its files first, then the catalog, and then
    // the title and accounts. What people decided comes after that.
    let (files, stays) = files_of(tx, old, movie).await?;
    lock_catalog(tx).await?;
    let film = sqlx::query_scalar!(
        "SELECT tmdb_id FROM ferrex.movie_references WHERE id = $1 FOR UPDATE",
        old,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let old = match film {
        Some(now) if now == tmdb_id => return Ok(None),
        Some(now) => Was {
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
    let renamed = !stays && known.is_none();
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
        files,
        stays,
        renamed,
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
/// somebody wants another title for them, and a file that is gone does not
/// hold a film back.
async fn files_of(
    tx: &mut Tx<'_>,
    film: Uuid,
    movie: &MovieReference,
) -> Result<(Vec<Uuid>, bool)> {
    let library = movie.library_id.to_uuid();
    let path = movie.file.path.to_string_lossy();
    let files = sqlx::query!(
        "SELECT id, file_path, is_available FROM ferrex.media_files
         WHERE media_id = $1 ORDER BY id FOR UPDATE",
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
            _ if !file.is_available || file.file_path == path => true,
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
            WHERE file.media_id = film.id AND file.is_available
              AND file.id <> ALL($2)
            ORDER BY file.discovered_at DESC, file.id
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
            set_media(tx, &self.files, film.id).await?;
        }
        let change = Change {
            old: self.old,
            new: film.id,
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
