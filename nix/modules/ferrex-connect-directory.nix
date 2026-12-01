{ config, lib, pkgs, ... }:
let cfg = config.services.ferrex-connect-directory;
in {
  options.services.ferrex-connect-directory = {
    enable = lib.mkEnableOption "the optional Ferrex signed address directory";
    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.ferrex-connect-directory;
      description = "Package providing ferrex-connect-directory.";
    };
    bind = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1:33211";
      description = "HTTP listen socket behind an operator-configured HTTPS reverse proxy.";
    };
    approvedKeys = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Transport public keys allowed to publish; no private keys or account credentials.";
    };
  };
  config = lib.mkIf cfg.enable {
    assertions = [{
      assertion = cfg.approvedKeys != [ ] && builtins.length cfg.approvedKeys <= 512;
      message = "Ferrex directory requires one to 512 approved server public keys.";
    }];
    systemd.services.ferrex-connect-directory = {
      description = "Ferrex signed address directory";
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
      environment = {
        FERREX_DIRECTORY_BIND = cfg.bind;
        FERREX_DIRECTORY_STATE = "/var/lib/ferrex-connect-directory";
        FERREX_DIRECTORY_KEYS = lib.concatStringsSep "," cfg.approvedKeys;
      };
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/ferrex-connect-directory";
        DynamicUser = true;
        StateDirectory = "ferrex-connect-directory";
        StateDirectoryMode = "0700";
        UMask = "0077";
        Restart = "on-failure";
        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        ProtectHome = true;
        RestrictAddressFamilies = [ "AF_INET" "AF_INET6" "AF_UNIX" ];
      };
    };
  };
}
