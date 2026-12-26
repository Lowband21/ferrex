-- Only a reason that a viewer explicitly chose. Membership is always computed
-- from the current visible library. Deleting the account deletes every key.
CREATE TABLE ferrex.connection_interests (
    account_id uuid NOT NULL REFERENCES ferrex.users(id) ON DELETE CASCADE,
    id uuid NOT NULL DEFAULT uuidv7() UNIQUE,
    topic text NOT NULL CHECK (octet_length(topic) BETWEEN 1 AND 256),
    PRIMARY KEY (account_id, topic)
);
