-- Current execution authority and historical outcome are different facts.
-- Positive closure/explicit separate consent can retire authority without
-- rewriting the historical receipt. Presence expiry alone never does so.
SET search_path TO ferrex, public;

CREATE FUNCTION companion_execution_authority_retired(op companion_connected_operations)
RETURNS boolean LANGUAGE sql STABLE SET search_path TO ferrex, public AS $$
 SELECT EXISTS (
   SELECT 1 FROM companion_executor_closures c
   WHERE c.owner_id=op.owner_id AND c.previous_incarnation=op.incarnation
 ) OR EXISTS (
   SELECT 1 FROM companion_separate_starts s
   WHERE s.owner_id=op.owner_id AND s.previous_incarnation=op.incarnation
 ) OR EXISTS (
   SELECT 1 FROM companion_native_closures n
   WHERE n.owner_id=op.owner_id AND n.incarnation=op.incarnation
   AND n.control_epoch >= CASE op.kind
     WHEN 'command' THEN (op.request#>>'{expected,fence,control_epoch}')::bigint
     WHEN 'queue_boundary' THEN (op.request#>>'{snapshot,fence,control_epoch}')::bigint
     WHEN 'transfer_compensation' THEN (op.request#>>'{runtime,fence,control_epoch}')::bigint
     WHEN 'transfer' THEN CASE
       WHEN op.incarnation::text=op.request#>>'{source,incarnation}'
       THEN (op.request#>>'{request,source,expected,fence,control_epoch}')::bigint
       ELSE (op.request#>>'{request,destination,expected,fence,control_epoch}')::bigint
     END
   END
 );
$$;

CREATE VIEW companion_active_execution_claims AS
 SELECT o.* FROM companion_connected_operations o
 WHERE o.execution IN ('pending','authorized','unknown')
 AND NOT companion_execution_authority_retired(o);

-- One bounded current timeline per existing logical session. The clock UUID
-- invalidates observations across server process restarts, while session and
-- output ownership revisions retain their own meanings.
CREATE TABLE companion_session_timelines (
 owner_id uuid NOT NULL,
 session_id uuid NOT NULL,
 incarnation uuid NOT NULL,
 clock_id uuid NOT NULL,
 revision bigint NOT NULL CHECK(revision>0),
 timeline jsonb NOT NULL,
 updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(owner_id,session_id),
 FOREIGN KEY(owner_id,session_id)
   REFERENCES companion_playback_sessions(owner_id,id) ON DELETE CASCADE
);

-- Publication ordering is scoped to the actual server-owned socket connection,
-- independently of durable ReceiverSnapshot.sequence. Reconnect replaces this
-- baseline, allowing a reconstructed publisher to start its counter again while
-- callbacks from an old socket cannot alter current session/timeline facts.
ALTER TABLE companion_receivers
 ADD COLUMN live_publication_connection uuid,
 ADD COLUMN live_observation_sequence bigint NOT NULL DEFAULT 0,
 ADD COLUMN live_output_generation bigint NOT NULL DEFAULT 0;
