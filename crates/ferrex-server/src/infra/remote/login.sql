SELECT d.id AS "device_session_id!", d.metadata AS "metadata?",
       d.device_name AS "device_name?",
       (d.trusted_until IS NULL OR d.trusted_until > NOW()) AS "unexpired!"
FROM auth_sessions s
JOIN users u ON u.id = s.user_id AND u.is_active
JOIN auth_device_sessions d
    ON d.id = s.device_session_id AND d.user_id = s.user_id
WHERE s.id = $1 AND s.user_id = $2
  AND NOT s.revoked AND s.revoked_at IS NULL AND s.expires_at > NOW()
  AND (s.scope = 'full' OR (s.scope = 'playback'
       AND s.metadata->>'ferrex_pin_login_v1' = 'true'))
  AND d.status::text IN ('pending', 'trusted') AND d.revoked_at IS NULL
  AND (d.locked_until IS NULL OR d.locked_until <= NOW())
