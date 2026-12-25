-- Set once the settings that earlier versions kept in this database have
-- moved into the server's own files. The rows themselves stay, so that an
-- earlier version still finds them.
CREATE TABLE ferrex.settings_moved (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    moved_at timestamp with time zone NOT NULL DEFAULT now()
);
