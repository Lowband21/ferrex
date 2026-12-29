SELECT a.file_path AS "file_path!", a.source_stamp AS "source_stamp!",
       a.duration_ms AS "duration_ms!", a.revision AS "revision!",
       a.warning AS "warning!", a.policy AS "policy?", a.approved AS "approved?",
       m.recognized AS "recognized!", m.sidecar AS "sidecar?", m.edited AS "edited?",
       m.sidecar_pending AS "sidecar_pending!", m.edit_stamp AS "edit_stamp?", m.previous_edit AS "previous_edit?",
       m.suggestions AS "suggestions!", m.reports AS "reports!", a.template_held AS "template_held!"
FROM playback_marker_active a
JOIN playback_markers m ON m.file_id=a.file_id AND m.revision=a.revision
JOIN users u ON u.id=$1 AND u.is_active
WHERE a.file_id=$2 AND ferrex.content_account_can_read_library(u.id,a.library_id)
