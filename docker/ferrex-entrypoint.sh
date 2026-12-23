#!/usr/bin/env bash
set -euo pipefail

SERVER_BINARY=${SERVER_BINARY:-/usr/local/bin/ferrex-server}
SERVER_USER=${SERVER_USER:-ferrex}
SERVER_GROUP=${SERVER_GROUP:-ferrex}
CACHE_ROOT=${CACHE_ROOT:-/app/cache}
PUID=${PUID:-}
PGID=${PGID:-}
UMASK=${UMASK:-}

warn() {
  >&2 echo "warning: $*"
}

# `docker exec CONTAINER ferrex-entrypoint.sh ferrexctl hardware` tries what
# films are converted with, as the account the server runs under.
if [ "${1:-}" = "ferrexctl" ]; then
  SERVER_BINARY=ferrexctl
  shift
fi

# The groups that may open the graphics devices this container was given. They
# are the host's and have no names here. Root's own group is left out.
device_groups() {
  local node
  for node in /dev/dri/renderD* /dev/nvidia*; do
    if [ -c "${node}" ]; then
      stat -c %g "${node}"
    fi
  done | sort -nu | sed '/^0$/d'
}

# Ensure the cache root and expected subdirectories exist so we can fix ownership.
for dir in \
  "${CACHE_ROOT}" \
  "${CACHE_ROOT}/images" \
  "${CACHE_ROOT}/transcode" \
  "${CACHE_ROOT}/thumbnails"; do
  if [ ! -d "${dir}" ]; then
    mkdir -p "${dir}"
  fi
done

# Optional umask (common in Unraid templates)
if [ -n "${UMASK}" ]; then
  umask "${UMASK}" || warn "invalid UMASK '${UMASK}' (expected e.g. 0022)"
fi

if [ -n "${PUID}" ] || [ -n "${PGID}" ]; then
  if [ -z "${PUID}" ] || [ -z "${PGID}" ]; then
    warn "PUID/PGID override requires both PUID and PGID; ignoring override"
  else
    SERVER_USER="${PUID}"
    SERVER_GROUP="${PGID}"
  fi
fi

# If running as root inside the container, chown the cache and drop privileges to
# SERVER_USER:SERVER_GROUP. On rootless runs (e.g., podman with --user), we
# execute directly to avoid EPERM when switching users.
if [ "$(id -u)" = "0" ]; then
  if chown -R "${SERVER_USER}:${SERVER_GROUP}" "${CACHE_ROOT}"; then
    groups=(--groups "$( (echo "${SERVER_GROUP}"; device_groups) | paste -sd, -)")
    # Rootless Podman can hand on the groups of whoever runs it. They have no
    # number in here, so that they are lost once others are named.
    if id -G | grep -qw 65534; then
      groups=(--keep-groups)
    fi
    exec env HOME=/app setpriv --reuid "${SERVER_USER}" \
      --regid "${SERVER_GROUP}" "${groups[@]}" "${SERVER_BINARY}" "$@"
  fi
  >&2 echo "warning: failed to set cache ownership; starting ${SERVER_BINARY} as root"
  exec "${SERVER_BINARY}" "$@"
else
  echo "info: running as UID $(id -u):$(id -g)"
  exec "${SERVER_BINARY}" "$@"
fi
