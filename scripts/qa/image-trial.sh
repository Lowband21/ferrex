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
ADDRESS="http://127.0.0.1:$PORT"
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
	summary >&2
	exit 1
}
logs() { "$RUNTIME" logs "$NAME" 2>&1 || true; }
remove() { "$RUNTIME" rm -f "$NAME" "$NAME-database" >/dev/null 2>&1 || true; }
inside() { "$RUNTIME" exec "$NAME" "$@"; }
say() { printf '\n== %s\n' "$*"; }
ok() { printf 'ok  %s\n' "$*"; }

# expect WHAT FOUND WANTED, where WANTED can be a pattern. The trial goes on if
# that is wrong, and fails in the end.
wrong=()
expect() {
	# shellcheck disable=SC2053
	if [[ "$2" == $3 ]]; then
		ok "$1"
	else
		echo "WRONG  $1: found '$2' instead of '$3'"
		wrong+=("$1")
	fi
}
summary() { ((${#wrong[@]} == 0)) || printf 'WRONG  %s\n' "${#wrong[@]} in all:" "${wrong[@]}"; }

# start FOLDER [OPTIONS...]: runs the image as the guides say.
start() {
	local folder="$1"
	shift
	remove
	# Docker makes the folder itself, as root. Podman expects it.
	if [[ "$RUNTIME" != docker ]]; then mkdir -p "$WORK/$folder"; fi
	"$RUNTIME" run -d --name "$NAME" --stop-timeout 60 -p "$PORT:3000" \
		-v "$WORK/$folder:/config" -v "$WORK/media:/media:ro" "$@" "$IMAGE" >/dev/null
}

# with_disk [OPTION]: the first server, with a disk that may not be there.
with_disk() {
	# What Docker makes is empty. Podman does not start without the folder.
	if [[ "$RUNTIME" != docker ]]; then mkdir -p "$WORK/disk"; fi
	start one -e PUID=1700 -e PGID=1700 -v "$WORK/disk:/disk${1:-}"
	wait_until_well
}

wait_until_well() {
	local since=$SECONDS
	until curl -fsS "$ADDRESS/health" >/dev/null 2>&1; do
		[[ "$("$RUNTIME" inspect -f '{{.State.Running}}' "$NAME")" == true ]]
		((SECONDS - since < 180))
		sleep 0.5
	done
	ok "it answers after $((SECONDS - since)) seconds"
}

# stop: lets the server end, and shows its last words if that took longer than
# a runtime waits for a container that was started without --stop-timeout.
stop() {
	local since=$SECONDS
	"$RUNTIME" stop "$NAME" >/dev/null
	took=$((SECONDS - since))
	((took <= 10)) || logs | tail -n 15
}

# written_down: what the server says once its database is on the disk, if it
# did so since its last start.
written_down() {
	logs | grep -o 'settings are kept here\|the database has written .*' | tail -n 1 | grep '^the'
}

# owners FOLDER: whom the files belong to, seen from the machine.
owners() { find "$WORK/$1" -printf '%U:%G\n' | sort -u | paste -sd' '; }

# strangers USER: processes in the container that run as somebody else. The
# runtime starts some from outside, such as this shell or a check of health.
strangers() {
	# shellcheck disable=SC2016
	inside sh -c 'for p in /proc/[0-9]*; do
		while read -r key value _; do
			case "$key" in Name:) name=$value ;; PPid:) parent=$value ;; Uid:) user=$value ;; esac
		done < "$p/status" || continue
		[ "$p" != /proc/1 ] && [ "$parent" = 0 ] || echo "$user $name"
	done 2>/dev/null' | grep -v "^$1 " || true
}

# answers ADDRESS TYPE: whether the server gives a file of its page.
answers() {
	expect "$1 is there" "$(curl -sS -o "$WORK/part" -w '%{http_code} %{content_type}' "$ADDRESS$1")" "200 $2*"
}

# ask METHOD PATH [JSON]: what the page in a browser asks of the server.
ask() {
	local more=()
	if (($# > 2)); then more=(--json "$3"); fi
	curl -gsS --fail-with-body -X "$1" -b "$WORK/cookies" -c "$WORK/cookies" -H 'x-ferrex-console: 1' \
		"${more[@]}" "$ADDRESS/api/v1$2"
}

# choose SETTING FOLDER: what the console says when somebody does so.
choose() {
	ask PUT /admin/settings "{\"changes\": [{\"key\": \"$1\", \"value\": \"$2\"}]}" 2>/dev/null || true
}

# word NAME: the first text of this name in an answer.
word() {
	local answer
	answer="$(cat)"
	[[ "$answer" =~ \"$1\":\"([^\"]*)\" ]] && echo "${BASH_REMATCH[1]}"
}

PASSWORD='a long Password 4 trials'
sign_in() {
	expect "anna signs in" "$(ask POST /auth/browser/login "{\"username\":\"anna\",\"password\":\"$PASSWORD\"}")" \
		'*"name":"Anna"*'
}

# setup_code: the last one in the log.
setup_code() { logs | sed -n 's/.*setup code is \([0-9A-Z-]*\)\..*/\1/p' | tail -n 1; }

# set_up: makes the first account, as the page in a browser does.
set_up() {
	local claim
	claim="$(ask POST /setup/claim/start '{"device_name": "Trial"}' | word claim_code)"
	claim="$(ask POST /setup/claim/confirm "{\"claim_code\": \"$claim\"}" | word claim_token)"
	ask POST /setup/admin "{\"username\": \"anna\", \"display_name\": \"Anna\", \"password\": \"$PASSWORD\",
		\"setup_token\": \"$(setup_code)\", \"claim_token\": \"$claim\"}" >/dev/null
	sign_in
}

# databases: how many the first process runs.
databases() { inside sh -c 'cat /proc/[0-9]*/stat 2>/dev/null' | grep -c '^[0-9]* (postgres) . 1 ' || true; }

# sql WORDS: asks the database, which nobody but the server's user can reach.
sql() {
	# shellcheck disable=SC2016
	"$RUNTIME" exec -u "$(inside stat -c %u:%g /config/postgres)" "$NAME" sh -c '
		programs="$(tr "\0" "\n" </proc/1/environ | sed -n "s/^FERREX_POSTGRES_BIN=//p")"
		"$programs/psql" -h "$(sed -n 5p /config/postgres/postmaster.pid)" -U ferrex -qtAc "$1"' sh "$1"
}

# television SOUND: one that plays H.264 with this sound, and asks for the film.
television() {
	ask POST "/stream/$film/playback" '{"device": {"players": [{"name": "player",
		"containers": ["matroska", "mp4"],
		"video": [{"codec": "h264", "max_width": 1920, "max_height": 1080}],
		"audio": [{"codec": "'"$1"'", "max_channels": 6}],
		"stream": {"video": ["h264"], "audio": ["'"$1"'"], "adaptive": true}}],
		"screen": {"width": 1920, "height": 1080}, "audio_channels": 2}}'
}

# fetch ADDRESS [OPTIONS...]: gets a part of the film as a player does.
fetch() {
	curl -gfsS -H "Authorization: Bearer $ticket" "${@:2}" "$ADDRESS/api/v1/stream/$film$1"
}

# There is no film here yet, so the image makes one.
FILM='films/Metropolis (1927)/Metropolis (1927).mkv'
mkdir -p "$WORK/media/${FILM%/*}"
"$RUNTIME" run --rm --entrypoint /bin/sh "$IMAGE" -c 'ffmpeg -v error -f lavfi -i testsrc2=s=640x360:r=24:d=20 \
	-f lavfi -i sine=f=440:b=4:r=48000:d=20 -c:v libx264 -pix_fmt yuv420p -preset veryfast -g 48 -c:a ac3 -ac 6 /tmp/film.mkv &&
	cat /tmp/film.mkv' >"$WORK/media/$FILM"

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

say "Nothing but a browser"
answers / text/html
# The page names a script, and that one the console itself.
answers "$(grep -o '/assets/[^"]*\.js' "$WORK/part")" text/javascript
console="$(grep -o '/assets/[^"]*' "$WORK/part")"
answers "$(grep '\.js$' <<<"$console")" text/javascript
answers "$(grep '\.wasm$' <<<"$console")" application/wasm
set_up
expect "the folder chooser begins at the media" "$(ask GET /admin/folders)" '*"path":"/media"*"films"*'
library="$(ask POST /admin/libraries '{"name": "Films", "kind": "films", "folders": ["/media/films"],
	"on": true, "watches": false, "regular": true, "every_minutes": 60}' | word id)"
