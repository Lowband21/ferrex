-- Confirmation refers to one specific observed file. It is only consumed
-- by a subsequent checked scan and is never copied to a new installation.
ALTER TABLE ferrex.catalog_review_sources
    ADD COLUMN pending_audio jsonb CHECK (jsonb_typeof(pending_audio)='object'),
    ADD COLUMN retain_audio boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT audio_confirmation_requires_snapshot
      CHECK (NOT retain_audio OR pending_audio IS NOT NULL);
