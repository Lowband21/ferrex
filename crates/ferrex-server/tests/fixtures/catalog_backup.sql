-- Exercise state a fresh scan cannot infer. The archive tests compare
-- every column, including IDs and counters, after restarting the server.
DO $$
DECLARE
    listener uuid;
    music uuid := uuidv7();
    anime uuid := uuidv7();
    image uuid := uuidv7();
    track uuid := uuidv7();
    list uuid := uuidv7();
    series_key uuid := uuidv7();
    film uuid := uuidv7();
BEGIN
    SELECT id INTO STRICT listener FROM users WHERE username='anna';
    INSERT INTO libraries(id,name,library_type,paths) VALUES
        (music,'Records','music',ARRAY['/home-fixture/music']),
        (anime,'Anime','mixed_video',ARRAY['/home-fixture/anime']);
    INSERT INTO catalog_items(library_id,id,kind,family,title) VALUES
        (music,image,'music.recording','music','Disc'),
        (music,track,'music.recording','music','Second interval'),
        (anime,series_key,'tv.series','mixed_video','Seaside'),
        (anime,film,'film.movie','mixed_video','Harbor');
    INSERT INTO catalog_cue_tracks
        (library_id,source_id,item_id,first_frame,after_frame,sample_rate,duration_ms)
        VALUES (music,image,track,7501,22501,44100,200000);
    INSERT INTO catalog_viewers
        (account_id,library_id,item_id,edit_revision,lyric_offset_ms,favorite,rating,plays,last_play)
        VALUES (listener,music,track,3,-150,true,4,1,now());
    INSERT INTO catalog_history
        (account_id,library_id,item_id,session_id,played_ms,counted_at,finished)
        VALUES (listener,music,track,uuidv7(),200000,now(),true);
    INSERT INTO catalog_playlists(library_id,id,owner_id,name,revision)
        VALUES (music,list,listener,'Favorites',5);
    INSERT INTO catalog_playlist_entries(library_id,playlist_id,item_id,position)
        VALUES (music,list,track,0),(music,list,track,1);
    INSERT INTO catalog_play_queues
        (account_id,library_id,id,sequence,content,lease_id,active_item,
         manifest_revision,items,original,cursor_index,repeat_mode,position_ms)
        VALUES (listener,music,uuidv7(),7,uuidv7(),uuidv7(),track,1,
                ARRAY[track,track],ARRAY[1,0],1,'all',35001);

    INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
        VALUES (anime,series_key,film,'story',0);
    INSERT INTO catalog_viewers
        (account_id,library_id,item_id,edit_revision,watch_order,dialogue,hide_episode_titles)
        VALUES (listener,anime,series_key,1,'story','ja/en',true);
    UPDATE libraries SET anime_profile=true WHERE library_type='tvshows';
    INSERT INTO profile_series_orders(account_id,series_id,scheme,revision)
        SELECT listener,id,'chronological',2 FROM series ORDER BY id LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'expected an existing series';
    END IF;
END $$;
