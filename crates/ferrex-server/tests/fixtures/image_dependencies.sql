-- Disposable synthetic catalog only. Build unrelated rows without hundreds of
-- thousands of archive callbacks, then restore every trigger before exercising
-- the real image repository, archive owners, publication and prepared readers.
BEGIN;
SET LOCAL session_replication_role = replica;
CREATE FUNCTION pg_temp.image_fixture_id(bigint) RETURNS uuid
LANGUAGE sql IMMUTABLE AS $$ SELECT lpad(to_hex($1),32,'0')::uuid $$;

INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes)
SELECT pg_temp.image_fixture_id(n),'Synthetic image dependencies '||n,
       CASE WHEN n IN (10,12) THEN 'movies' ELSE 'tvshows' END,
       ARRAY['/synthetic/not-scanned'],false,false FROM generate_series(10,13) n;
INSERT INTO persons(id,tmdb_id,name) VALUES
    (pg_temp.image_fixture_id(20),9000000,'Target synthetic person'),
    (pg_temp.image_fixture_id(21),9000001,'Unrelated synthetic person');
INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,iso_lang,vote_avg,vote_cnt,is_primary)
SELECT pg_temp.image_fixture_id(100+n),'profile','/synthetic/image-epoch-'||n||'.jpg',
       pg_temp.image_fixture_id(20),'person',400,600,'',0,0,true FROM generate_series(0,31) n;
INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES
    (pg_temp.image_fixture_id(30),'poster','/synthetic/padding-poster.jpg',pg_temp.image_fixture_id(1000001),'movie',400,600,0,0,true),
    (pg_temp.image_fixture_id(31),'profile','/synthetic/padding-profile.jpg',pg_temp.image_fixture_id(21),'person',400,600,0,0,true),
    (pg_temp.image_fixture_id(32),'thumbnail','/synthetic/padding-still.jpg',pg_temp.image_fixture_id(4000001),'episode',400,225,0,0,true);

-- Ten distinct target archives exercise every image backlink independently.
-- A fourth movie archive is an unaffected control.
INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
SELECT pg_temp.image_fixture_id(1100+n),pg_temp.image_fixture_id(10),pg_temp.image_fixture_id(1000+n),
       'movie','/synthetic/target/movie-'||n,n||'.mkv',1 FROM generate_series(0,3) n;
INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
SELECT pg_temp.image_fixture_id(1000+n),pg_temp.image_fixture_id(10),pg_temp.image_fixture_id(1100+n),
       1000+n,'Synthetic target movie '||n,n+1 FROM generate_series(0,3) n;
INSERT INTO movie_reference_batches(library_id,batch_id,batch_size)
SELECT pg_temp.image_fixture_id(10),n,100 FROM generate_series(1,4) n;
INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id,primary_backdrop_image_id)
SELECT pg_temp.image_fixture_id(1000+n),pg_temp.image_fixture_id(10),n+1,1000+n,'Synthetic target movie '||n,
       pg_temp.image_fixture_id(CASE WHEN n=0 THEN 100 ELSE 30 END),
       CASE WHEN n=1 THEN pg_temp.image_fixture_id(100) END FROM generate_series(0,3) n;
INSERT INTO series(id,library_id,tmdb_id,title)
SELECT pg_temp.image_fixture_id(2000+n),pg_temp.image_fixture_id(11),2000+n,'Synthetic target series '||n FROM generate_series(0,6) n;
INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id)
SELECT pg_temp.image_fixture_id(2100+n),pg_temp.image_fixture_id(2000+n),pg_temp.image_fixture_id(11),1,2000+n FROM generate_series(0,6) n;
INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
SELECT pg_temp.image_fixture_id(2300+n),pg_temp.image_fixture_id(11),pg_temp.image_fixture_id(2200+n),
       'episode','/synthetic/target/episode-'||n,n||'.mkv',1 FROM generate_series(0,6) n;
INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
SELECT pg_temp.image_fixture_id(2200+n),pg_temp.image_fixture_id(2000+n),pg_temp.image_fixture_id(2100+n),
       pg_temp.image_fixture_id(2300+n),1,1,2000+n FROM generate_series(0,6) n;
INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id,primary_backdrop_image_id)
SELECT pg_temp.image_fixture_id(2000+n),2000+n,'Synthetic target series '||n,
       pg_temp.image_fixture_id(CASE WHEN n=0 THEN 100 ELSE 30 END),
       CASE WHEN n=1 THEN pg_temp.image_fixture_id(100) END FROM generate_series(0,6) n;
INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id)
SELECT pg_temp.image_fixture_id(2100+n),2100+n,'Season 1',
       pg_temp.image_fixture_id(CASE WHEN n=2 THEN 100 ELSE 30 END) FROM generate_series(0,6) n;
INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number,primary_thumbnail_image_id)
SELECT pg_temp.image_fixture_id(2200+n),2200+n,'Episode 1',1,1,
       pg_temp.image_fixture_id(CASE WHEN n=3 THEN 100 ELSE 32 END) FROM generate_series(0,6) n;
INSERT INTO movie_cast(movie_id,library_id,batch_id,person_tmdb_id,person_id,"character",profile_image_id)
VALUES(pg_temp.image_fixture_id(1002),pg_temp.image_fixture_id(10),3,9000000,pg_temp.image_fixture_id(20),'Target role',pg_temp.image_fixture_id(100));
INSERT INTO series_cast(series_id,person_tmdb_id,person_id,"character",profile_image_id)
VALUES(pg_temp.image_fixture_id(2004),9000000,pg_temp.image_fixture_id(20),'Target role',pg_temp.image_fixture_id(100));
INSERT INTO episode_cast(episode_id,person_tmdb_id,person_id,"character",profile_image_id)
VALUES(pg_temp.image_fixture_id(2205),9000000,pg_temp.image_fixture_id(20),'Target role',pg_temp.image_fixture_id(100));
INSERT INTO episode_guest_stars(episode_id,person_tmdb_id,person_id,"character",profile_image_id)
VALUES(pg_temp.image_fixture_id(2206),9000000,pg_temp.image_fixture_id(20),'Target role',pg_temp.image_fixture_id(100));

