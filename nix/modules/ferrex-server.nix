{ config, lib, pkgs, ... }:
let
  cfg = config.services.ferrex;

  # Build the environment file from all configured options.
  # This replaces what `ferrexctl init --non-interactive` would produce, but
  # in a fully declarative way.  Secrets come from EnvironmentFile (sops-nix,
  # agenix, or a manually-managed file) so they never hit the Nix store.
  envFile = pkgs.writeText "ferrex-server.env" (lib.concatStringsSep "\n" (
    lib.mapAttrsToList (k: v: "${k}=${v}") (baseEnvironment // cfg.environment)
  ));

  # What `settings` and `locked` declare. ferrexctl checks it while the system
  # is built, so that a wrong name or value never reaches the server.
  declaredSettings =
    let
      file = (pkgs.formats.toml { }).generate "ferrex-settings.toml"
        ({ inherit (cfg) locked; } // cfg.settings);
    in
    if cfg.ctlPackage == null then file
    else pkgs.runCommand "ferrex-settings.toml" { } ''
      ${lib.getExe' cfg.ctlPackage "ferrexctl"} settings check ${file}
      cp ${file} $out
    '';

  # Folders that `settings` names for the server's own files.
  named = folders: map toString
    (lib.filter (folder: folder != null && folder != "") folders);
  cacheFolders = named [
    (cfg.settings.folders.cache or null)
    (cfg.settings.folders.images or null)
    (cfg.settings.folders.conversion or null)
  ];
  backupFolder = named [ (cfg.settings.backup.folder or null) ];

  baseEnvironment = {
    # Settings. Values from here are the base that the console can override,
    # except for those that `locked` names.
    FERREX_CONFIG_DIR = "/var/lib/ferrex";
    FERREX_DECLARED_BY = "NixOS";
    FERREX_DECLARED_SETTINGS = toString declaredSettings;

    # Server
    SERVER_HOST = cfg.host;
    SERVER_PORT = toString cfg.port;
    FERREX_DIRECT_ENABLED = lib.boolToString cfg.direct.enable;
    FERREX_DIRECT_BIND = "${if lib.hasInfix ":" cfg.direct.host then "[${cfg.direct.host}]" else cfg.direct.host}:${toString cfg.direct.port}";
    FERREX_DIRECT_KEY_FILE = "/var/lib/ferrex/direct/identity.json";
    FERREX_DIRECT_ADDRESSES = lib.concatStringsSep "," cfg.direct.addresses;
    FERREX_DIRECT_MAP_PORT = lib.boolToString cfg.direct.mapPort;
    FERREX_DIRECT_DIRECTORY_URL = if cfg.direct.directory.url == null then "" else cfg.direct.directory.url;
    FERREX_DIRECT_PUBLISH = lib.boolToString cfg.direct.directory.publish;
    FERREX_DIRECT_RELAY_URL = if cfg.direct.relayUrl == null then "" else cfg.direct.relayUrl;

    # Database
    DATABASE_URL = cfg.database.url;
    SQLX_OFFLINE = "true";

    # Media
    MEDIA_ROOT = toString cfg.mediaRoot;

    # Cache
    CACHE_DIR = toString cfg.cacheDir;
    TRANSCODE_CACHE_DIR = "${toString cfg.cacheDir}/transcode";
    THUMBNAIL_CACHE_DIR = "${toString cfg.cacheDir}/thumbnails";

    # CORS
    CORS_ALLOWED_ORIGINS = lib.concatStringsSep "," cfg.cors.allowedOrigins;
    CORS_ALLOW_CREDENTIALS = lib.boolToString cfg.cors.allowCredentials;

    # HSTS
    HSTS_MAX_AGE = toString cfg.hsts.maxAge;
    HSTS_INCLUDE_SUBDOMAINS = lib.boolToString cfg.hsts.includeSubdomains;
    HSTS_PRELOAD = lib.boolToString cfg.hsts.preload;

    # Security
    ENFORCE_HTTPS = lib.boolToString cfg.security.enforceHttps;
    TRUST_PROXY_HEADERS = lib.boolToString cfg.security.trustProxyHeaders;

    # TMDB
    TMDB_LANG = cfg.tmdb.lang;
    TMDB_REGION = cfg.tmdb.region;
  }
  // lib.optionalAttrs (cfg.serverUrl != null) {
    FERREX_SERVER_URL = cfg.serverUrl;
  }
  // lib.optionalAttrs (cfg.database.adminUrl != null) {
    DATABASE_URL_ADMIN = cfg.database.adminUrl;
  }
  // lib.optionalAttrs (cfg.tmdb.apiKey != null) {
    TMDB_API_KEY = cfg.tmdb.apiKey;
  }
  // lib.optionalAttrs (cfg.ffmpeg.ffmpegPath != null) {
    FFMPEG_PATH = cfg.ffmpeg.ffmpegPath;
  }
  // lib.optionalAttrs (cfg.ffmpeg.ffprobePath != null) {
    FFPROBE_PATH = cfg.ffmpeg.ffprobePath;
  };

