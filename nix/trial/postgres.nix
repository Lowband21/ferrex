# Stands in for the official image of PostgreSQL, because a trial has no
# internet. It takes the same variables, keeps its data in the same folder and
# runs what lies in /docker-entrypoint-initdb.d.
{
  lib,
  bash,
  busybox,
  dockerTools,
  runCommand,
  writeTextFile,
  postgresql,
}:
let
  major = lib.versions.major postgresql.version;

  start = writeTextFile {
    name = "postgres-start";
    destination = "/bin/start";
    executable = true;
    text = ''
      #!/bin/sh
      set -e
      if [ "$(id -u)" = 0 ]; then
        mkdir -p "$PGDATA"
        chown -R postgres "$PGDATA" /run/postgresql
        chmod 700 "$PGDATA"
        exec setuidgid postgres "$0" "$@"
      fi
      if [ ! -s "$PGDATA/PG_VERSION" ]; then
        export PGUSER="''${POSTGRES_USER:-postgres}"
        export PGPASSWORD="$POSTGRES_PASSWORD"
        echo "$PGPASSWORD" > /tmp/password
        initdb --username="$PGUSER" --pwfile=/tmp/password \
          --encoding=UTF8 --locale=C $POSTGRES_INITDB_ARGS
        rm /tmp/password
        echo "listen_addresses = '*'" >> "$PGDATA/postgresql.conf"
        echo "host all all all scram-sha-256" >> "$PGDATA/pg_hba.conf"
        # Until it is complete, nobody reaches it from outside.
        pg_ctl -w -o "-c listen_addresses=" start
        database="''${POSTGRES_DB:-$PGUSER}"
        [ "$database" = postgres ] || createdb "$database"
        for script in /docker-entrypoint-initdb.d/*.sh; do
          [ ! -e "$script" ] || bash "$script"
        done
        pg_ctl -w stop
      fi
      exec "$@"
    '';
  };

  users = runCommand "postgres-users" { } ''
    mkdir -p $out/etc
    printf '%s\n' root:x:0:0::/:/bin/sh postgres:x:999:999::/:/bin/sh \
      > $out/etc/passwd
    printf '%s\n' root:x:0: postgres:x:999: > $out/etc/group
  '';
in
dockerTools.streamLayeredImage {
  name = "postgres";
  tag = major;
  contents = [
    start
    users
    bash
    busybox
    postgresql
  ];
  extraCommands = ''
    mkdir -m 1777 tmp
    mkdir -p run/postgresql var/lib
    ln -s ../run var/run
  '';
  config = {
    Entrypoint = [ "/bin/start" ];
    Cmd = [ "postgres" ];
    Env = [
      "PATH=/bin"
      # Version 18 moved it, so that several versions fit below one mount.
      "PGDATA=/var/lib/postgresql/${
        if lib.versionAtLeast major "18" then "${major}/docker" else "data"
      }"
    ];
  };
}