-- 10000 rows in each metadata relation and 100000 rows in each cast relation,
-- with real canonical references/files and unrelated primary/profile images.
INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
SELECT pg_temp.image_fixture_id(5000000+n),pg_temp.image_fixture_id(12),pg_temp.image_fixture_id(1000000+n),
       'movie','/synthetic/padding/movie-'||n,n||'.mkv',1 FROM generate_series(1,10000) n;
INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
SELECT pg_temp.image_fixture_id(1000000+n),pg_temp.image_fixture_id(12),pg_temp.image_fixture_id(5000000+n),
       1000000+n,'Unrelated movie '||n,(n-1)/100+1 FROM generate_series(1,10000) n;
INSERT INTO movie_reference_batches(library_id,batch_id,batch_size)
SELECT pg_temp.image_fixture_id(12),n,100 FROM generate_series(1,100) n;
INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id,primary_backdrop_image_id)
SELECT pg_temp.image_fixture_id(1000000+n),pg_temp.image_fixture_id(12),(n-1)/100+1,1000000+n,'Unrelated movie '||n,
       pg_temp.image_fixture_id(30),pg_temp.image_fixture_id(30) FROM generate_series(1,10000) n;
INSERT INTO series(id,library_id,tmdb_id,title)
SELECT pg_temp.image_fixture_id(2000000+n),pg_temp.image_fixture_id(13),2000000+n,'Unrelated series '||n FROM generate_series(1,10000) n;
INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id)
SELECT pg_temp.image_fixture_id(3000000+n),pg_temp.image_fixture_id(2000000+n),pg_temp.image_fixture_id(13),1,2000000+n FROM generate_series(1,10000) n;
INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
SELECT pg_temp.image_fixture_id(6000000+n),pg_temp.image_fixture_id(13),pg_temp.image_fixture_id(4000000+n),
       'episode','/synthetic/padding/episode-'||n,n||'.mkv',1 FROM generate_series(1,10000) n;
INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
SELECT pg_temp.image_fixture_id(4000000+n),pg_temp.image_fixture_id(2000000+n),pg_temp.image_fixture_id(3000000+n),
       pg_temp.image_fixture_id(6000000+n),1,1,2000000+n FROM generate_series(1,10000) n;
INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id,primary_backdrop_image_id)
SELECT pg_temp.image_fixture_id(2000000+n),2000000+n,'Unrelated series '||n,pg_temp.image_fixture_id(30),pg_temp.image_fixture_id(30) FROM generate_series(1,10000) n;
INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id)
SELECT pg_temp.image_fixture_id(3000000+n),3000000+n,'Season 1',pg_temp.image_fixture_id(30) FROM generate_series(1,10000) n;
INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number,primary_thumbnail_image_id)
SELECT pg_temp.image_fixture_id(4000000+n),4000000+n,'Episode 1',1,1,pg_temp.image_fixture_id(32) FROM generate_series(1,10000) n;
INSERT INTO movie_cast(movie_id,library_id,batch_id,person_tmdb_id,person_id,"character",profile_image_id)
SELECT pg_temp.image_fixture_id(1000000+n),pg_temp.image_fixture_id(12),(n-1)/100+1,9000001,
       pg_temp.image_fixture_id(21),'Unrelated role '||role,pg_temp.image_fixture_id(31)
FROM generate_series(1,10000) n CROSS JOIN generate_series(1,10) role;
INSERT INTO series_cast(series_id,person_tmdb_id,person_id,"character",profile_image_id)
SELECT pg_temp.image_fixture_id(2000000+n),9000001,pg_temp.image_fixture_id(21),'Unrelated role '||role,pg_temp.image_fixture_id(31)
FROM generate_series(1,10000) n CROSS JOIN generate_series(1,10) role;
INSERT INTO episode_cast(episode_id,person_tmdb_id,person_id,"character",profile_image_id)
SELECT pg_temp.image_fixture_id(4000000+n),9000001,pg_temp.image_fixture_id(21),'Unrelated role '||role,pg_temp.image_fixture_id(31)
FROM generate_series(1,10000) n CROSS JOIN generate_series(1,10) role;
INSERT INTO episode_guest_stars(episode_id,person_tmdb_id,person_id,"character",profile_image_id)
SELECT pg_temp.image_fixture_id(4000000+n),9000001,pg_temp.image_fixture_id(21),'Unrelated role '||role,pg_temp.image_fixture_id(31)
FROM generate_series(1,10000) n CROSS JOIN generate_series(1,10) role;
COMMIT;

ANALYZE movie_metadata;
ANALYZE series_metadata;
ANALYZE season_metadata;
ANALYZE episode_metadata;
ANALYZE movie_cast;
ANALYZE series_cast;
ANALYZE episode_cast;
ANALYZE episode_guest_stars;
ANALYZE movie_references;
ANALYZE series;
ANALYZE season_references;
ANALYZE episode_references;

-- Normal triggers are active for all production operations below this point.
UPDATE movie_references SET title=title||' ready' WHERE library_id=pg_temp.image_fixture_id(10);
UPDATE series SET title=title||' ready' WHERE library_id=pg_temp.image_fixture_id(11);
