-- What the server's owner lets it convert. At most one row: none stands for
-- the defaults, which are in the code.
CREATE TABLE ferrex.conversion_limits (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    limits jsonb NOT NULL,
    updated_at timestamp with time zone NOT NULL DEFAULT now(),
    updated_by uuid REFERENCES ferrex.users(id) ON DELETE SET NULL
);
