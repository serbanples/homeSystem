# services.homesystem: the homeSystem server stack as hardened systemd units.
#
#   hs-gateway   public HTTP(S) entry point → serves the web client, routes /api/v1/*
#   hs-identity  users, sessions, tokens     (Unix socket, no network access)
#   hs-drive     files                       (Unix socket, localhost only for NATS)
#   nats         event bus (JetStream), bound to localhost
#
# Each service runs as its own system user in the shared `homesystem` group. Its
# state directory is private (0700); its runtime directory (socket, and for identity
# the published token keys) is readable by the group, which is how the gateway
# reaches the sockets and every service verifies tokens. Configuration is rendered
# to /etc/homesystem/<service>.toml from the `settings` options (any key the
# service's `Config` struct accepts; see crates/hs-<service>/src/config.rs).
#
# The flake's `nixosModules.default` sets `package` and `webPackage`; import this
# file directly only if you provide them yourself.
{ config, lib, pkgs, ... }:
let
  inherit (lib) mkDefault mkEnableOption mkIf mkOption optional optionalAttrs optionals types;

  cfg = config.services.homesystem;
  toml = pkgs.formats.toml { };

  services = [ "gateway" "identity" "drive" ];
  configDir = "/etc/homesystem";
  identitySocket = "/run/homesystem/identity/identity.sock";
  driveSocket = "/run/homesystem/drive/drive.sock";
  # Re-published by identity on every start, so it can live with the socket in /run.
  publicKeys = "/run/homesystem/identity/public.json";
  # Where systemd's LoadCredential= puts the TLS files for the gateway.
  gatewayCredentials = "/run/credentials/homesystem-gateway.service";

  settingsOption = service: mkOption {
    type = toml.type;
    default = { };
    description = ''
      Settings for `${configDir}/${service}.toml`, merged over the module's
      defaults. Keys are the snake_case fields of the service's `Config`.
    '';
  };

  configFile = service: toml.generate "${service}.toml" cfg.${service}.settings;

  # Sandboxing shared by every unit; units add what they need on top.
  hardening = {
    NoNewPrivileges = true;
    CapabilityBoundingSet = "";
    PrivateTmp = true;
    PrivateDevices = true;
    DevicePolicy = "closed";
    ProtectSystem = "strict";
    ProtectHome = true;
    ProtectHostname = true;
    ProtectClock = true;
    ProtectKernelTunables = true;
    ProtectKernelModules = true;
    ProtectKernelLogs = true;
    ProtectControlGroups = true;
    ProtectProc = "invisible";
    ProcSubset = "pid";
    RestrictAddressFamilies = [ "AF_UNIX" "AF_INET" "AF_INET6" ];
    RestrictNamespaces = true;
    RestrictRealtime = true;
    RestrictSUIDSGID = true;
    LockPersonality = true;
    RemoveIPC = true;
    SystemCallArchitectures = "native";
    SystemCallFilter = [ "@system-service" "~@privileged" ];
    SystemCallErrorNumber = "EPERM";
    UMask = "0077";
  };

  unit = service: { description, execStart, wants ? [ ], extra ? { } }: {
    inherit description;
    wantedBy = [ "multi-user.target" ];
    # `notify`: services report READY once listening (hs_core::systemd), so
    # ordering `after` a service means it is reachable, not just forked.
    after = [ "network.target" ] ++ wants;
    inherit wants;
    environment.HS_CONFIG_DIR = configDir;
    restartTriggers = [ (configFile service) ];
    serviceConfig = hardening // {
      Type = "notify";
      ExecStart = execStart;
      User = "hs-${service}";
      Group = "homesystem";
      Restart = "on-failure";
      RestartSec = "2s";
    } // extra;
  };

  # Group-connectable socket (0770 via umask) in a group-readable runtime directory.
  socketService = name: {
    RuntimeDirectory = "homesystem/${name}";
    RuntimeDirectoryMode = "0750";
    # Keep the socket directory (and identity's public keys) across restarts so a
    # dependent service starting meanwhile still finds them.
    RuntimeDirectoryPreserve = "restart";
    UMask = "0007";
  };

  onUnixSocket = settings: lib.hasPrefix "unix:" settings.listen;

  # `sudo hs-identity user add …` against the running service's data.
  identityCli = pkgs.writeShellScriptBin "hs-identity" ''
    if [ "$(id -u)" != 0 ]; then
      echo "hs-identity: run as root (e.g. with sudo); it acts as the hs-identity service user" >&2
      exit 1
    fi
    exec ${pkgs.util-linux}/bin/runuser -u hs-identity -- \
      env HS_CONFIG_DIR=${configDir} ${cfg.package}/bin/hs-identity "$@"
  '';