for _ in $(seq 40); do
	[[ "$(ask GET /admin/libraries)" != *'"scan":null'* ]] || break
	sleep 0.5
done

say "A film"
film="$(sql 'SELECT id FROM media_files')"
if [[ -z "$film" ]]; then
	# Without a network nobody can find its title, and a film without a title
	# is in no library. So this one gets its place in the database by hand.
	film="$(sql "INSERT INTO media_files (library_id, media_id, media_type, file_path, filename, file_size)
		VALUES ('$library', gen_random_uuid(), 'movie', '/media/$FILM', '${FILM##*/}',
			$(stat -c %s "$WORK/media/$FILM")) RETURNING id")"
fi
ticket="$(ask GET "/stream/$film/ticket" | word access_token)"
expect "a television that can plays it as it is" "$(television ac3 | word method)" original
expect "it gets any part of the file" "$(fetch '' -r 1000-1999 -o "$WORK/part" -w '%{http_code}')" 206
cmp "$WORK/part" <(tail -c +1001 "$WORK/media/$FILM" | head -c 1000)
answer="$(television aac)"
expect "another one gets other sound" "$(word method <<<"$answer")" audio_converted
list="$(fetch "$(word stream <<<"$answer")")"
[[ "$list" =~ URI=\"([^\"]*)\" ]]
list="$(fetch "${BASH_REMATCH[1]}")"
expect "and hears it" "$(fetch "$(grep -m 1 '^?' <<<"$list")" -o "$WORK/part" -w '%{http_code} %{size_download}')" '200 [1-9]*'

say "Without its database"
stop
"$RUNTIME" run --rm --entrypoint /bin/rm -v "$WORK/one:/config" "$IMAGE" -r /config/postgres
"$RUNTIME" start "$NAME" >/dev/null
wait_until_well
expect "nobody has to set it up again" "$(ask GET /setup/status)" '*"needs_setup":false*'
rm "$WORK/cookies"
sign_in
expect "the library is back" "$(ask GET /admin/libraries)" '*"name":"Films"*"path":"/media/films"*'

say "Stopping and starting"
# This database is new, so there is a lot to write to the disk. Once that is
# done, the server ends within the ten seconds that a runtime gives it.
since=$SECONDS
until written="$(written_down)"; do
	((SECONDS - since < 180))
	sleep 0.5
done
echo "    $written"
stop
expect "it stopped by itself after $took seconds" \
	"$("$RUNTIME" inspect -f '{{.State.ExitCode}}' "$NAME")" 0
expect "before a runtime would have ended it" "$((took <= 10))" 1
"$RUNTIME" start "$NAME" >/dev/null
wait_until_well
"$RUNTIME" kill "$NAME" >/dev/null
"$RUNTIME" start "$NAME" >/dev/null
wait_until_well
ok "it came back after it was killed"

say "Starting from nothing"
process="$("$RUNTIME" inspect -f '{{.State.Pid}}' "$NAME")"
for _ in once again; do
	code="$(setup_code)"
	ask POST /admin/backups/start-from-nothing >/dev/null
	since=$SECONDS
	while [[ "$(setup_code)" == "$code" ]]; do
		# Whatever watches the container must not end it now.
		inside ferrex-server health >/dev/null
		((SECONDS - since < 60))
		sleep 0.5
	done
	wait_until_well
	set_up
	expect "one database runs" "$(databases)" 1
done
expect "the first process is still the same" "$("$RUNTIME" inspect -f '{{.State.Pid}}' "$NAME")" "$process"

say "Another owner"
start one -e PUID=1700 -e PGID=1700
wait_until_well
expect "all files changed hands" "$(owners one)" 1700:1700

say "A folder that is not only for Ferrex"
mkdir -p "$WORK/data/images"
echo "not a poster" >"$WORK/data/images/anna.jpg"
"$RUNTIME" run --rm --entrypoint /bin/chown -v "$WORK/data:/data" "$IMAGE" -R 1234:1234 /data
start one -e PUID=1700 -e PGID=1700 -e CACHE_DIR=/data -v "$WORK/data:/data"
wait_until_well
expect "what was in there keeps its owner" "$(owners data/images)" 1234:1234
expect "the rest is made for Ferrex" "$(owners data/transcode)" 1700:1700
expect "the log says why Ferrex does not use it" "$(logs)" \
	'*/data/images cannot be written to: *Ferrex uses /config/cache until the next start*'
expect "the console refuses it as well" "$(choose backup.folder /data)" '*"cannot be written to: Permission denied*'
expect "and a folder inside the container" "$(choose backup.folder /backups)" '*"is inside the container*'

say "A disk that is gone for a while"
with_disk
expect "a new folder can be chosen" "$(choose folders.cache /disk/cache)" '*"value":"/disk/cache"*'
expect "for backups as well" "$(choose backup.folder /disk/backups)" '*"value":"/disk/backups"*'
inside ferrex-server health
expect "asking for its health makes no folder" "$(ls "$WORK/disk")" ''
"$RUNTIME" restart "$NAME" >/dev/null
wait_until_well
expect "it is in use" "$(ls -m "$WORK/disk")" 'backups, cache'
expect "and belongs to the chosen user" "$(owners disk)" 1700:1700
with_disk :ro
expect "the usual folder is in use meanwhile" "$(ask GET /admin/settings)" \
	'*"value":"/disk/cache","instead":"/config/cache"*'
ask POST /admin/backups >/dev/null
for _ in $(seq 40); do
	[[ "$(ask GET /admin/backups)" != *'"failed":"'* ]] || break
	sleep 0.5
done
needs="$(ask POST /admin/health/look)"
for need in "The cache folder cannot be used" "The backup folder cannot be written to" \
	"The last backup could not be made"; do
	expect "the Overview says: $need" "$needs" "*$need*"
done
with_disk
expect "it is in use again" "$(ask GET /admin/settings)" '*"value":"/disk/cache","instead":null*'

say "A database that is lost while its backups are away"
# Accounts and libraries are also in files, but this is not.
rainy="SELECT title FROM collection_definitions WHERE stable_key = 'trial'"
sql "INSERT INTO collection_definitions (id, stable_key, title, owner_type, owner_user_id, visibility)
	SELECT gen_random_uuid(), 'trial', 'Rainy days', 'user', id, 'private' FROM users" >/dev/null
ask POST /admin/backups >/dev/null
since=$SECONDS
until [[ "$(ask GET /admin/backups)" =~ \"list\":\[\{\"name\":\"([^\"]*)\" ]]; do
	((SECONDS - since < 60))
	sleep 0.5
done
backup="${BASH_REMATCH[1]}"
"$RUNTIME" stop "$NAME" >/dev/null
"$RUNTIME" run --rm --entrypoint /bin/rm -v "$WORK/one:/config" "$IMAGE" -r /config/postgres
mv "$WORK/disk" "$WORK/away"
with_disk
rm "$WORK/cookies"
sign_in
expect "there is a new history" "$(sql "$rainy")" ''
expect "the Overview says what is missing" "$(ask POST /admin/health/look)" \
	'*"The history could not be brought back"*there was no backup in /disk/backups. Connect the disk*'
"$RUNTIME" stop "$NAME" >/dev/null
mv "$WORK/disk" "$WORK/instead"
mv "$WORK/away" "$WORK/disk"
with_disk
expect "and that the backup is there again" "$(ask POST /admin/health/look)" \
	'*"The history could not be brought back"*There is a backup from *'
ask POST "/admin/backups/$backup/restore" >/dev/null
since=$SECONDS
until [[ "$(sql "$rainy" 2>/dev/null)" == 'Rainy days' ]]; do
	((SECONDS - since < 60))
	sleep 0.5
done
wait_until_well
ok "the old history is back"
rm "$WORK/cookies"
sign_in
needs="$(ask POST /admin/health/look)"
[[ "$needs" != *"could not be brought back"* ]]
ok "nothing is missing any more"
ask PUT /admin/settings '{"changes": [{"key": "folders.cache"}, {"key": "backup.folder"}]}' >/dev/null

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
		if [[ "$example" == *postgres ]]; then
			# Older files have a folder for the cache, but none for /config.
			mkdir -p cache/images
			echo "a poster" >cache/images/metropolis.jpg
			sed -i 's|\./config:/config|./cache:/app/cache|' compose.yml
			"$RUNTIME" compose up -d >/dev/null 2>&1
			wait_until_well
			sleep 2
			expect "an older file goes on with its cache" "$(ls -m cache)" 'images, review, *'
			expect "all of it belongs to the chosen user" "$(owners "$example/cache")" 1000:1000
			expect "the log says what that file lacks" "$(logs)" \
				'*Settings are lost when the container is updated*'
		fi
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
if ((${#wrong[@]} > 0)); then
	printf '\nThe folder is %s.\n' "$WORK"
	summary
	exit 1
fi
rm -rf "$WORK" 2>/dev/null || echo "Remove $WORK as root."
printf '\nEverything worked.\n'
