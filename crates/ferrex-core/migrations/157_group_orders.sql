-- An invitation admits an exact cut, never a readable playlist station.
-- Keep the group identity and the account/login binding through late EOF.
ALTER TABLE ferrex.catalog_leases
    ADD COLUMN group_order boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT group_order_binding CHECK (
        NOT group_order OR (playlist_occurrence IS NOT NULL
                            AND playlist_station IS NOT NULL
                            AND continued_session IS NOT NULL)
    );
