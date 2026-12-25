#!/usr/bin/env bash
# Tries the container image as people use it, on a machine with Docker or
# Podman. It needs curl, and root or a member of the group docker.
#
#   nix build .#ferrex-image && ./result | docker load
#   scripts/qa/image-trial.sh ferrex-server:unversioned
#
# RUNTIME=podman tries Podman, PORT another port than 3900. Everything happens
# in a new folder below /tmp, which stays if something fails.
#
#   nix build .#ferrex-image.trial
#
# does all of this in virtual machines instead, and only needs KVM.
set -Eeuo pipefail

IMAGE="${1:?name the image, as in: $0 ferrex-server:unversioned}"
RUNTIME="${RUNTIME:-docker}"
PORT="${PORT:-3900}"
NAME="ferrex-trial-$$"
EXAMPLES="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d /tmp/ferrex-trial.XXXXXX)"
trap 'gave_up $LINENO' ERR

gave_up() {
	# What fails inside of $(...) is told once, by whoever asked for it.
	((BASH_SUBSHELL == 0)) || exit 1
	echo "FAILED at line $1. The folder is $WORK, and the container said:" >&2
	logs | tail -30 >&2
	remove
	exit 1
}
logs() { "$RUNTIME" logs "$NAME" 2>&1 || true; }
remove() { "$RUNTIME" rm -f "$NAME" "$NAME-database" >/dev/null 2>&1 || true; }
inside() { "$RUNTIME" exec "$NAME" "$@"; }
say() { printf '\n== %s\n' "$*"; }
ok() { printf 'ok  %s\n' "$*"; }

# expect WHAT FOUND WANTED, where WANTED can be a pattern.
expect() {
	# shellcheck disable=SC2053
	if [[ "$2" != $3 ]]; then
		echo "$1: found '$2' instead of '$3'" >&2
		return 1
	fi
	ok "$1"
}

# start FOLDER [OPTIONS...]: runs the image as the guides say.
start() {
	local folder="$1"
	shift
	remove
	# Docker makes the folder itself, as root. Podman expects it.
	if [[ "$RUNTIME" != docker ]]; then mkdir -p "$WORK/$folder"; fi
	"$RUNTIME" run -d --name "$NAME" -p "$PORT:3000" \
		-v "$WORK/$folder:/config" -v "$WORK/media:/media:ro" "$@" "$IMAGE" >/dev/null
}

wait_until_well() {
	local since=$SECONDS
	until curl -fsS "http://127.0.0.1:$PORT/health" >/dev/null 2>&1; do
		[[ "$("$RUNTIME" inspect -f '{{.State.Running}}' "$NAME")" == true ]]
		((SECONDS - since < 180))
		sleep 0.5
	done
	ok "it answers after $((SECONDS - since)) seconds"
}

# owners FOLDER: whom the files belong to, seen from the machine.
owners() { find "$WORK/$1" -printf '%U:%G\n' | sort -u | paste -sd' '; }

# strangers USER: processes in the container that run as somebody else. The
# shell that looks is one of root, because `exec` starts it that way.
strangers() {
	# shellcheck disable=SC2016
	inside sh -c 'for p in /proc/[0-9]*; do
		[ "$p" = "/proc/$$" ] || { read -r n < "$p/comm"; u=$(sed -n "s/^Uid:\t\([0-9]*\).*/\1/p" "$p/status"); echo "$u $n"; }
	done 2>/dev/null' | grep -v -e "^$1 " -e '^0 sh$' -e '^0 sed$' -e '^ ' || true
}

mkdir "$WORK/media"

say "An empty folder that Docker makes itself"
start one -e PUID=1500 -e PGID=1600 -e UMASK=027
wait_until_well
logs | grep -o 'setup code is [0-9A-Z-]*'
expect "all files belong to the chosen user" "$(owners one)" 1500:1600
expect "the first process is the server" "$(inside cat /proc/1/comm)" '*ferrex*'
expect "no process of root stays" "$(strangers 1500)" ''
inside test -e /usr/share/zoneinfo/Europe/Berlin
inside ferrex-server health
inside ferrex-server backup make >/dev/null
expect "a command leaves no files of root" "$(owners one)" 1500:1600
for _ in $(seq 60); do
	state="$("$RUNTIME" inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{end}}' "$NAME")"
	[[ "$state" == starting ]] || break
	sleep 1
done
echo "    the runtime calls it: ${state:-nothing, it has no health check}"

say "Stopping and starting"
before=$SECONDS
"$RUNTIME" stop "$NAME" >/dev/null
expect "it stopped by itself after $((SECONDS - before)) seconds" \
	"$("$RUNTIME" inspect -f '{{.State.ExitCode}}' "$NAME")" 0
"$RUNTIME" start "$NAME" >/dev/null
wait_until_well
"$RUNTIME" kill "$NAME" >/dev/null
"$RUNTIME" start "$NAME" >/dev/null
wait_until_well
ok "it came back after it was killed"

say "Another owner"
start one -e PUID=1700 -e PGID=1700
wait_until_well
expect "all files changed hands" "$(owners one)" 1700:1700

say "Started as a user that has no name"
mkdir "$WORK/two"
if chown 1234:1234 "$WORK/two" 2>/dev/null; then
	start two --user 1234:1234 --read-only
	wait_until_well
	expect "it works, and writes nowhere else" "$(owners two)" 1234:1234
else
	echo "    skipped, only root can give the folder away"
fi

say "Without a folder"
remove
"$RUNTIME" run -d --name "$NAME" -p "$PORT:3000" "$IMAGE" >/dev/null
wait_until_well
sleep 2
expect "it says that nothing would be kept" "$(logs)" '*Everything is lost when the container is updated*'

say "Compose, from an empty folder"
if "$RUNTIME" compose version >/dev/null 2>&1; then
	for example in docker-compose docker-compose.postgres; do
		remove
		if [[ "$example" == *postgres ]] &&
			! "$RUNTIME" image inspect postgres:17 >/dev/null 2>&1 &&
			! "$RUNTIME" pull postgres:17 >/dev/null 2>&1; then
			echo "    $example skipped, there is no image of PostgreSQL"
			continue
		fi
		mkdir "$WORK/$example"
		cd "$WORK/$example"
		sed -e "s|ghcr.io/lowband21/ferrex-server:latest|$IMAGE|" \
			-e "s|container_name: ferrex|container_name: $NAME|" \
			-e "s|- 3000:3000|- $PORT:3000|" "$EXAMPLES/$example.yml" >compose.yml
		"$RUNTIME" compose up -d >/dev/null 2>&1
		wait_until_well
		expect "$example keeps the owner" "$(owners "$example/config")" 1000:1000
		"$RUNTIME" compose down >/dev/null 2>&1
		cd "$WORK"
	done
else
	echo "    skipped, there is no Compose"
fi

say "Graphics"
if [[ -e /dev/dri/renderD128 ]]; then
	start one --device /dev/dri
	wait_until_well
	group="$(stat -c %g /dev/dri/renderD128)"
	[[ "$group" == 0 ]] || expect "the server may open them" \
		"$(inside sed -n 's/^Groups:\(.*\)$/\1 /p' /proc/1/status | tr '\t' ' ')" "* $group *"
	inside ferrexctl hardware || true
else
	echo "    skipped, there is no /dev/dri/renderD128"
fi
if command -v nvidia-smi >/dev/null; then
	start one --gpus all
	wait_until_well
	inside ferrexctl hardware || true
fi

remove
rm -rf "$WORK" 2>/dev/null || echo "Remove $WORK as root."
printf '\nEverything worked.\n'
