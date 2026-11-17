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
    flake-utils.lib.eachDefaultSystem (system:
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
      in
      {
        packages = {
          inherit homesystem;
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
