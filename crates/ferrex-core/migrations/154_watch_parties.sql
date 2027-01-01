-- Watch parties and groups of devices go on after the server restarts. The
-- hub owns them. It writes a row whenever a party changes, every minute while
-- one plays and as the server stops. It reads the rows once, as it starts.
-- Nothing else may take them for what plays now.
CREATE TABLE ferrex.watch_parties (
    room uuid PRIMARY KEY,
    saved jsonb NOT NULL,
    saved_at timestamptz NOT NULL DEFAULT now()
);
