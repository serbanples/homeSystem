{
  description = "homeSystem — self-hosted home server: NixOS image, Rust services, cloud relay, clients";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, flake-utils, rust-overlay }:
    {
      # `services.homesystem`, with the packages from this flake as defaults.
      nixosModules.default = { lib, pkgs, ... }:
        let packages = self.packages.${pkgs.stdenv.hostPlatform.system};
        in {
          imports = [ ./os/modules/homesystem.nix ];
          services.homesystem.package = lib.mkDefault packages.homesystem;
          services.homesystem.webPackage = lib.mkDefault packages.homesystem-web;
        };
    } // flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };
        lib = pkgs.lib;

        # Single source of truth for the Rust toolchain: rust-toolchain.toml.
        rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
        rustPlatform = pkgs.makeRustPlatform {
          cargo = rustToolchain;
          rustc = rustToolchain;
        };

        rustSrc = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./crates
          ];
        };

        # All workspace crates/binaries in one derivation; split per service when the
        # NixOS module needs independent packages.
        homesystem = rustPlatform.buildRustPackage {
          pname = "homesystem";
          version = (lib.importTOML ./Cargo.toml).workspace.package.version;
          src = rustSrc;
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [ "--workspace" ];
          cargoTestFlags = [ "--workspace" ];
          # sqlx's proc-macro crate (used by `sqlx::migrate!`) links system SQLite.
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.sqlite ];
          # Integration tests start a throwaway NATS server (event bus) and make
          # video thumbnails with ffmpeg.
          nativeCheckInputs = [ pkgs.nats-server pkgs.ffmpeg-headless ];
        };

        # The web client (static files the gateway serves). Only @homesystem/web and
        # its workspace dependencies are fetched and installed.
        webSrc = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./package.json
            ./pnpm-lock.yaml
            ./pnpm-workspace.yaml
            ./clients/web
            ./clients/packages
          ];
        };
        pnpm = pkgs.pnpm_10;
        homesystem-web = pkgs.stdenvNoCC.mkDerivation (finalAttrs: {
          pname = "homesystem-web";
          version = (lib.importJSON ./clients/web/package.json).version;
          src = webSrc;
          pnpmWorkspaces = [ "@homesystem/web..." ];
          pnpmDeps = pkgs.fetchPnpmDeps {
            inherit (finalAttrs) pname version src pnpmWorkspaces;
            inherit pnpm;
            fetcherVersion = 5;
            # Update after changing client dependencies: set to lib.fakeHash, build,
            # and copy the hash from the error.
            hash = "sha256-J+ux2KsIRwvqFIJydMd3rJX5pA5WoEbXCHGpKzlJxQM=";
          };
          nativeBuildInputs = [ pkgs.nodejs_22 pnpm pkgs.pnpmConfigHook ];
          buildPhase = ''
            runHook preBuild
            pnpm --filter @homesystem/web build
            runHook postBuild
          '';
          installPhase = ''
            runHook preInstall
            cp -r clients/web/dist $out
            runHook postInstall
          '';
        });
      in
      {
        packages = {
          inherit homesystem homesystem-web;
          default = homesystem;
        };

        checks = {
          inherit homesystem; # builds + runs `cargo test --workspace`

          rust-fmt = pkgs.runCommand "rust-fmt" { nativeBuildInputs = [ rustToolchain ]; } ''
            export HOME=$TMPDIR
            cd ${rustSrc}
            cargo fmt --all -- --check
            touch $out
          '';
        } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          # Boots VMs: the NixOS module end to end (os/tests/).
          nixos-module = import ./os/tests/module.nix { inherit pkgs self; };
        };

        devShells.default = pkgs.mkShell {
          packages = [
            rustToolchain
            pkgs.cargo-nextest
            pkgs.sqlx-cli
            pkgs.pkg-config
            pkgs.sqlite
            pkgs.nodejs_22
            pkgs.pnpm
            pkgs.ffmpeg
            pkgs.nats-server
            pkgs.natscli
          ] ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [
            pkgs.podman
          ];

          RUST_LOG = "info";
          HS_CONFIG_DIR = "./dev/config";
        };

        formatter = pkgs.nixpkgs-fmt;
      });
}