in
{
  imports = [
    (lib.mkRemovedOptionModule [ "services" "ferrex" "experimentalTranscoding" ] ''
      The server converts films by itself when a device cannot play them. Its
      package brings FFmpeg and the drivers, and it uses the graphics it finds.
    '')
  ];

  options.services.ferrex = {
    enable = lib.mkEnableOption "ferrex media server";

    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.ferrex-server;
      description = "Package providing the ferrex-server binary.";
    };

    ctlPackage = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = pkgs.ferrexctl or null;
      defaultText = lib.literalExpression "pkgs.ferrexctl or null";
      description = ''
        Package providing ferrexctl. As the server's user,
        `sudo -u ferrex ferrexctl hardware` tries what films are converted with.
      '';
    };

    # ── Settings ─────────────────────────────────────────────────────

    settings = lib.mkOption {
      type = (pkgs.formats.toml { }).type;
      default = { };
      example = lib.literalExpression ''
        {
          scanning.watch = { mode = "timer"; every = "2m"; };
          conversion.at_once = 2;
        }
      '';
      description = ''
        Base values for the [server settings](https://docs.ferrexmedia.org/operator/settings/).
        These take precedence over the older module options. Changes made in
        the console override unlocked values and survive rebuilds. The console
        shows differences and lets you copy the current value as Nix.

        The service may write to directories specified under `folders` and
        `backup`. It creates missing directories except for `backup.folder`.
        Create that directory on the backup disk and give the service user
        write access so backups cannot land on another disk by mistake.
      '';
    };

    locked = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "network" "folders.media" ];
      description = ''
        Settings that the console must not change, by name. A name such as
        `network` covers everything below it.
      '';
    };

    # ── Core server ──────────────────────────────────────────────────

    mediaRoot = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = "Root path for media files.";
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 3000;
      description = "Port ferrex-server listens on.";
    };

    host = lib.mkOption {
      type = lib.types.str;
      default = "0.0.0.0";
      description = "Host/interface ferrex-server binds to.";
    };

    serverUrl = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "https://films.example.org";
      description = ''
        Where a browser on another device finds this server. Phone apps and
        messages lead to the console there. It is the setting
        `network.address`, so the console can change it.
      '';
    };

    direct = {
      enable = lib.mkEnableOption "direct encrypted remote access (no relay fallback)";
      host = lib.mkOption {
        type = lib.types.str;
        default = "0.0.0.0";
        description = "IP address for the direct UDP listener; use :: for IPv6.";
      };
      port = lib.mkOption {
        type = lib.types.port;
        default = 33111;
        description = "Direct UDP port. A router forward, when needed, targets this port.";
      };
      addresses = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = [];
        example = [ "media.example.org:33111" ];
        description = "Reachable host:port candidates included in connection links. IPv6 addresses need brackets.";
      };
      mapPort = lib.mkEnableOption "owner-requested gateway mapping for the direct listener";
      relayUrl = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        example = "https://relay.example.org";
        description = ''
          Optional HTTPS iroh-relay that helps clients reach the direct listener
          without a router forward (hole punching). It carries connection setup
          only; Ferrex data always travels over a direct path, and a client that
          cannot form one reports the server unavailable. Links shared while this
          is set are version 2, which older apps reject.
        '';
      };
      openFirewall = lib.mkEnableOption "opening the direct listener's UDP port in the host firewall";
      directory = {
        url = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "Optional HTTPS address-directory base, included in shared connections.";
        };
        publish = lib.mkEnableOption "periodic signed publication of public direct addresses";
      };
    };

    # ── Database ─────────────────────────────────────────────────────

    database.url = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "Primary PostgreSQL connection string (DATABASE_URL).";
    };

    database.adminUrl = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "Admin PostgreSQL connection string for migrations (DATABASE_URL_ADMIN).";
    };

    database.createLocally = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Create and configure a local PostgreSQL instance for ferrex.
        When enabled, this will:
        - Enable PostgreSQL
        - Create the ferrex database and user
        - Install required extensions (pg_uuidv7)
        - Grant the ferrex user database ownership

        When disabled, you must configure PostgreSQL yourself and ensure
        the pg_uuidv7 extension is installed at the server level.
      '';
    };

    database.runMigrations = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Run database migrations (ferrex-server db migrate) before starting.
        This is idempotent and safe to leave enabled.
      '';
    };

    # ── Redis ────────────────────────────────────────────────────────
    # Ferrex no longer uses Redis. Configurations that still name these
    # options keep working, and nothing comes of them.

    redis.url = lib.mkOption {
      type = lib.types.str;
      default = "";
      visible = false;
      description = "Does nothing. Ferrex no longer uses Redis.";
    };

    redis.createLocally = lib.mkOption {
      type = lib.types.bool;
      default = false;
      visible = false;
      description = "Does nothing. Ferrex no longer uses Redis.";
    };

    # ── TMDB ─────────────────────────────────────────────────────────

    tmdb.apiKey = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "TMDB API key. Prefer secretsFile for this.";
    };

    tmdb.lang = lib.mkOption {
      type = lib.types.str;
      default = "en-US";
      description = "TMDB language code.";
    };

    tmdb.region = lib.mkOption {
      type = lib.types.str;
      default = "US";
      description = "TMDB region code.";
    };

    # ── Cache ────────────────────────────────────────────────────────

    recordingFolder = lib.mkOption {
      type = lib.types.nullOr (lib.types.addCheck lib.types.path (folder:
        let parts = lib.splitString "/" (toString folder); in
        lib.any (part: part != "" && part != ".") parts
          && !(lib.elem ".." parts)));
      default = null;
      example = "/mnt/recordings";
      description = ''
        Allow the server to write to this recording volume. Mount it and
        give the service user access first. Enter the same directory in
        Live TV settings. This option grants access only. The service
        leaves missing directories alone and no tuner is enabled by default.
      '';
    };

    cacheDir = lib.mkOption {
      type = lib.types.path;
      default = "/var/cache/ferrex";
      description = "Cache directory (CACHE_DIR). Transcode/thumbnail subdirs are created automatically.";
    };

    # ── CORS ─────────────────────────────────────────────────────────

    cors.allowedOrigins = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [
        "http://localhost:5173"
        "http://localhost:${toString cfg.port}"
      ];
      defaultText = lib.literalExpression ''[ "http://localhost:5173" "http://localhost:''${toString cfg.port}" ]'';
      description = "CORS allowed origins.";
    };

    cors.allowCredentials = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "CORS allow credentials.";
    };

    # ── HSTS ─────────────────────────────────────────────────────────

    hsts.maxAge = lib.mkOption {
      type = lib.types.int;
      default = 0;
      description = "HSTS max-age in seconds (0 = disabled).";
    };

    hsts.includeSubdomains = lib.mkOption {
      type = lib.types.bool;
      default = false;
    };

    hsts.preload = lib.mkOption {
      type = lib.types.bool;
      default = false;
    };

    # ── Security / TLS ───────────────────────────────────────────────

    security.enforceHttps = lib.mkOption {
      type = lib.types.bool;
      default = false;
    };

    security.trustProxyHeaders = lib.mkOption {
      type = lib.types.bool;
      default = false;
    };

    # ── FFmpeg ───────────────────────────────────────────────────────

    ffmpeg.ffmpegPath = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = ''
        Another ffmpeg to convert films with (FFMPEG_PATH). The server's
        package brings its own, together with drivers for Intel and AMD
        graphics.
      '';
    };

    ffmpeg.ffprobePath = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "Override path to ffprobe binary (FFPROBE_PATH).";
    };

    # ── Secrets ──────────────────────────────────────────────────────

    secretsFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = ''
        Path to an EnvironmentFile containing secrets that must NOT go in the
        Nix store.  Expected keys (any subset):

          AUTH_PASSWORD_PEPPER=<random-64-char>
          AUTH_TOKEN_KEY=<random-64-char>
          FERREX_SETUP_TOKEN=<random-48-char>
          TMDB_API_KEY=<your-key>

        Generate initial secrets with:
          ferrexctl init --non-interactive --print-only 2>/dev/null | grep -E '^(AUTH_|FERREX_SETUP_TOKEN)'

        Or use sops-nix / agenix to manage the file declaratively.
      '';
    };

    autoGenerateSecrets = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Automatically generate auth secrets on first boot if secretsFile is
        not set.  Secrets are persisted to /var/lib/ferrex/secrets.env and
        reused on subsequent boots.

        Disable this if you manage secrets externally (sops-nix, agenix, vault).
      '';
    };

    # ── Escape hatch ─────────────────────────────────────────────────

    environment = lib.mkOption {
      type = lib.types.attrsOf lib.types.str;
      default = { };
      description = ''
        Additional/override environment variables for ferrex-server.
        These take precedence over all structured options above.
      '';
    };

    # ── System ───────────────────────────────────────────────────────

    user = lib.mkOption {
      type = lib.types.str;
      default = "ferrex";
    };

    group = lib.mkOption {
      type = lib.types.str;
      default = "ferrex";
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.mediaRoot != null;
        message = "services.ferrex.mediaRoot must be set when services.ferrex.enable = true";
      }
      {
        assertion = cfg.database.url != null;
        message = "services.ferrex.database.url must be set when services.ferrex.enable = true";
      }
      {
        assertion = cfg.secretsFile != null || cfg.autoGenerateSecrets;
        message = ''
          services.ferrex: either set secretsFile to a file containing
          AUTH_PASSWORD_PEPPER, AUTH_TOKEN_KEY, and FERREX_SETUP_TOKEN,
          or leave autoGenerateSecrets = true (default) to have them
          generated on first boot.
        '';
      }
    ];

    # ── Default database URL when managing PostgreSQL locally ────────

    services.ferrex.database.url = lib.mkIf cfg.database.createLocally
      (lib.mkDefault "postgresql:///ferrex?host=/run/postgresql");

    # ── PostgreSQL (optional local instance) ─────────────────────────

    services.postgresql = lib.mkIf cfg.database.createLocally {
      enable = true;
      ensureDatabases = [ "ferrex" ];
      ensureUsers = [{
        name = cfg.user;
        ensureDBOwnership = true;
      }];
      extensions = ps: [ ps.pg_uuidv7 ];
    };

    # ── Users & directories ──────────────────────────────────────────

    users.groups.${cfg.group} = { };
    users.users.${cfg.user} = {
      isSystemUser = true;
      group = cfg.group;
      # Films are converted on the machine's graphics where that works.
      extraGroups = [ "render" ];
    };

    environment.systemPackages =
      lib.optional (cfg.ctlPackage != null) cfg.ctlPackage;

    systemd.tmpfiles.rules = [
      ''d "${toString cfg.cacheDir}" 0750 ${cfg.user} ${cfg.group} -''
      ''d "${toString cfg.cacheDir}/transcode" 0750 ${cfg.user} ${cfg.group} -''
      ''d "${toString cfg.cacheDir}/thumbnails" 0750 ${cfg.user} ${cfg.group} -''
    ]
    # One that is there already keeps its owner.
    ++ map (folder: ''d "${folder}" :0750 :${cfg.user} :${cfg.group} -'') cacheFolders;

    # ── Secret generation service ────────────────────────────────────

    systemd.services.ferrex-secrets-init = lib.mkIf (cfg.autoGenerateSecrets && cfg.secretsFile == null) {
      description = "Generate ferrex auth secrets on first boot";
      wantedBy = [ "ferrex-server.service" ];
      before = [ "ferrex-server.service" ];
      unitConfig.ConditionPathExists = "!/var/lib/ferrex/secrets.env";
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        StateDirectory = "ferrex";
        StateDirectoryMode = "0750";
        User = "root";
        Group = cfg.group;
      };
      # Use ferrexctl to generate secrets, or fall back to openssl if not available
      script = ''
        gen() { ${pkgs.openssl}/bin/openssl rand -base64 "$1" | tr -d '\n=+/' | head -c "$1"; }
        DIR=/var/lib/ferrex
        FILE="$DIR/secrets.env"

        install -d -m 0750 -o root -g ${cfg.group} "$DIR"

        {
          echo "AUTH_PASSWORD_PEPPER=$(gen 64)"
          echo "AUTH_TOKEN_KEY=$(gen 64)"
          echo "FERREX_SETUP_TOKEN=$(gen 48)"
        } > "$FILE"

        chmod 0640 "$FILE"
        chown root:${cfg.group} "$FILE"
      '';
    };

    # ── PostgreSQL extension provisioning (superuser required) ────────
    # pg_uuidv7 is not a trusted extension, so the DB owner cannot
    # CREATE EXTENSION.  This oneshot runs as the postgres superuser
    # to install all required extensions before the app migration runs.

    systemd.services.ferrex-db-extensions = lib.mkIf cfg.database.createLocally {
      description = "Ferrex PostgreSQL extension provisioning";
      # The target is reached once NixOS has made the database and its user.
      after = [ "postgresql.service" "postgresql.target" ];
      before = [ "ferrex-db-migrate.service" ];
      wantedBy = [ "ferrex-db-migrate.service" ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        User = "postgres";
        Group = "postgres";
      };
      script = ''
        ${config.services.postgresql.package}/bin/psql -d ferrex -c "
          CREATE EXTENSION IF NOT EXISTS citext    WITH SCHEMA public;
          CREATE EXTENSION IF NOT EXISTS pg_trgm   WITH SCHEMA public;
          CREATE EXTENSION IF NOT EXISTS pgcrypto  WITH SCHEMA public;
          CREATE EXTENSION IF NOT EXISTS pg_uuidv7 WITH SCHEMA public;
        "
      '';
    };

    # ── DB migration service ─────────────────────────────────────────

    systemd.services.ferrex-db-migrate = lib.mkIf cfg.database.runMigrations {
      description = "Ferrex database migrations";
      after = [ "postgresql.service" "postgresql.target" "network.target" ]
        ++ lib.optional cfg.database.createLocally "ferrex-db-extensions.service"
        ++ lib.optional (cfg.autoGenerateSecrets && cfg.secretsFile == null) "ferrex-secrets-init.service";
      requires =
        lib.optional cfg.database.createLocally "ferrex-db-extensions.service";
      before = [ "ferrex-server.service" ];
      wantedBy = [ "ferrex-server.service" ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        User = cfg.user;
        Group = cfg.group;
        # If the database is gone, the last backup comes back here. Whoever
        # copied the folder to its place, it has to be the user's by then.
        StateDirectory = "ferrex";
        EnvironmentFile = [
          envFile
        ] ++ (if cfg.secretsFile != null
              then [ cfg.secretsFile ]
              else lib.optional cfg.autoGenerateSecrets "/var/lib/ferrex/secrets.env");
      };
      script = ''
        ${cfg.package}/bin/ferrex-server db migrate
      '';
    };

    # ── Main server service ──────────────────────────────────────────

    systemd.services.ferrex-server = {
      description = "Ferrex Media Server";
      after = [ "network.target" "postgresql.service" "postgresql.target" ]
        ++ lib.optional cfg.database.runMigrations "ferrex-db-migrate.service"
        ++ lib.optional (cfg.autoGenerateSecrets && cfg.secretsFile == null) "ferrex-secrets-init.service";
      requires =
        lib.optional cfg.database.runMigrations "ferrex-db-migrate.service"
        ++ lib.optional (cfg.autoGenerateSecrets && cfg.secretsFile == null) "ferrex-secrets-init.service";
      wantedBy = [ "multi-user.target" ];
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/ferrex-server";
        User = cfg.user;
        Group = cfg.group;
        Restart = "on-failure";
        RestartSec = 5;
        StateDirectory = "ferrex";

        # Load all config from a single env file (non-secret values)
        # plus the secrets file (never in the Nix store)
        EnvironmentFile = [
          envFile
        ] ++ (if cfg.secretsFile != null
              then [ cfg.secretsFile ]
              else lib.optional cfg.autoGenerateSecrets "/var/lib/ferrex/secrets.env");

        # Hardening
        NoNewPrivileges = true;
        ProtectSystem = "strict";
        ProtectHome = true;
        # The server starts without those that are missing, and tells it.
        ReadWritePaths = [ "/var/lib/ferrex" ] ++ map (folder: ''"-${folder}"'')
          (named [ cfg.cacheDir cfg.mediaRoot cfg.recordingFolder ] ++ cacheFolders ++ backupFolder);
        PrivateTmp = true;
      };
    };

    networking.firewall.allowedUDPPorts = lib.optional (cfg.direct.enable && cfg.direct.openFirewall) cfg.direct.port;
    networking.firewall.allowedTCPPorts = lib.optional cfg.openFirewall cfg.port;
  };
}
