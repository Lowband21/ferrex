-- Cap movies per batch at 250 (MOVIE_BATCH_MAX_MOVIES in ferrex-flatbuffers'
-- batch_data, which the server checks on library create and update). Clients
-- sync a movie library one batch per request and iOS refuses an answer over
-- 32 MiB; a batch of 250 movies averaging up to 428 credits encodes under
-- 30 MiB (ferrex-flatbuffers' batch_data budget test). 250 is also the API's
-- and Android's default for new libraries.
--
-- A library above the cap is lowered to it, and so is its allocation cursor,
-- so batches allocated from now on hold at most 250 movies; a cursor already
-- past 250 in its current batch closes that batch on its next allocation.
-- Batches that already hold more keep their movies: a movie's batch is part of
-- its key in every movie child table. Resetting the library numbers them again
-- at the stored, now capped, size.
--
-- The size is otherwise frozen once a library has movies, so the guard trigger
-- is held off for this one update.
ALTER TABLE ferrex.libraries DISABLE TRIGGER libraries_prevent_movie_ref_batch_size_change;
UPDATE ferrex.libraries SET movie_ref_batch_size = 250 WHERE movie_ref_batch_size > 250;
ALTER TABLE ferrex.libraries ENABLE TRIGGER libraries_prevent_movie_ref_batch_size_change;

UPDATE ferrex.movie_reference_batch_cursor SET batch_size = 250 WHERE batch_size > 250;

ALTER TABLE ferrex.libraries
    ADD CONSTRAINT libraries_movie_ref_batch_size_max CHECK (movie_ref_batch_size <= 250);
ALTER TABLE ferrex.movie_reference_batch_cursor
    ADD CONSTRAINT movie_reference_batch_cursor_batch_size_max CHECK (batch_size <= 250);