in
{
  options.services.homesystem = {
    enable = mkEnableOption "the homeSystem server (gateway, identity, drive)";

    package = mkOption {
      type = types.package;
      description = "Package providing the `hs-gateway`, `hs-identity` and `hs-drive` binaries.";
    };

    webPackage = mkOption {
      type = types.nullOr types.package;
      description = "Built web client the gateway serves for non-API paths; `null` serves the API only.";
    };

    openFirewall = mkOption {
      type = types.bool;
      default = false;
      description = "Open the gateway port in the firewall.";
    };

    gateway = {
      address = mkOption {
        type = types.str;
        default = "0.0.0.0";
        description = "Address the gateway listens on.";
      };
      port = mkOption {
        type = types.port;
        default = if cfg.gateway.tls != null then 443 else 80;
        defaultText = lib.literalExpression "if tls != null then 443 else 80";
        description = "Port the gateway listens on.";
      };
      tls = mkOption {
        default = null;
        description = ''
          Serve HTTPS with this certificate (PEM). Plain HTTP when `null`. The files
          are handed to the service with systemd credentials, so they can stay
          readable by root only.
        '';
        type = types.nullOr (types.submodule {
          options = {
            certFile = mkOption { type = types.path; description = "Certificate chain (PEM)."; };
            keyFile = mkOption { type = types.path; description = "Private key (PEM)."; };
          };
        });
      };
      settings = settingsOption "gateway";
    };

    identity.settings = settingsOption "identity";

    drive = {
      storageDir = mkOption {
        type = types.path;
        default = "/var/lib/homesystem/drive";
        description = "Root of the file store (and the drive database); the data pool in production.";
      };
      settings = settingsOption "drive";
    };

    events.enable = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Run a local NATS server (JetStream) as the event bus. When disabled,
        events stay inside each service.
      '';
    };
  };

  config = mkIf cfg.enable {
    services.homesystem = {
      identity.settings = {
        listen = mkDefault "unix:${identitySocket}";
        data_dir = mkDefault "/var/lib/homesystem/identity";
        public_keys_path = mkDefault publicKeys;
      };

      drive.settings = {
        listen = mkDefault "unix:${driveSocket}";
        storage_root = mkDefault cfg.drive.storageDir;
        public_keys_path = mkDefault publicKeys;
        ffmpeg_path = mkDefault "${pkgs.ffmpeg-headless}/bin/ffmpeg";
      } // optionalAttrs cfg.events.enable {
        events.url = mkDefault "nats://127.0.0.1:${toString config.services.nats.port}";
      };

      gateway.settings = {
        listen = mkDefault "${cfg.gateway.address}:${toString cfg.gateway.port}";
        public_keys_path = mkDefault publicKeys;
        routes = mkDefault [
          { prefix = "/api/v1/auth"; upstream = "unix:${identitySocket}"; }
          { prefix = "/api/v1/me"; upstream = "unix:${identitySocket}"; }
          { prefix = "/api/v1/users"; upstream = "unix:${identitySocket}"; }
          { prefix = "/api/v1/drive"; upstream = "unix:${driveSocket}"; }
        ];
      } // optionalAttrs (cfg.webPackage != null) {
        web_root = mkDefault "${cfg.webPackage}";
      } // optionalAttrs (cfg.gateway.tls != null) {
        tls = mkDefault {
          cert_path = "${gatewayCredentials}/tls-cert";
          key_path = "${gatewayCredentials}/tls-key";
        };
      };
    };

    environment.etc = lib.listToAttrs (map
      (service: lib.nameValuePair "homesystem/${service}.toml" { source = configFile service; })
      services);

    environment.systemPackages = [ identityCli ];

    users.groups.homesystem = { };
    users.users = lib.listToAttrs (map
      (service: lib.nameValuePair "hs-${service}" {
        isSystemUser = true;
        group = "homesystem";
        description = "homeSystem ${service} service";
      })
      services);

    systemd.tmpfiles.settings."10-homesystem".${cfg.drive.storageDir}.d = {
      user = "hs-drive";
      group = "homesystem";
      mode = "0700";
    };

    systemd.services.homesystem-identity = unit "identity" {
      description = "homeSystem identity service";
      execStart = "${cfg.package}/bin/hs-identity serve";
      extra = socketService "identity" // {
        StateDirectory = "homesystem/identity";
        StateDirectoryMode = "0700";
        MemoryDenyWriteExecute = true;
      } // optionalAttrs (onUnixSocket cfg.identity.settings) {
        # Reached only through its Unix socket.
        IPAddressDeny = "any";
      };
    };

    systemd.services.homesystem-drive = unit "drive" {
      description = "homeSystem drive service";
      execStart = "${cfg.package}/bin/hs-drive";
      wants = [ "homesystem-identity.service" ] ++ optional cfg.events.enable "nats.service";
      # No MemoryDenyWriteExecute: it would also apply to the ffmpeg it runs for thumbnails.
      extra = socketService "drive" // {
        ReadWritePaths = [ cfg.drive.storageDir ];
      } // optionalAttrs (onUnixSocket cfg.drive.settings) {
        # Reached only through its Unix socket; talks to NATS on localhost.
        IPAddressAllow = "localhost";
        IPAddressDeny = "any";
      };
    };

    systemd.services.homesystem-gateway = unit "gateway" {
      description = "homeSystem gateway";
      execStart = "${cfg.package}/bin/hs-gateway";
      wants = [ "homesystem-identity.service" "homesystem-drive.service" ];
      extra = {
        # Bind :80/:443 without running as root.
        AmbientCapabilities = [ "CAP_NET_BIND_SERVICE" ];
        CapabilityBoundingSet = [ "CAP_NET_BIND_SERVICE" ];
        MemoryDenyWriteExecute = true;
        LoadCredential = optionals (cfg.gateway.tls != null) [
          "tls-cert:${cfg.gateway.tls.certFile}"
          "tls-key:${cfg.gateway.tls.keyFile}"
        ];
      };
    };

    services.nats = mkIf cfg.events.enable {
      enable = true;
      jetstream = true;
      settings.host = mkDefault "127.0.0.1";
    };

    # nats-server can't notify systemd, so the unit would count as started before
    # it listens and the drive's connect would fail. Hold the unit in "starting"
    # until the port accepts connections; units ordered after it are then safe.
    systemd.services.nats.serviceConfig.ExecStartPost = mkIf cfg.events.enable
      (pkgs.writeShellScript "nats-wait-listening" ''
        for _ in $(seq 300); do
          (exec 3<>/dev/tcp/${config.services.nats.settings.host}/${toString config.services.nats.port}) 2>/dev/null && exit 0
          sleep 0.1
        done
        echo "nats is not listening after 30s" >&2
        exit 1
      '');

    networking.firewall.allowedTCPPorts = optionals cfg.openFirewall [ cfg.gateway.port ];
  };
}
