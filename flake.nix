{
  description = "Agent monitoring - push system metrics to Prometheus remote write";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs?ref=nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
  };

  outputs = {
    self,
    nixpkgs,
    rust-overlay,
    crane,
  }: let
    supportedSystems = ["x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin"];
    forAllSystems = nixpkgs.lib.genAttrs supportedSystems;

    mkCrane = system: let
      overlays = [(import rust-overlay)];
      pkgs = import nixpkgs {
        inherit system overlays;
      };

      # clippy and rustfmt are only needed by the checks, but sharing one toolchain
      # lets the checks reuse the package's dependency artifacts.
      rustToolchain = pkgs.rust-bin.stable.latest.minimal.override {
        extensions = ["clippy" "rustfmt"];
      };
      craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
      src = craneLib.cleanCargoSource ./.;

      commonArgs = {
        inherit src;
        inherit (craneLib.crateNameFromCargoToml {inherit src;}) pname version;

        buildInputs = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin [
          pkgs.libiconv
          pkgs.apple-sdk_15
        ];
      };

      cargoArtifacts = craneLib.buildDepsOnly commonArgs;
    in {
      inherit pkgs craneLib src commonArgs cargoArtifacts;
    };

    mkPackage = system: let
      inherit (mkCrane system) craneLib commonArgs cargoArtifacts;
    in
      craneLib.buildPackage (commonArgs
        // {
          inherit cargoArtifacts;
          doCheck = false;
        });

    mkChecks = system: let
      inherit (mkCrane system) pkgs craneLib src commonArgs cargoArtifacts;
    in {
      package = mkPackage system;
      test = craneLib.cargoTest (commonArgs
        // {
          inherit cargoArtifacts;
          # reqwest's rustls platform verifier needs a CA bundle to build a client.
          SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
        });
      clippy = craneLib.cargoClippy (commonArgs
        // {
          inherit cargoArtifacts;
          cargoClippyExtraArgs = "--all-targets -- -D warnings";
        });
      fmt = craneLib.cargoFmt {inherit src;};
    };

    mkStaticBin = system: let
      overlays = [(import rust-overlay)];
      pkgs = import nixpkgs {inherit system overlays;};
      crossPkgs =
        if system == "x86_64-linux"
        then pkgs.pkgsCross.musl64
        else pkgs.pkgsCross.aarch64-multiplatform-musl;
      targetCC = "${crossPkgs.stdenv.cc}/bin/${crossPkgs.stdenv.cc.targetPrefix}cc";

      rustTargetTriple =
        if system == "x86_64-linux"
        then "x86_64-unknown-linux-musl"
        else "aarch64-unknown-linux-musl";

      rustToolchain = pkgs.rust-bin.stable.latest.minimal.override {
        targets = [rustTargetTriple];
      };
      craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
      src = craneLib.cleanCargoSource ./.;

      targetEnv = builtins.replaceStrings ["-"] ["_"] rustTargetTriple;
      commonArgs = {
        inherit src;
        inherit (craneLib.crateNameFromCargoToml {inherit src;}) pname version;
        CARGO_BUILD_TARGET = rustTargetTriple;
        "CC_${targetEnv}" = targetCC;
        "CARGO_TARGET_${pkgs.lib.toUpper targetEnv}_LINKER" = targetCC;
      };

      cargoArtifacts = craneLib.buildDepsOnly commonArgs;
    in
      craneLib.buildPackage (commonArgs
        // {
          inherit cargoArtifacts;
          doCheck = false;
        });

    mkReleaseBin = system: let
      pkgs = nixpkgs.legacyPackages.${system};
      release = builtins.fromJSON (builtins.readFile ./packaging/linux/release.json);
      arch = pkgs.stdenv.hostPlatform.parsed.cpu.name;
    in
      pkgs.stdenvNoCC.mkDerivation {
        pname = "agemon";
        inherit (release) version;
        src = pkgs.fetchurl {
          url = "https://github.com/sakti/agemon/releases/download/v${release.version}/agemon-v${release.version}-${arch}-unknown-linux-musl.tar.gz";
          sha256 = release.hashes.${arch};
        };
        dontFixup = true;
        installPhase = ''
          install -Dm755 agemon "$out/bin/agemon"
        '';
        meta.mainProgram = "agemon";
      };

    mkLinuxPackages = system: let
      pkgs = nixpkgs.legacyPackages.${system};
      binary = mkStaticBin system;
      version = builtins.replaceStrings ["-"] ["~"] binary.version;
      arch =
        if system == "x86_64-linux"
        then "amd64"
        else "arm64";
      rpmArch = pkgs.stdenv.hostPlatform.parsed.cpu.name;
      stagePackage = ''
        install -Dm755 ${binary}/bin/agemon pkg/usr/bin/agemon
        readelf -l -d pkg/usr/bin/agemon > elf.txt
        if grep -Eq 'INTERP|\(NEEDED\)' elf.txt; then exit 1; fi
        install -Dm600 ${./packaging/linux/agemon.env.example} pkg/etc/agemon/agemon.env
        install -Dm644 ${./packaging/linux/agemon.service} pkg/usr/lib/systemd/system/agemon.service
        substituteInPlace pkg/usr/lib/systemd/system/agemon.service \
          --replace-fail /usr/local/bin/agemon /usr/bin/agemon
      '';
    in {
      agemon-bin = mkReleaseBin system;
      docker = mkDockerImage system;
      rpm =
        pkgs.runCommand "agemon-${binary.version}-${rpmArch}-rpm" {
          nativeBuildInputs = [pkgs.nfpm pkgs.binutils pkgs.rpm];
          ARCH = arch;
          VERSION = version;
        } ''
          ${stagePackage}
          mkdir -p "$out"
          ln -s ${./packaging/rpm} rpm
          export SOURCE_DATE_EPOCH=1
          nfpm package -f rpm/nfpm.yaml -p rpm -t "$out/"
          rpm --dbpath "$PWD/db" -qp --qf '%{NAME} %{VERSION} %{ARCH}\n' "$out"/*.rpm | grep -Fx "agemon ${version} ${rpmArch}"
          rpm --dbpath "$PWD/db" -qp --qf '[%{FILENAMES} %{FILEFLAGS:fflags}\n]' "$out"/*.rpm | grep -Fx '/etc/agemon/agemon.env cn'
        '';
      deb =
        pkgs.runCommand "agemon-${binary.version}-${arch}-deb" {
          nativeBuildInputs = [pkgs.dpkg pkgs.binutils];
        } ''
          ${stagePackage}
          mkdir -p pkg/DEBIAN "$out"
          cp ${./packaging/debian/control} pkg/DEBIAN/control
          chmod u+w pkg/DEBIAN/control
          echo 'Version: ${version}' >> pkg/DEBIAN/control
          echo 'Architecture: ${arch}' >> pkg/DEBIAN/control
          echo /etc/agemon/agemon.env > pkg/DEBIAN/conffiles
          install -m755 ${./packaging/debian/prerm} pkg/DEBIAN/prerm
          install -m755 ${./packaging/debian/postinst} pkg/DEBIAN/postinst
          install -m755 ${./packaging/debian/postrm} pkg/DEBIAN/postrm
          export SOURCE_DATE_EPOCH=1
          dpkg-deb --root-owner-group --build pkg "$out/agemon_${version}_${arch}.deb"
        '';
    };

    mkDockerImage = system: let
      pkgs = nixpkgs.legacyPackages.${system};
      staticBin = mkStaticBin system;
    in
      pkgs.dockerTools.buildLayeredImage {
        name = "agemon";
        tag = "latest";
        maxLayers = 5;
        contents = [
          pkgs.dockerTools.caCertificates
          staticBin
        ];
        config = {
          Entrypoint = ["/bin/agemon"];
        };
      };
  in {
    packages = forAllSystems (system:
      {
        default = mkPackage system;
      }
      // nixpkgs.lib.optionalAttrs (nixpkgs.lib.hasSuffix "-linux" system) (mkLinuxPackages system));

    checks = forAllSystems mkChecks;

    homeManagerModules.default = {
      config,
      lib,
      pkgs,
      ...
    }: let
      cfg = config.services.agemon;
      args =
        [
          "--remote-write-url"
          cfg.remoteWriteUrl
          "--top-processes"
          (toString cfg.topProcesses)
        ]
        ++ lib.optionals (cfg.interval != null) [
          "--interval"
          (toString cfg.interval)
        ]
        ++ lib.optionals (cfg.username != null) [
          "--username"
          cfg.username
        ]
        ++ lib.optionals (cfg.passwordFile != null) [
          "--password-file"
          (toString cfg.passwordFile)
        ]
        ++ lib.optionals (cfg.hostname != null) [
          "--hostname"
          cfg.hostname
        ]
        ++ lib.optionals (cfg.maxQueueBytes != null) [
          "--max-queue-bytes"
          (toString cfg.maxQueueBytes)
        ]
        ++ lib.optionals (cfg.pushTimeout != null) [
          "--push-timeout"
          (toString cfg.pushTimeout)
        ];
    in {
      options.services.agemon = {
        enable = lib.mkEnableOption "agemon service";

        package = lib.mkOption {
          type = lib.types.package;
          default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
          description = "The agemon package to use.";
        };

        interval = lib.mkOption {
          type = lib.types.nullOr lib.types.ints.positive;
          default = null;
          description = "Interval between metric collections in seconds. Default is the agemon default (or AGEMON_INTERVAL from environmentFile).";
        };

        remoteWriteUrl = lib.mkOption {
          type = lib.types.str;
          default = "http://localhost:9090/api/v1/write";
          description = "Prometheus remote write endpoint URL.";
        };

        username = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "Username for Basic authentication.";
        };

        passwordFile = lib.mkOption {
          type = lib.types.nullOr lib.types.path;
          default = null;
          description = ''
            Path to a file containing only the password for Basic authentication
            (e.g. a sops-nix or agenix secret). A trailing newline is ignored.
            Read at runtime, so the secret never enters the Nix store.
          '';
        };

        environmentFile = lib.mkOption {
          type = lib.types.nullOr lib.types.path;
          default = null;
          description = ''
            Optional systemd EnvironmentFile with KEY=value lines, e.g.
            AGEMON_REMOTE_WRITE_PASSWORD=secret. Use passwordFile for a raw secret.
            (Linux only.)
          '';
        };

        topProcesses = lib.mkOption {
          type = lib.types.ints.unsigned;
          default = 10;
          description = "Number of top processes to report by CPU and memory (0 to disable).";
        };

        hostname = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "Value of the hostname label. Default is the system hostname.";
        };

        maxQueueBytes = lib.mkOption {
          type = lib.types.nullOr lib.types.ints.unsigned;
          default = null;
          description = "Maximum size in bytes of the in-memory queue for failed pushes. Default is the agemon default.";
        };

        pushTimeout = lib.mkOption {
          type = lib.types.nullOr lib.types.ints.positive;
          default = null;
          description = "HTTP request timeout for pushing metrics in seconds. Default is the agemon default.";
        };
      };

      config = lib.mkIf cfg.enable (lib.mkMerge [
        (lib.mkIf pkgs.stdenv.isLinux {
          systemd.user.services.agemon = {
            Unit = {
              Description = "Agent Monitoring - push system metrics to Prometheus";
            };

            Service = {
              Type = "simple";
              EnvironmentFile = lib.optionals (cfg.environmentFile != null) [
                cfg.environmentFile
              ];
              ExecStart = "${cfg.package}/bin/agemon ${lib.escapeShellArgs args}";
              Restart = "on-failure";
              RestartSec = 5;
            };

            Install = {
              WantedBy = ["default.target"];
            };
          };
        })
        (lib.mkIf pkgs.stdenv.isDarwin {
          launchd.agents.agemon = {
            enable = true;
            config = {
              ProgramArguments = ["${cfg.package}/bin/agemon"] ++ args;
              KeepAlive = true;
              RunAtLoad = true;
            };
          };
        })
      ]);
    };

    nixosModules.default = {
      config,
      lib,
      pkgs,
      ...
    }: let
      cfg = config.services.agemon;
      args =
        [
          "--remote-write-url"
          cfg.remoteWriteUrl
          "--top-processes"
          (toString cfg.topProcesses)
        ]
        ++ lib.optionals (cfg.interval != null) [
          "--interval"
          (toString cfg.interval)
        ]
        ++ lib.optionals (cfg.username != null) [
          "--username"
          cfg.username
        ]
        ++ lib.optionals (cfg.passwordFile != null) [
          "--password-file"
          "%d/remote-write-password"
        ]
        ++ lib.optionals (cfg.hostname != null) [
          "--hostname"
          cfg.hostname
        ]
        ++ lib.optionals (cfg.maxQueueBytes != null) [
          "--max-queue-bytes"
          (toString cfg.maxQueueBytes)
        ]
        ++ lib.optionals (cfg.pushTimeout != null) [
          "--push-timeout"
          (toString cfg.pushTimeout)
        ];
    in {
      options.services.agemon = {
        enable = lib.mkEnableOption "agemon host metrics agent";

        package = lib.mkOption {
          type = lib.types.package;
          default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
          description = "The agemon package to use.";
        };

        interval = lib.mkOption {
          type = lib.types.nullOr lib.types.ints.positive;
          default = null;
          description = "Interval between metric collections in seconds. Default is the agemon default (or AGEMON_INTERVAL from environmentFile).";
        };

        remoteWriteUrl = lib.mkOption {
          type = lib.types.str;
          default = "http://localhost:9090/api/v1/write";
          description = "Prometheus remote write endpoint URL.";
        };

        username = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "Username for Basic authentication.";
        };

        passwordFile = lib.mkOption {
          type = lib.types.nullOr lib.types.path;
          default = null;
          description = ''
            Path to a root-readable file containing only the password for Basic
            authentication (loaded via systemd LoadCredential).
          '';
        };

        environmentFile = lib.mkOption {
          type = lib.types.nullOr lib.types.path;
          default = null;
          description = "Optional systemd EnvironmentFile with KEY=value lines.";
        };

        topProcesses = lib.mkOption {
          type = lib.types.ints.unsigned;
          default = 10;
          description = "Number of top processes to report by CPU and memory (0 to disable).";
        };

        hostname = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "Value of the hostname label. Default is the system hostname.";
        };

        maxQueueBytes = lib.mkOption {
          type = lib.types.nullOr lib.types.ints.unsigned;
          default = null;
          description = "Maximum size in bytes of the in-memory queue for failed pushes.";
        };

        pushTimeout = lib.mkOption {
          type = lib.types.nullOr lib.types.ints.positive;
          default = null;
          description = "HTTP request timeout for pushing metrics in seconds.";
        };
      };

      config = lib.mkIf cfg.enable {
        systemd.services.agemon = {
          description = "AgeMon host metrics agent";
          wants = ["network-online.target"];
          after = ["network-online.target"];
          wantedBy = ["multi-user.target"];

          serviceConfig = {
            DynamicUser = true;
            EnvironmentFile = lib.mkIf (cfg.environmentFile != null) cfg.environmentFile;
            LoadCredential = lib.mkIf (cfg.passwordFile != null) [
              "remote-write-password:${cfg.passwordFile}"
            ];
            ExecStart = "${cfg.package}/bin/agemon ${lib.escapeShellArgs args}";
            Restart = "on-failure";
            RestartSec = 5;
            CapabilityBoundingSet = "";
            LockPersonality = true;
            MemoryDenyWriteExecute = true;
            ProtectControlGroups = true;
            ProtectKernelLogs = true;
            ProtectKernelModules = true;
            ProtectKernelTunables = true;
            RestrictAddressFamilies = ["AF_INET" "AF_INET6" "AF_UNIX" "AF_NETLINK"];
            RestrictNamespaces = true;
            RestrictRealtime = true;
          };
        };
      };
    };

    devShells = forAllSystems (system: let
      inherit (mkCrane system) pkgs;

      rustToolchainDev = pkgs.rust-bin.stable.latest.default.override {
        extensions = ["rust-src" "clippy"];
      };
    in {
      default = pkgs.mkShell {
        inputsFrom = [self.packages.${system}.default];
        buildInputs = [
          rustToolchainDev
          pkgs.rust-analyzer
          pkgs.cargo-watch
          pkgs.cargo-edit
        ];

        RUST_SRC_PATH = rustToolchainDev + "/lib/rustlib/src/rust/library";

        shellHook = ''
          echo "🚀 agemon development environment loaded!"
          echo "Available commands:"
          echo "  cargo run    - Run the application"
          echo "  cargo watch  - Watch for changes and rebuild"
          echo "  cargo test   - Run tests"
          echo ""
        '';
      };
    });

    apps = forAllSystems (system: {
      default = {
        type = "app";
        program = "${self.packages.${system}.default}/bin/agemon";
        meta.description = "Push system metrics to Prometheus remote write";
      };
    });
  };
}
