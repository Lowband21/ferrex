{
  description = "Ferrex development environment";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.rust-overlay.url = "github:oxalica/rust-overlay";
  inputs.crane.url = "github:ipetkov/crane";
  # Release identity for the outermost package layer only (see nix/build-info/README.md).
  inputs.build-info = {
    url = "path:./nix/build-info";
    flake = false;
  };

  outputs =
    # build-info is optional so callers that invoke `outputs` by hand with an explicit input
    # set (such as a host configuration's adapter) keep evaluating: without it, packages are
    # simply unversioned.
    { self, nixpkgs, rust-overlay, crane, build-info ? null }:
    let
      # The landing queue assigns versions outside the tree; controllers pass them in by
      # overriding the build-info input. Compiled packages never see these values.
      buildInfo =
        if build-info == null then { } else builtins.fromJSON (builtins.readFile "${build-info}/build-info.json");
      releaseVersion = if (buildInfo.version or null) != null then buildInfo.version else "unversioned";
      releaseRevision =
        if (buildInfo.revision or null) != null then buildInfo.revision else (self.rev or self.dirtyRev or "unknown");
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      # macOS gets only the desktop player (see `darwinPlayerPackages`): checks, apps other
      # than the player, and development shells stay Linux-only.
      darwinSystems = [ "aarch64-darwin" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f system);

      # Windows cross builds and test loop (nix/windows), built from
      # x86_64 Linux only: its dev shells, and `legacyPackages.x86_64-linux.windows`.
      windowsFor =
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
            # The test image installs Windows from Microsoft's evaluation ISO (nix/windows/image).
            config.allowUnfree = true;
          };
        in
        import ./nix/windows {
          inherit pkgs crane;
          icedCompositor = {
            baseRev = icedFerrexCompositorBaseRev;
            patch = icedFerrexCompositorPatch;
            patchSha256 = icedFerrexCompositorPatchSha256;
            imageQueuePatch = icedMacImageQueuePatch;
            imageQueuePatchSha256 = icedMacImageQueuePatchSha256;
            inherit winitVersion winitWindowsCursorPatch;
          };
          rustToolchain = pkgs.callPackage ./nix/dev-toolchain.nix {
            targets = [ "x86_64-pc-windows-gnullvm" ];
          };
        };

      webosFor =
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          };
        in
        import ./nix/webos { inherit pkgs; };

      # libmpv linked into Ferrex must use mpv's LGPL source profile. The
      # nixpkgs default enables GPL code and GPL FFmpeg options, which is valid
      # for the standalone player but not for this permissively licensed app.
      mpvOverlay_0_41_0_lgpl =
        final: prev:
        let
          ffmpegLgpl = prev.ffmpeg_8-headless.override {
            withGPL = false;
            withVersion3 = false;
            withUnfree = false;
          };

          mpvBase = assert prev.lib.assertMsg (prev.mpv-unwrapped.version == "0.41.0")
            "Ferrex's reviewed libmpv profile must be updated explicitly";
          prev.mpv-unwrapped;

          mpvLgpl = (mpvBase.override {
            ffmpeg = ffmpegLgpl;
            cddaSupport = false;
            dvbinSupport = false;
            dvdnavSupport = false;
            rubberbandSupport = false;
          }).overrideAttrs (old: {
            mesonFlags = (old.mesonFlags or [ ]) ++ [
              (prev.lib.mesonBool "gpl" false)
            ];
            postConfigure = (old.postConfigure or "") + ''
              mpv_options="meson-info/intro-buildoptions.json"
              ${prev.python3}/bin/python3 - "$mpv_options" <<'PY'
              import json
              import sys

              with open(sys.argv[1], encoding="utf-8") as options_file:
                  options = json.load(options_file)
              if not any(option["name"] == "gpl" and option["value"] is False for option in options):
                  raise SystemExit("Ferrex libmpv profile did not resolve gpl=false")
              PY
            '';
            installCheckPhase = if prev.stdenv.hostPlatform.isLinux then ''
              mpv_version="$($out/bin/mpv --no-config --version)"
              printf '%s\n' "$mpv_version" | grep -q '^mpv v0\.41\.0 '
              test -e "$out/lib/libmpv.so.2"

              ffmpeg_license="$(${ffmpegLgpl.bin}/bin/ffmpeg -hide_banner -L 2>&1)"
              printf '%s\n' "$ffmpeg_license" | grep -q 'GNU Lesser General Public'
              ffmpeg_build="$(${ffmpegLgpl.bin}/bin/ffmpeg -hide_banner -buildconf 2>&1)"
              if printf '%s\n' "$ffmpeg_build" | grep -Eq -- '--enable-(gpl|nonfree|version3)'; then
                echo "Ferrex libmpv profile unexpectedly linked restricted FFmpeg options" >&2
                exit 1
              fi
              echo "validated Ferrex LGPL-only mpv/FFmpeg profile"
            '' else prev.lib.optionalString prev.stdenv.hostPlatform.isDarwin ''
              # nixpkgs skips `mpv --version` on macOS (it can hang without a window server).
              test -e "$out/lib/libmpv.2.dylib"

              # Check the FFmpeg libraries supplied to mpv directly. A
              # headless Mac builder can kill the separate CLI at startup.
              ${prev.python3}/bin/python3 - "${ffmpegLgpl.lib}/lib" <<'PY'
              import ctypes
              from pathlib import Path
              import sys

              def query(library, symbol):
                  fn = getattr(library, symbol)
                  fn.argtypes = []
                  fn.restype = ctypes.c_char_p
                  return fn()

              forbidden = (b"--enable-gpl", b"--enable-nonfree", b"--enable-version3")
              libraries = (
                  "avcodec", "avdevice", "avfilter", "avformat", "avutil", "swresample", "swscale"
              )
              for name in libraries:
                  library = ctypes.CDLL(str(Path(sys.argv[1]) / f"lib{name}.dylib"))
                  license_text = query(library, f"{name}_license")
                  if license_text != b"LGPL version 2.1 or later":
                      raise SystemExit(f"Unexpected license for lib{name} ({license_text!r})")
                  config = query(library, f"{name}_configuration") or b""
                  if not config.strip() or any(flag in config for flag in forbidden):
                      raise SystemExit(f"Missing or restricted FFmpeg configuration for lib{name}")
              PY
              echo "validated Ferrex LGPL-only mpv/FFmpeg profile (macOS)"
            '';
            passthru = (old.passthru or { }) // {
              ferrexLicenseProfile = "LGPL-2.1-or-later";
              ferrexFfmpeg = ffmpegLgpl;
            };
            meta = (old.meta or { }) // {
              license = [ prev.lib.licenses.lgpl21Plus ];
            };
          });
        in
        {
          ferrexMpv_0_41_0 = mpvLgpl;
        };

      workspaceToml = fromTOML (builtins.readFile ./Cargo.toml);
      workspaceVersion = workspaceToml.workspace.package.version or "0.0.0";

      icedFerrexCompositorBaseRev = "577abb7fa132ecd160adb5c8dfaf5c187b4f888d";
      icedFerrexCompositorSource =
        "git+https://github.com/Lowband21/iced-ferrex.git#${icedFerrexCompositorBaseRev}";
      icedFerrexCompositorPatch = ./nix/patches/iced-custom-compositor.patch;
      icedFerrexCompositorPatchSha256 =
        "490a0fa208731bb0c05f01ccc13775eafe670460a4fab26e473f7421f550b726";
      icedMacFullscreenPatch = ./nix/patches/iced-macos-fullscreen.patch;
      icedMacFullscreenPatchSha256 =
        "3b64792e6162e30d3c9d135cb958694809397480153a583a675bd3779cb51fb6";
      icedMacImageQueuePatch = ./nix/patches/iced-macos-image-queue.patch;
      icedMacImageQueuePatchSha256 =
        "8e94fa16078f0c4ce1fd1198f96f6469a41ea823897940bdbb7c364b699c5d4f";
      winitWaylandZeroConfigureResizePatch =
        ./nix/patches/winit-wayland-zero-configure-resize.patch;
      winitWaylandZeroConfigureResizePatchSha256 =
        "2cbc1549d384aaae199008b7c440453c8c902333e6e413e7698a044d7b01f7e1";
      winitVersion = "0.30.13";
      winitWindowsCursorPatch =
        let
          patch = ./nix/patches/winit-windows-cursor-reentry.patch;
        in
        assert nixpkgs.lib.assertMsg
          (builtins.hashFile "sha256" patch == "fefc53c5eb2f26c5ee0fe27b3dbf2a58f151b28b48646305f8f424486af3fc57")
          "Ferrex's winit Windows cursor re-entry patch hash drifted";
        patch;
      winitCratesIoSource =
        "registry+https://github.com/rust-lang/crates.io-index";

      # Validation needs native gamepad discovery, but no media runtime.
      playerCheckInputs = pkgs: [
        pkgs.systemdMinimal
        pkgs.systemdMinimal.dev
      ];

      playerMediaInputs = { pkgs, mpv }:
        playerCheckInputs pkgs ++ [
          mpv
          mpv.dev
          pkgs.libva
          pkgs.libdrm
          pkgs.mesa
          pkgs.vulkan-loader
          # winit loads Wayland/X11 libs via dlopen; ensure they're in the shell
          # environment so `cargo run` binaries can find them on NixOS.
          pkgs.wayland
          pkgs.libxkbcommon
          pkgs.libx11
          pkgs.libxcursor
          pkgs.libxi
          pkgs.libxrandr
        ];

      makePlayerRuntimeEnv = { pkgs, mpv }:
        let
          gpuLibraryPath = nixpkgs.lib.concatStringsSep ":" [
            "${pkgs.wayland}/lib"
            "${pkgs.libxkbcommon}/lib"
            "${pkgs.libx11}/lib"
            "${pkgs.libxcursor}/lib"
            "${pkgs.libxi}/lib"
            "${pkgs.libxrandr}/lib"
            "${pkgs.vulkan-loader}/lib"
            "${mpv}/lib"
          ];
        in
        {
          inherit gpuLibraryPath;

          gpuEnvironment = ''
            # Prefer system GPU drivers on NixOS for Vulkan/GL discovery.
            if [ -d /run/opengl-driver ]; then
              export LD_LIBRARY_PATH="/run/opengl-driver/lib''${LD_LIBRARY_PATH:+:}$LD_LIBRARY_PATH"
              export LIBGL_DRIVERS_PATH="/run/opengl-driver/lib/dri"
              export LIBVA_DRIVERS_PATH="/run/opengl-driver/lib/dri"
              export __EGL_VENDOR_LIBRARY_DIRS="/run/opengl-driver/share/glvnd/egl_vendor.d''${__EGL_VENDOR_LIBRARY_DIRS:+:}$__EGL_VENDOR_LIBRARY_DIRS"

              if [ -z "''${LIBVA_DRIVER_NAME:-}" ]; then
                if [ -f /run/opengl-driver/lib/dri/radeonsi_drv_video.so ]; then
                  export LIBVA_DRIVER_NAME=radeonsi
                fi
              fi

              if [ -d /run/opengl-driver/share/vulkan/icd.d ]; then
                shopt -s nullglob
                icds=(/run/opengl-driver/share/vulkan/icd.d/*.json)
                shopt -u nullglob
                if [ "''${#icds[@]}" -gt 0 ]; then
                  export VK_ICD_FILENAMES="$(IFS=:; echo "''${icds[*]}")"
                fi
              fi
            else
              # Non-NixOS fallback: use the Mesa packages in this environment.
              export LD_LIBRARY_PATH="${pkgs.mesa}/lib''${LD_LIBRARY_PATH:+:}$LD_LIBRARY_PATH"
              export LIBGL_DRIVERS_PATH="${pkgs.mesa}/lib/dri"
              export LIBVA_DRIVERS_PATH="${pkgs.mesa}/lib/dri"
              export __EGL_VENDOR_LIBRARY_DIRS="${pkgs.mesa}/share/glvnd/egl_vendor.d''${__EGL_VENDOR_LIBRARY_DIRS:+:}$__EGL_VENDOR_LIBRARY_DIRS"
            fi
          '';
        };

    in
    {
      overlays.mpv_0_41_0_lgpl = mpvOverlay_0_41_0_lgpl;

      packages = nixpkgs.lib.genAttrs (systems ++ darwinSystems) (
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
            config.allowUnfree = true;
          };

          pkgsPlayer = import nixpkgs {
            inherit system;
            overlays = [
              self.overlays.mpv_0_41_0_lgpl
              rust-overlay.overlays.default
            ];
            config.allowUnfree = true;
          };
          # What the server reads films with. The FFmpeg that converts them (ferrexFfmpeg) cannot
          # do it: `ffmpeg-next` does not compile against the picture formats that it adds. The
          # full variant would bring hundreds of megabytes that the server never uses.
          ffmpegLibrary = pkgs.ffmpeg-headless;
          libclang = pkgs.llvmPackages.libclang;
          libclangPlayer = pkgsPlayer.llvmPackages.libclang;

          rustToolchain = pkgs.rust-bin.stable."1.92.0".default;
          rustToolchainPlayer = pkgsPlayer.rust-bin.stable."1.92.0".default;
          craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
          craneLibPlayer =
            let base = (crane.mkLib pkgsPlayer).overrideToolchain rustToolchainPlayer;
            in if pkgsPlayer.stdenv.hostPlatform.isDarwin
              then base.overrideScope darwinCrane
              else base;
          mpvVulkanRenderPrototype = import ./nix/prototypes/mpv-vulkan-render {
            inherit pkgs pkgsPlayer;
          };

          src =
            let
              sourceRoot = toString ./.;
              generatedSourceRoots = map (name: "${sourceRoot}/${name}") [
                ".direnv"
                ".flatpak-builder"
                # Changelog and static site output are independent of compiled packages.
                "CHANGELOG.md"
                "docs"
                "cache"
                "target"
                "target-nix"
              ];
              isGeneratedSource = path:
                let
                  pathString = toString path;
                in
                nixpkgs.lib.any (
                  prefix:
                  pathString == prefix
                  || nixpkgs.lib.hasPrefix "${prefix}/" pathString
                ) generatedSourceRoots;
              sqlxFilter = path: _type: (builtins.match ".*\.sqlx/.*" path) != null;
              migrationsFilter = path: _type: (builtins.match ".*/migrations/.*\.sql$" path) != null;
              querySourceFilter = path: _type: (builtins.match ".*/crates/[^/]+/src/.*\.sql$" path) != null;
              wgslFilter = path: _type: (builtins.match ".*\.wgsl$" path) != null;
              ttfFilter = path: _type: (builtins.match ".*\.ttf$" path) != null;
              # The converter embeds the films it tries each graphics device on.
              trialFilmFilter = path: _type:
                (builtins.match ".*/src/hardware/films/[^/]+\.mkv$" path) != null;
              # Native presets embed these reviewed fixture sources at compile
              # time. Keep the exact inputs without copying generated captures.
              playerDesignSourceFilter = path: _type: builtins.elem (toString path) (
                map (name: "${sourceRoot}/design/${name}") [
                  "tokens.json"
                  "tokens/shipped.json"
                  "assets/credits/tmdb.svg"
                  "assets/credits/tmdb.png"
                  "fixtures/channel-acceptance-001.json"
                  "fixtures/collection-continuation-catalog-001.json"
                  "fixtures/pair-agency-001.json"
                ]
              );
              # The wallpapers embed these exact reviewed inputs at compile time.
              wallpaperSourceFilter = path: _type: builtins.elem (toString path) (
                map (name: "${sourceRoot}/${name}") [
                  "crates/ferrex-design/assets/paintings/teal.jpg"
                  "crates/ferrex-design/assets/paintings/plum.jpg"
                  "crates/ferrex-design/assets/paintings/copper.jpg"
                ]
              );
              # The server embeds the Lab workbench with include_str!.
              labAssetFilter = path: _type: builtins.elem (toString path) (
                map (name: "${toString ./.}/crates/ferrex-server/lab/${name}")
                  [ "index.html" "lab.js" "lab.css" ]
              );
            in
            nixpkgs.lib.cleanSourceWith {
              src = ./.;
              # `path:.` package smokes include untracked implementation files,
              # but must not ingest ignored Flatpak/target build trees whose
              # vendored Cargo manifests are unrelated to this workspace.
              filter =
                path: type:
                !(isGeneratedSource path)
                # The standalone Mac probe has its own Cargo workspace.
                && toString path != "${sourceRoot}/spikes/mpv-vulkan-render/moltenvk-probe"
                && (
                  (sqlxFilter path type)
                  || (migrationsFilter path type)
                  || (querySourceFilter path type)
                  || (wgslFilter path type)
                  || (ttfFilter path type)
                  || (trialFilmFilter path type)
                  || (playerDesignSourceFilter path type)
                  || (wallpaperSourceFilter path type)
                  || (labAssetFilter path type)
                  || toString path == "${sourceRoot}/crates/ferrex-server/src/handlers/users/auth/oidc/sign-in.css"
                  || (craneLib.filterCargoSources path type)
                );
            };

          # The mirror retains the fonts commit outside its advertised branches.
          pinnedGitCheckout = packages: checkout:
            if nixpkgs.lib.any
              (package: (package.source or "") == "git+https://github.com/project-gauntlet/iced_fonts.git?rev=31970b2526f8b956d11473b1d3d27e46f0d3a6ae#31970b2526f8b956d11473b1d3d27e46f0d3a6ae")
              packages
            then checkout.overrideAttrs (_: {
              src = pkgsPlayer.fetchgit {
                url = "https://github.com/project-gauntlet/iced_fonts.git";
                rev = "31970b2526f8b956d11473b1d3d27e46f0d3a6ae";
                hash = "sha256-hX+45thUQ0cX/Xo36jCS8dllZJxm1c3CSktHSrlu1dw=";
              };
            })
            else checkout;

          stableCargoVendorDir = craneLibPlayer.vendorCargoDeps {
            inherit src;
            overrideVendorGitCheckout = pinnedGitCheckout;
          };

          # The Mac may have evicted its copy of the unpacked registry while
          # the workstation still has it. The remote builder only accepts
          # authenticated inputs. Give it the Cargo.lock-verified archives
          # directly and keep the patched Git checkouts in Crane.
          darwinRegistry = lockedRegistry ./Cargo.lock;
          lockedRegistry = lockFile:
            let
              lock = builtins.fromTOML (builtins.readFile lockFile);
              crates = builtins.partition
                (package: (package.source or "") == "registry+https://github.com/rust-lang/crates.io-index")
                lock.package;
              entry = package:
                let
                  name = "${package.name}-${package.version}";
                  crate = import <nix/fetchurl.nix> {
                    name = "ferrex-crate-${name}";
                    url = "https://static.crates.io/crates/${package.name}/${package.version}/download";
                    sha256 = package.checksum;
                  };
                in
                "${name} ${package.checksum} ${crate}\n";
            in
            {
              manifest = nixpkgs.lib.concatMapStrings entry crates.right;
              otherSources = lock // { package = crates.wrong; };
            };

          unpackRegistry = ''
            mkdir -p "$registry"
            while read -r name checksum archive; do
              dir="$registry/$name"
              mkdir "$dir"
              tar -xzf "$archive" -C "$dir" --strip-components=1 --no-same-owner
              test -s "$dir/Cargo.toml"
              printf '{"files":{},"package":"%s"}\n' "$checksum" > "$dir/.cargo-checksum.json"
            done < "$crateManifestPath"
          '';

          # Crane's Git checkout helper has its own Cargo.lock. Unpack its
          # verified archives inside the helper build too, so an evicted
          # crate never needs an unsigned transfer from the workstation.
          darwinCrane = _final: prev: {
            craneUtils = prev.craneUtils.overrideAttrs (old: {
              cargoDeps = null;
              cargoVendorDir = "ferrex-crates";
              passAsFile = (old.passAsFile or [ ]) ++ [ "crateManifest" ];
              crateManifest = (lockedRegistry old.cargoDeps.lockFile).manifest;
              cargoDepsHook = ''
                registry="$sourceRoot/$cargoVendorDir"
                ${unpackRegistry}
              '';
            });
          };

          vulkanMpv = mpvVulkanRenderPrototype.mpv;
          vulkanPlayerRuntime = makePlayerRuntimeEnv {
            pkgs = pkgsPlayer;
            mpv = vulkanMpv;
          };
          vulkanPlayerMediaBuildInputs = playerMediaInputs {
            pkgs = pkgsPlayer;
            mpv = vulkanMpv;
          };

          # Apply the reviewable custom-compositor seam and Wayland
          # zero-configure resize semantics only to the composited player's
          # vendored dependency closure.
          vulkanPlayerCargoVendorDir =
            assert nixpkgs.lib.assertMsg
              (builtins.hashFile "sha256" icedFerrexCompositorPatch == icedFerrexCompositorPatchSha256)
              "Ferrex's Iced custom-compositor patch hash drifted";
            assert nixpkgs.lib.assertMsg
              (builtins.hashFile "sha256" winitWaylandZeroConfigureResizePatch
                == winitWaylandZeroConfigureResizePatchSha256)
              "Ferrex's winit Wayland zero-configure resize patch hash drifted";
            craneLibPlayer.vendorCargoDeps ({
              inherit src;

              overrideVendorCargoPackage =
                package: checkout:
                if pkgsPlayer.stdenv.hostPlatform.isLinux && package.name == "winit" then
                  assert nixpkgs.lib.assertMsg
                    (package.version == winitVersion)
                    "Ferrex's winit Wayland resize patch base version no longer matches Cargo.lock";
                  assert nixpkgs.lib.assertMsg
                    ((package.source or "") == winitCratesIoSource)
                    "Ferrex's winit Wayland resize patch source no longer matches Cargo.lock";
                  checkout.overrideAttrs (old: {
                    patches = (old.patches or [ ]) ++ [ winitWaylandZeroConfigureResizePatch ];
                    postPatch = (old.postPatch or "") + ''
                      grep -Fq 'fn client_controls_both_dimensions(' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'let compositor_defers_both_dimensions =' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'configure.is_maximized(),' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'configure.is_fullscreen(),' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'configure.is_tiled(),' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'configure.new_size,' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'tiled_zero_by_zero_configure_leaves_both_dimensions_to_client' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'tiled_explicit_configure_keeps_both_dimensions_compositor_controlled' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'maximized_or_fullscreen_zero_by_zero_configure_remains_compositor_controlled' \
                        src/platform_impl/linux/wayland/window/state.rs
                      grep -Fq 'tiled_mixed_dimension_configure_remains_compositor_controlled' \
                        src/platform_impl/linux/wayland/window/state.rs
                    '';
                  })
                else
                  checkout;

              overrideVendorGitCheckout =
                packages: checkout:
                let
                  isIcedFerrexPackage =
                    package:
                    nixpkgs.lib.hasPrefix
                      "git+https://github.com/Lowband21/iced-ferrex.git"
                      (package.source or "");
                  isIcedFerrexCheckout =
                    nixpkgs.lib.any isIcedFerrexPackage packages;
                in
                if isIcedFerrexCheckout then
                  assert nixpkgs.lib.assertMsg
                    (nixpkgs.lib.all
                      (package: (package.source or "") == icedFerrexCompositorSource)
                      packages)
                    "Ferrex's Iced custom-compositor patch base no longer matches Cargo.lock";
                  checkout.overrideAttrs (old: {
                    patches = (old.patches or [ ]) ++ [ icedFerrexCompositorPatch ]
                      ++ nixpkgs.lib.optionals pkgsPlayer.stdenv.hostPlatform.isDarwin (
                        assert nixpkgs.lib.assertMsg
                          (builtins.hashFile "sha256" icedMacFullscreenPatch == icedMacFullscreenPatchSha256)
                          "Ferrex's Iced macOS fullscreen patch hash drifted";
                        assert nixpkgs.lib.assertMsg
                          (builtins.hashFile "sha256" icedMacImageQueuePatch == icedMacImageQueuePatchSha256)
                          "Ferrex's Iced macOS image queue patch hash drifted";
                        [ icedMacFullscreenPatch icedMacImageQueuePatch ]
                      );
                    postPatch = (old.postPatch or "") + ''
                      grep -Fq 'pub fn run_with_compositor<' winit/src/lib.rs
                      grep -Fq 'Compositor constructor must only run once' winit/src/lib.rs
                      grep -Fq 'request_inner_size(requested_size)' winit/src/lib.rs
                      grep -Fq 'fn resize_viewport(' winit/src/window/state.rs
                    '';
                  })
                else
                  pinnedGitCheckout packages checkout;
            } // nixpkgs.lib.optionalAttrs pkgsPlayer.stdenv.hostPlatform.isDarwin {
              cargoLockParsed = darwinRegistry.otherSources;
            });

          # Take the same iced and winit patches as Windows dev builds (nix/windows/iced.nix).
          windowsPlayerCargoVendorDir = craneLibPlayer.vendorCargoDeps {
            inherit src;
            overrideVendorCargoPackage =
              package: checkout:
              if package.name == "winit" then
                assert nixpkgs.lib.assertMsg
                  (package.version == winitVersion && (package.source or "") == winitCratesIoSource)
                  "Ferrex's winit Windows cursor patch base no longer matches Cargo.lock";
                checkout.overrideAttrs (old: {
                  patches = (old.patches or [ ]) ++ [ winitWindowsCursorPatch ];
                })
              else
                checkout;
            overrideVendorGitCheckout =
              packages: checkout:
              if nixpkgs.lib.any
                (package: nixpkgs.lib.hasPrefix
                  "git+https://github.com/Lowband21/iced-ferrex.git" (package.source or ""))
                packages
              then
                assert nixpkgs.lib.assertMsg
                  (nixpkgs.lib.all
                    (package: (package.source or "") == icedFerrexCompositorSource)
                    packages)
                  "Ferrex's Iced custom-compositor patch base no longer matches Cargo.lock";
                checkout.overrideAttrs (old: {
                  patches = (old.patches or [ ]) ++ [ icedFerrexCompositorPatch icedMacImageQueuePatch ];
                  postPatch = (old.postPatch or "") + ''
                    grep -Fq 'pub fn run_with_compositor<' winit/src/lib.rs
                    grep -Fq 'pub fn with_image_submit(' wgpu/src/engine.rs
                  '';
                })
              else
                pinnedGitCheckout packages checkout;
          };

          cargoCommonArgs = {
            inherit src;
            strictDeps = true;
            pname = "ferrex-workspace";
            version = workspaceVersion;
            cargoVendorDir = stableCargoVendorDir;
            SQLX_OFFLINE = "true";
          };
          commonArgs = cargoCommonArgs // {
            nativeBuildInputs = [ pkgs.pkg-config pkgs.llvmPackages.clang ];
            buildInputs = [ libclang pkgs.openssl ffmpegLibrary.dev ];
            LIBCLANG_PATH = "${libclang.lib}/lib";
          };
          # The player needs no server-side FFmpeg headers or bindgen toolchain.
          playerCommonArgs = cargoCommonArgs // {
            nativeBuildInputs = [ pkgsPlayer.pkg-config ];
            buildInputs = playerCheckInputs pkgsPlayer;
            FERREX_MPV_X11 = "disabled";
          };
          vulkanPlayerCommonArgs = playerCommonArgs // {
            cargoVendorDir = vulkanPlayerCargoVendorDir;
            buildInputs = vulkanPlayerMediaBuildInputs;
          };

          serverCargoArtifacts = craneLib.buildDepsOnly (commonArgs // {
            pname = "ferrex-server-deps";
            CARGO_PROFILE = "release-server";
            cargoExtraArgs = "-p ferrex-server";
          });

          ctlCargoArtifacts = craneLib.buildDepsOnly (commonArgs // {
            pname = "ferrexctl-deps";
            cargoExtraArgs = "-p ferrexctl";
          });

          directoryCargoArtifacts = craneLib.buildDepsOnly (commonArgs // {
            pname = "ferrex-connect-directory-deps";
            cargoExtraArgs = "--locked -p ferrex-connect-directory";
          });

          # Check the renderer-independent desktop graph without linking libmpv
          # or producing a second player binary.
          playerCheckArgs = playerCommonArgs // {
            CARGO_PROFILE = "dev";
            CARGO_PROFILE_DEV_DEBUG = "0";
            buildPhaseCargoCommand = "cargoWithProfile check --locked -p ferrex-player --bins";
            doCheck = false;
          };
          ferrexPlayerDefaultCheck = craneLibPlayer.mkCargoDerivation (playerCheckArgs // {
            pname = "ferrex-player-default-check";
            cargoArtifacts = craneLibPlayer.buildDepsOnly (playerCheckArgs // {
              pname = "ferrex-player-check";
            });
            doInstallCargoArtifacts = false;
          });

          vulkanPlayerCargoArtifacts = craneLibPlayer.buildDepsOnly (vulkanPlayerCommonArgs // {
            pname = "ferrex-player-vulkan-composited-deps";
            doCheck = false;
            cargoExtraArgs = "--locked -p ferrex-player --features mpv-vulkan-composited";
          });

          ferrexPlayerVulkanBin = craneLibPlayer.buildPackage (vulkanPlayerCommonArgs // {
            cargoArtifacts = vulkanPlayerCargoArtifacts;
            pname = "ferrex-player-vulkan-composited";
            cargoExtraArgs = "--locked -p ferrex-player --features mpv-vulkan-composited";
            doCheck = false;

            nativeBuildInputs = vulkanPlayerCommonArgs.nativeBuildInputs ++ (with pkgsPlayer; [
              makeWrapper
            ]);
          });

          # Explicit diagnostic outputs: ordinary packages do not compile the
          # private command driver or runtime evidence capture.
          ferrexPlayerDiagnosticsBin = craneLibPlayer.buildPackage (vulkanPlayerCommonArgs // {
            cargoArtifacts = vulkanPlayerCargoArtifacts;
            pname = "ferrex-player-discovery-diagnostics";
            cargoExtraArgs = "--locked -p ferrex-player --features mpv-vulkan-composited,discovery-diagnostics";
            doCheck = false;
            nativeBuildInputs = vulkanPlayerCommonArgs.nativeBuildInputs ++ [ pkgsPlayer.makeWrapper ];
          });

          # Iced's test renderer requires debug assertions. Cache one dev
          # dependency build for the desktop suites, as on macOS.
          vulkanTestArgs = vulkanPlayerCommonArgs // {
            CARGO_PROFILE = "dev";
            CARGO_PROFILE_DEV_DEBUG = "0";
          };
          vulkanTestArtifacts = craneLibPlayer.buildDepsOnly (vulkanTestArgs // {
            pname = "ferrex-player-vulkan-test";
            doCheck = false;
            buildPhaseCargoCommand = ''
              cargoWithProfile test --locked --no-run --features mpv-vulkan-composited \
                -p ferrex-player-app -p ferrex-player-ui -p ferrex-player-playback -p ferrex-player-mpv
            '';
          });
          vulkanTestCommonArgs = vulkanTestArgs // {
            cargoArtifacts = vulkanTestArtifacts;
            # Compile-time and runtime fixtures stay out of the player
            # binary and the renderer-independent check.
            postPatch = ''
              ${nixpkgs.lib.concatMapStringsSep "\n" (file:
                "install -Dm644 ${./. + "/${file}"} ${file}") [
                "design/assets/curated-cinema-001/annihilation/poster.jpg"
                "design/assets/curated-cinema-001/arrival/poster.jpg"
                "design/assets/curated-cinema-001/blade-runner-2049/poster.jpg"
                "design/assets/curated-cinema-001/stalker/poster.jpg"
                "crates/ferrex-api-types/fixtures/broadcast/series.json"
                "crates/ferrex-client-core/fixtures/catalog_directory/permitted.json"
                "crates/ferrex-client-core/fixtures/catalog_page/music.json"
                "crates/ferrex-server/tests/fixtures/channels/command-errors.json"
                "crates/ferrex-server/tests/fixtures/channels/finite-current.json"
                "crates/ferrex-server/tests/fixtures/channels/personal-needs-attention.json"
                "fixtures/remote/server-v1.json"
              ]}
              install -Dm644 -t fixtures/presentation/play-intent ${./fixtures/presentation/play-intent}/*.json
            '';
          };
          ferrexPlayerVulkanTests = craneLibPlayer.cargoTest (vulkanTestCommonArgs // {
            pname = "ferrex-player-vulkan-composited-tests";
            cargoExtraArgs = "--locked";
            cargoTestExtraArgs = "-p ferrex-player-mpv -p ferrex-player-playback -p ferrex-player-app --features ferrex-player-mpv/linked,ferrex-player-mpv/vulkan-render,ferrex-player-playback/mpv-vulkan-composited,ferrex-player-app/mpv-vulkan-composited";
          });

          # Keep HDR contract coverage independent of unrelated app previews
          # that require an external, untracked artwork cache at runtime.
          ferrexPlayerHdrTests = craneLibPlayer.mkCargoDerivation (vulkanTestCommonArgs // {
            pname = "ferrex-player-hdr-tests";
            buildPhaseCargoCommand = "";
            doCheck = true;
            doInstallCargoArtifacts = false;
            checkPhaseCargoCommand = ''
              cargoWithProfile test --locked \
                -p ferrex-player-mpv \
                --features ferrex-player-mpv/linked,ferrex-player-mpv/vulkan-render
              cargoWithProfile test --locked -p ferrex-player-playback \
                --features ferrex-player-playback/mpv-vulkan-composited --lib -- \
                vulkan_compositor:: mpv_adapter:: contract::channel:: messages::subscriptions::
              cargoWithProfile test --locked -p ferrex-player-app \
                --features ferrex-player-app/mpv-vulkan-composited --lib -- \
                app::gpu_host::tests:: app::wayland_color::tests:: app::hdr_smoke_readback::tests:: \
                app::smoke_harness::tests:: app::quit::tests:: update::quit_tests::
            '';
          });

          # Both desktop UI suites exercise a native renderer in the sandbox.
          headlessPlayerCheck = ''
            isolated=$(mktemp -d)
            export XDG_CONFIG_HOME="$isolated/config"
            export XDG_DATA_HOME="$isolated/data"
            export XDG_CACHE_HOME="$isolated/cache"
            export XDG_STATE_HOME="$isolated/state"
            export XDG_RUNTIME_DIR="$isolated/runtime"
            mkdir -m 700 -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$XDG_RUNTIME_DIR"
            unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
            # The sandbox has no physical GPU; keep real WGPU rendering via lavapipe.
            export RUST_MIN_STACK=33554432
            export ICED_TEST_BACKEND=wgpu
            export WGPU_BACKEND=vulkan
            export VK_DRIVER_FILES="$(echo ${pkgsPlayer.mesa}/share/vulkan/icd.d/lvp_icd.*.json)"
            test -f "$VK_DRIVER_FILES"
            export LD_LIBRARY_PATH="${pkgsPlayer.lib.makeLibraryPath [ pkgsPlayer.vulkan-loader ]}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
          '';

          # UI/API regressions must see the same patched Iced vendor and native
          # media closure as the artifact. An ordinary dev shell is insufficient.
          ferrexPlayerVulkanUiTests = craneLibPlayer.cargoTest (vulkanTestCommonArgs // {
            pname = "ferrex-player-vulkan-composited-ui-tests";
            preCheck = headlessPlayerCheck;
            RUST_TEST_THREADS = "4";
            cargoExtraArgs = "--locked";
            cargoTestExtraArgs = "-p ferrex-player-api -p ferrex-player-ui --features ferrex-player-ui/mpv-vulkan-composited --lib";
          });

          # This integration test is deliberately separate from the --lib gate.
          # It drives setup HTTP failures and actual Iced recovery controls.
          ferrexPlayerSetupRecoveryTests = craneLibPlayer.cargoTest (vulkanTestCommonArgs // {
            pname = "ferrex-setup-recovery-tests";
            cargoExtraArgs = "--locked";
            cargoTestExtraArgs = "-p ferrex-player-ui --features ferrex-player-ui/mpv-vulkan-composited --test setup_submission_tests -- --test-threads=1";
            preCheck = headlessPlayerCheck;
          });

          ferrexServerBin = craneLib.buildPackage (commonArgs // {
            cargoArtifacts = serverCargoArtifacts;
            pname = "ferrex-server";
            CARGO_PROFILE = "release-server";
            cargoExtraArgs = "-p ferrex-server";
            doCheck = false;
          });

          ferrexServerDiagnosticsBin = craneLib.buildPackage (commonArgs // {
            cargoArtifacts = serverCargoArtifacts;
            pname = "ferrex-server-discovery-diagnostics";
            CARGO_PROFILE = "release-server";
            cargoExtraArgs = "--locked -p ferrex-server --features discovery-diagnostics";
            doCheck = false;
          });

          # What the server converts films with; `ferrexctl hardware` tries the same.
          ferrexFfmpeg = pkgs.callPackage ./nix/ffmpeg.nix { };

          # The server's console for browsers.
          ferrexWeb = import ./nix/web.nix {
            inherit pkgs craneLib;
            cargoArgs = cargoCommonArgs;
          };

          # For a server that was not given the address of a database. A new major version
          # cannot read the data of an older one, so it never changes by itself. Its programs
          # look for `share` and `lib` beside the folder that they are called in. The library
          # that is copied lends a name to users that have none, which `initdb` insists on.
          ferrexPostgres = pkgs.runCommand "ferrex-postgres" { } ''
            mkdir -p $out/bin $out/lib
            ln -s ${pkgs.postgresql_17}/share $out/
            ln -s ${pkgs.postgresql_17}/bin/* $out/bin/
            ln -s ${pkgs.postgresql_17}/lib/* $out/lib/
            cp ${pkgs.nss_wrapper}/lib/libnss_wrapper.so $out/lib/
          '';

          # The server binary carries no revision, so it is identical across landings that do not
          # change its sources; this wrapper adds the release identity /health reports.
          releaseWrapped = bin: name:
            pkgs.runCommand "${name}-${releaseVersion}" {
              nativeBuildInputs = [ pkgs.makeWrapper ];
              meta.mainProgram = "ferrex-server";
            } ''
              mkdir -p "$out/bin"
              makeWrapper "${bin}/bin/ferrex-server" "$out/bin/ferrex-server" \
                --prefix PATH : ${ferrexFfmpeg}/bin \
                --set-default FERREX_WEB_DIR ${ferrexWeb} \
                --set-default FERREX_POSTGRES_BIN ${ferrexPostgres}/bin \
                --set FERREX_VERSION ${nixpkgs.lib.escapeShellArg releaseVersion} \
                --set FERREX_BUILD_REVISION ${nixpkgs.lib.escapeShellArg releaseRevision}
            '';

          ferrexCtlBin = craneLib.buildPackage (commonArgs // {
            cargoArtifacts = ctlCargoArtifacts;
            pname = "ferrexctl";
            cargoExtraArgs = "-p ferrexctl";
            doCheck = false;
          });
          ferrexConnectDirectoryBin = craneLib.buildPackage (commonArgs // {
            cargoArtifacts = directoryCargoArtifacts;
            pname = "ferrex-connect-directory";
            cargoExtraArgs = "--locked -p ferrex-connect-directory";
            doCheck = false;
          });
          # The desktop and portable builds share the same render API, Iced
          # compositor seam and LGPL dependency profile. WSI is MoltenVK.
          darwinVulkanMpv = vulkanMpv;
          darwinIcd = "${pkgsPlayer.moltenvk}/share/vulkan/icd.d/MoltenVK_icd.json";
          darwinVulkanProbe = craneLibPlayer.mkCargoDerivation {
            inherit src;
            pname = "ferrex-moltenvk-probe";
            version = workspaceVersion;
            strictDeps = true;
            cargoArtifacts = null;
            cargoVendorDir = stableCargoVendorDir;
            nativeBuildInputs = [ pkgsPlayer.pkg-config pkgsPlayer.makeWrapper ];
            buildInputs = [ darwinVulkanMpv darwinVulkanMpv.dev pkgsPlayer.vulkan-loader ];
            doInstallCargoArtifacts = false;
            CARGO_PROFILE = "dev";
            CARGO_PROFILE_DEV_DEBUG = "0";
            buildPhaseCargoCommand = ''
              dir=spikes/mpv-vulkan-render/moltenvk-probe
              mkdir -p "$dir"
              cp ${./spikes/mpv-vulkan-render/moltenvk-probe/Cargo.toml} "$dir/Cargo.toml"
              cp -R ${./spikes/mpv-vulkan-render/moltenvk-probe/src} "$dir/src"
              cp Cargo.lock "$dir"
              cargoWithProfile build --offline --manifest-path "$dir/Cargo.toml" --target-dir target
            '';
            installPhaseCommand = ''
              install -Dm755 target/debug/ferrex-moltenvk-probe "$out/bin/ferrex-moltenvk-probe"
              wrapProgram "$out/bin/ferrex-moltenvk-probe" \
                --set VK_DRIVER_FILES "${darwinIcd}" \
                --prefix DYLD_FALLBACK_LIBRARY_PATH : "${pkgsPlayer.vulkan-loader}/lib"
            '';
          };
          darwinVulkanProbeCheck = pkgsPlayer.runCommand "ferrex-moltenvk-import" { } ''
            mkdir -p "$out"
            export HOME="$TMPDIR"
            set -o pipefail
            ${pkgsPlayer.coreutils}/bin/timeout 90 ${darwinVulkanProbe}/bin/ferrex-moltenvk-probe \
              | tee "$out/capabilities"
          '';
          darwinPlayerArgs = {
            inherit src;
            strictDeps = true;
            pname = "ferrex-player-vulkan-composited";
            version = workspaceVersion;
            cargoVendorDir = vulkanPlayerCargoVendorDir;
            passAsFile = [ "crateManifest" ];
            crateManifest = darwinRegistry.manifest;
            preConfigure = ''
              registry="$NIX_BUILD_TOP/ferrex-crates"
              ${unpackRegistry}
              mkdir -p .cargo
              cat >>.cargo/config.toml <<EOF

              [source.crates-io]
              replace-with = "ferrex-crates"

              [source.ferrex-crates]
              directory = "$registry"
              EOF
            '';
            cargoExtraArgs = "--locked -p ferrex-player --features mpv-vulkan-composited";
            nativeBuildInputs = [
              pkgsPlayer.pkg-config
              pkgsPlayer.llvmPackages.clang
            ];
            buildInputs = [
              libclangPlayer
              pkgsPlayer.openssl
              darwinVulkanMpv
              darwinVulkanMpv.dev
              pkgsPlayer.vulkan-loader
            ];
            SQLX_OFFLINE = "true";
            LIBCLANG_PATH = "${libclangPlayer.lib}/lib";
          };
          # Assemble the dependency workspace on the builder too. The stub
          # files are plain Nix inputs. Convert the manifests there with
          # the Nixpkgs converter in one build, without a transfer per crate.
          darwinDummySrc = (craneLibPlayer.mkDummySrc.override {
            pkgsBuildBuild = pkgsPlayer.pkgsBuildBuild // { writeText = builtins.toFile; };
            writeTOML = _: table: builtins.toFile "Cargo.json" (builtins.toJSON table);
          }) {
            inherit src;
            cargoLock = ./Cargo.lock;
            extraDummyScript = ''
              while IFS= read -r -d "" manifest; do
                ${pkgsPlayer.remarshal}/bin/remarshal -if json -of toml -i "$manifest" -o "$manifest.toml"
                mv "$manifest.toml" "$manifest"
              done < <(find "$out" -type f -name Cargo.toml -print0)
            '';
          };
          darwinDepsOnly = args: craneLibPlayer.buildDepsOnly (
            (builtins.removeAttrs args [ "src" ]) // { dummySrc = darwinDummySrc; }
          );
          darwinPlayerCargoArtifacts = darwinDepsOnly (darwinPlayerArgs // {
            pname = "ferrex-player-vulkan-composited-deps";
            doCheck = false;
          });
          darwinPlayerBin = craneLibPlayer.buildPackage (darwinPlayerArgs // {
            cargoArtifacts = darwinPlayerCargoArtifacts;
            doCheck = false;
          });
          # Keep debug assertions for Iced's null test renderer. Share the
          # native closure and patched Cargo sources with the release build.
          darwinPlaybackTestArgs = "-p ferrex-player-mpv -p ferrex-player-playback --features ferrex-player-mpv/linked,ferrex-player-mpv/vulkan-render,ferrex-player-playback/mpv-vulkan-composited";
          darwinAppTestArgs = "-p ferrex-player-app --features ferrex-player-app/mpv-vulkan-composited";
          darwinTestArgs = darwinPlayerArgs // {
            CARGO_PROFILE = "dev";
            CARGO_PROFILE_DEV_DEBUG = "0";
            cargoExtraArgs = "--locked ${darwinPlaybackTestArgs} ${darwinAppTestArgs}";
          };
          darwinTestArtifacts = darwinDepsOnly (darwinTestArgs // {
            pname = "ferrex-player-vulkan-test-deps";
          });
          darwinPlayerTests = suffix: checks: craneLibPlayer.mkCargoDerivation (darwinTestArgs // {
            # The FP16 overlay test reads back Iced and video pixels on the
            # same Vulkan backend as the app, without a window session.
            VK_DRIVER_FILES = darwinIcd;
            DYLD_FALLBACK_LIBRARY_PATH = "${pkgsPlayer.vulkan-loader}/lib";
            RUST_MIN_STACK = "33554432";
            RUST_TEST_THREADS = "4";
            # The app test binary includes this reviewed image at compile time.
            postPatch = ''
              mkdir -p design/assets/curated-cinema-001/stalker
              cp ${./design/assets/curated-cinema-001/stalker/poster.jpg} design/assets/curated-cinema-001/stalker/poster.jpg
            '';
            pname = "ferrex-player-${suffix}-tests";
            cargoArtifacts = darwinTestArtifacts;
            doInstallCargoArtifacts = false;
            doCheck = true;
            buildPhaseCargoCommand = "";
            checkPhaseCargoCommand = ''
              export HOME="$TMPDIR"
              ${checks}
            '';
          });
          # CFBundleShortVersionString must be numeric: the queue's version, else the numeric
          # part of the workspace's.
          darwinBundleVersion =
            let
              numeric = version: builtins.match "([0-9]+(\\.[0-9]+)*).*" version;
            in
            if numeric releaseVersion != null then builtins.head (numeric releaseVersion)
            else if numeric workspaceVersion != null then builtins.head (numeric workspaceVersion)
            else "0.0.0";
          # Both bundle inputs are plain release metadata. Give the Darwin
          # builder their content-addressed sources so a rebuild never needs
          # to import a cached writeText output from the publishing host.
          darwinInfoPlist = builtins.toFile "Info.plist" ''
            <?xml version="1.0" encoding="UTF-8"?>
            <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
            <plist version="1.0">
            <dict>
              <key>CFBundleDevelopmentRegion</key><string>en</string>
              <key>CFBundleDisplayName</key><string>Ferrex Player</string>
              <key>CFBundleExecutable</key><string>ferrex-player</string>
              <key>CFBundleIconFile</key><string>ferrex-player</string>
              <key>CFBundleIdentifier</key><string>io.github.lowband21.FerrexPlayer</string>
              <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
              <key>CFBundleName</key><string>Ferrex Player</string>
              <key>CFBundlePackageType</key><string>APPL</string>
              <key>CFBundleShortVersionString</key><string>${darwinBundleVersion}</string>
              <key>CFBundleVersion</key><string>${darwinBundleVersion}</string>
              <key>LSApplicationCategoryType</key><string>public.app-category.entertainment</string>
              <key>LSMinimumSystemVersion</key><string>13.0</string>
              <key>NSHighResolutionCapable</key><true/>
              <key>NSPrincipalClass</key><string>NSApplication</string>
            </dict>
            </plist>
          '';
          # The application bundle and a `bin/ferrex-player` command share one binary wrapper,
          # which carries the plugin path and the release identity the queue assigned.
          darwinPlayer = pkgsPlayer.runCommand "ferrex-player-${workspaceVersion}" {
            nativeBuildInputs = [ pkgsPlayer.makeBinaryWrapper pkgsPlayer.python3 ];
            passthru = {
              bin = darwinPlayerBin;
              libmpv = darwinVulkanMpv;
            };
            meta = {
              mainProgram = "ferrex-player";
              platforms = nixpkgs.lib.platforms.darwin;
            };
          } ''
            contents="$out/Applications/Ferrex Player.app/Contents"
            mkdir -p "$contents/MacOS" "$contents/Resources" "$out/bin"
            # Run a copy inside the bundle: macOS takes the app's identity (Dock, menu bar,
            # icon) from the running executable's path, not from the wrapper's.
            cp "${darwinPlayerBin}/bin/ferrex-player" "$contents/MacOS/ferrex-player-bin"
            makeWrapper "$contents/MacOS/ferrex-player-bin" "$contents/MacOS/ferrex-player" \
              --set VK_DRIVER_FILES "${darwinIcd}" \
              --set DYLD_FALLBACK_LIBRARY_PATH "${pkgsPlayer.vulkan-loader}/lib" \
              --set FERREX_VERSION ${nixpkgs.lib.escapeShellArg releaseVersion} \
              --set FERREX_BUILD_REVISION ${nixpkgs.lib.escapeShellArg releaseRevision}
            cp ${darwinInfoPlist} "$contents/Info.plist"
            printf 'APPL????' > "$contents/PkgInfo"
            python3 ${./nix/darwin/png-icns.py} "$contents/Resources/ferrex-player.icns" \
              ic07=${./flatpak/icons/128x128/apps/io.github.lowband21.FerrexPlayer.png} \
              ic09=${./flatpak/icons/512x512/apps/io.github.lowband21.FerrexPlayer.png}
            ln -s "$contents/MacOS/ferrex-player" "$out/bin/ferrex-player"
          '';
          # Portable `Ferrex Player.app` for Macs without Nix: every library from /nix/store
          # is copied into the bundle and referenced relatively (nix/darwin/bundle-app.py),
          # and the result is ad-hoc signed. It is not notarized: Gatekeeper asks before the
          # first launch of a downloaded copy.
          darwinPortableLauncher = builtins.toFile "ferrex-player-launcher" ''
            #!/bin/sh
            contents="$(cd "$(dirname "$0")/.." && pwd)"
            export VK_DRIVER_FILES="$contents/Resources/vulkan/icd.d/MoltenVK_icd.json"
            export VK_ICD_FILENAMES="$VK_DRIVER_FILES"
            export DYLD_FALLBACK_LIBRARY_PATH="$contents/Frameworks"
            export FERREX_VERSION=${nixpkgs.lib.escapeShellArg releaseVersion}
            export FERREX_BUILD_REVISION=${nixpkgs.lib.escapeShellArg releaseRevision}
            exec "$contents/MacOS/ferrex-player-bin" "$@"
          '';
          darwinPortableZip = pkgsPlayer.runCommand "ferrex-player-macos-aarch64-${darwinBundleVersion}" {
            # runCommand has no C toolchain: otool and install_name_tool come from cctools, and
            # sigtool's codesign needs cctools' codesign_allocate (as nixpkgs' signing hook does).
            nativeBuildInputs = [ pkgsPlayer.python3 pkgsPlayer.cctools pkgsPlayer.darwin.sigtool pkgsPlayer.zip ];
            CODESIGN_ALLOCATE = "${pkgsPlayer.cctools}/bin/codesign_allocate";
            meta.platforms = nixpkgs.lib.platforms.darwin;
          } ''
            app="$TMPDIR/Ferrex Player.app"
            mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
            cp ${darwinInfoPlist} "$app/Contents/Info.plist"
            printf 'APPL????' > "$app/Contents/PkgInfo"
            install -m 0755 ${darwinPortableLauncher} "$app/Contents/MacOS/ferrex-player"
            python3 ${./nix/darwin/png-icns.py} "$app/Contents/Resources/ferrex-player.icns" \
              ic07=${./flatpak/icons/128x128/apps/io.github.lowband21.FerrexPlayer.png} \
              ic09=${./flatpak/icons/512x512/apps/io.github.lowband21.FerrexPlayer.png}
            python3 ${./nix/darwin/bundle-app.py} "$app" \
              --binary ${darwinPlayerBin}/bin/ferrex-player \
              --icd ${darwinIcd} \
              --loader ${pkgsPlayer.vulkan-loader}/lib/libvulkan.1.dylib \
              --mpv ${darwinVulkanMpv}/lib/libmpv.2.dylib \
              --system ${nixpkgs.lib.getLib pkgsPlayer.darwin.libiconv}/lib
            mkdir -p "$out"
            (cd "$TMPDIR" && zip -qry -X "$out/ferrex-player-macos-aarch64.zip" "Ferrex Player.app")
          '';
          # The Linux fixture generator carries its encoder and verifier.
          # Hand only its three content-addressed media files to the remote
          # Darwin builder. They have no Linux executable dependencies.
          darwinSmokeFixtures =
            let
              fixtures = self.packages.x86_64-linux.mpv-vulkan-hdr-fixtures;
              clip = kind:
                let name = fixtures.sustainedFileNames.${kind};
                in {
                  inherit name;
                  path = nixpkgs.legacyPackages.x86_64-linux.runCommand name {
                    outputHashMode = "flat";
                    outputHashAlgo = "sha256";
                    outputHash = fixtures.sustainedEncodedSha256.${kind};
                  } ''
                    cp "${fixtures}/${fixtures.fixtureDirectory}/${name}" "$out"
                  '';
                };
            in pkgsPlayer.linkFarm "ferrex-darwin-smoke-fixtures"
              (map clip [ "sdr" "pq" "hlg" ]);
          # Build only. Launch Services and WindowServer are available to the
          # interactive user's session, outside Nix's build sandbox.
          darwinSmoke = name: app: pkgsPlayer.writeShellScriptBin name ''
            exec ${pkgsPlayer.python3}/bin/python3 ${./nix/darwin/smoke.py} \
              --app "${app}" --fixtures ${darwinSmokeFixtures} \
              --settings ${./nix/prototypes/mpv-vulkan-render/vk_layer_settings.txt} \
              --layers ${pkgsPlayer.vulkan-validation-layers}/share/vulkan/explicit_layer.d "$@"
          '';
          darwinPlayerPackages = {
            ferrex-player-macos-smoke = darwinSmoke "ferrex-player-macos-smoke"
              "${darwinPlayer}/Applications/Ferrex Player.app";
            ferrex-player-macos-zip-smoke = darwinSmoke "ferrex-player-macos-zip-smoke"
              "${darwinPortableZip}/ferrex-player-macos-aarch64.zip";
            ferrex-player-macos-zip = darwinPortableZip;
            # Run all linked mpv and playback tests, including integration
            # tests. In the app exercise the desktop host and its full
            # lifecycle, independent of the library's artwork preview suite.
            ferrex-player-vulkan-composited-tests = darwinPlayerTests "vulkan-composited" ''
              cargoWithProfile test --locked --no-fail-fast ${darwinPlaybackTestArgs}
              cargoWithProfile test --locked ${darwinAppTestArgs} --lib -- \
                app::bootstrap:: app::composited:: app::gpu_host:: app::hdr_overlay:: \
                app::hdr_smoke_readback:: app::output_color:: app::appkit_color:: app::smoke_harness:: \
                app::quit:: update::quit_tests:: subscriptions::
            '';
            ferrex-player-hdr-tests = darwinPlayerTests "hdr" ''
              cargoWithProfile test ${darwinTestArgs.cargoExtraArgs} --lib -- \
                gpu_host:: output_color:: appkit_color:: hdr_overlay:: hdr_smoke_readback:: smoke_harness:: \
                vulkan_compositor:: mpv_adapter:: render:: contract::channel:: \
                messages::subscriptions:: quit:: quit_tests::
            '';
            libmpv = darwinVulkanMpv;
            libmpv-vulkan-render = darwinVulkanMpv;
            ferrex-moltenvk-probe = darwinVulkanProbe;
            ferrex-moltenvk-import = darwinVulkanProbeCheck;
            ferrex-player-bin = darwinPlayerBin;
            ferrex-player = darwinPlayer;
            default = darwinPlayer;
          };
          ferrexServerTrials = pkgs.callPackage ./nix/trial {
            module = self.nixosModules.ferrex-server;
            server = self.packages.${system}.ferrex-server;
            serverAsking =
              address:
              releaseWrapped (ferrexServerBin.overrideAttrs (old: {
                postPatch = (old.postPatch or "") + ''
                  substituteInPlace \
                    crates/ferrex-core/src/infra/media/providers/tmdb_api_provider.rs \
                    --replace-fail 'TMDB_V3_BASE.into()' '"${address}".into()'
                '';
              })) "ferrex-server";
            ctl = self.packages.${system}.ferrexctl;
          };
          ferrexGuideTrials = pkgs.callPackage ./nix/trial/guides {
            inherit self;
            inputs = { inherit nixpkgs rust-overlay crane; };
          };
        in
        if pkgsPlayer.stdenv.hostPlatform.isDarwin then darwinPlayerPackages else
        {
          libmpv = vulkanMpv;
          mpv-vulkan-hdr-fixtures =
            pkgs.callPackage ./spikes/mpv-vulkan-render/hdr-fixtures.nix { };
          regular-wayland-acceptance =
            mpvVulkanRenderPrototype.regularWaylandAcceptanceRunner;
          regular-wayland-acceptance-contract =
            mpvVulkanRenderPrototype.regularWaylandAcceptanceCheck;

          ferrex-android-bindgen = import ./nix/android-bindgen.nix { inherit pkgs craneLib; };

          ferrex-player-bin = ferrexPlayerVulkanBin;
          ferrex-player-default-check = ferrexPlayerDefaultCheck;
          ferrex-player-vulkan-composited-bin = ferrexPlayerVulkanBin;
          ferrex-player-vulkan-composited-tests = ferrexPlayerVulkanTests;
          ferrex-player-hdr-tests = ferrexPlayerHdrTests;
          ferrex-player-vulkan-composited-ui-tests = ferrexPlayerVulkanUiTests;
          ferrex-player-setup-recovery-tests = ferrexPlayerSetupRecoveryTests;

          # The compatibility name and the default player share one build and wrapper.
          ferrex-player = self.packages.${system}.ferrex-player-vulkan-composited;
          ferrex-player-vulkan-composited =
            pkgsPlayer.runCommand "ferrex-player-vulkan-composited-${workspaceVersion}" {
              nativeBuildInputs = [ pkgsPlayer.makeWrapper ];
            } ''
              mkdir -p "$out/bin"
              makeWrapper \
                "${ferrexPlayerVulkanBin}/bin/ferrex-player" \
                "$out/bin/ferrex-player" \
                --run ${nixpkgs.lib.escapeShellArg vulkanPlayerRuntime.gpuEnvironment} \
                --prefix LD_LIBRARY_PATH : "${vulkanPlayerRuntime.gpuLibraryPath}" \
                --set FERREX_VERSION ${nixpkgs.lib.escapeShellArg releaseVersion} \
                --set FERREX_BUILD_REVISION ${nixpkgs.lib.escapeShellArg releaseRevision}
            '';

          ferrex-player-discovery-diagnostics =
            pkgsPlayer.runCommand "ferrex-player-discovery-diagnostics-${workspaceVersion}" {
              nativeBuildInputs = [ pkgsPlayer.makeWrapper ];
            } ''
              mkdir -p "$out/bin"
              makeWrapper \
                "${ferrexPlayerDiagnosticsBin}/bin/ferrex-player" \
                "$out/bin/ferrex-player" \
                --run ${nixpkgs.lib.escapeShellArg vulkanPlayerRuntime.gpuEnvironment} \
                --prefix LD_LIBRARY_PATH : "${vulkanPlayerRuntime.gpuLibraryPath}" \
                --set FERREX_VERSION ${nixpkgs.lib.escapeShellArg releaseVersion} \
                --set FERREX_BUILD_REVISION ${nixpkgs.lib.escapeShellArg releaseRevision}
            '';

          ferrex-server-discovery-diagnostics =
            releaseWrapped ferrexServerDiagnosticsBin "ferrex-server-discovery-diagnostics";
          ferrex-server = releaseWrapped ferrexServerBin "ferrex-server";
          ferrex-server-unwrapped = ferrexServerBin;
          ferrex-web = ferrexWeb;
          ferrex-web-trial = ferrexWeb.trial;
          # Households on NixOS: one loses its database, in another one several
          # things break at once, the third one is looked after in a browser,
          # and two more share films with each other. They need KVM.
          ferrex-server-trial = ferrexServerTrials.household;
          ferrex-server-faults = ferrexServerTrials.faults;
          ferrex-server-programs = ferrexServerTrials.programs;
          ferrex-server-browser = ferrexServerTrials.browser;
          ferrex-server-neighbours = ferrexServerTrials.neighbours;
          ferrexctl =
            pkgs.runCommand "ferrexctl-${workspaceVersion}" {
              nativeBuildInputs = [ pkgs.makeWrapper ];
              meta.mainProgram = "ferrexctl";
            } ''
              makeWrapper "${ferrexCtlBin}/bin/ferrexctl" "$out/bin/ferrexctl" \
                --prefix PATH : ${ferrexFfmpeg}/bin
            '';
          ferrex-ffmpeg = ferrexFfmpeg;
          ferrex-connect-directory = ferrexConnectDirectoryBin;
        }
        // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") {
          # The container for home servers: `./result | docker load`.
          ferrex-image = pkgs.callPackage ./nix/image.nix {
            server = self.packages.${system}.ferrex-server;
            ctl = self.packages.${system}.ferrexctl;
            ffmpeg = ferrexFfmpeg;
            version = releaseVersion;
            revision = releaseRevision;
          };
          # Somebody follows each guide of the installation. They need KVM.
          ferrex-guide-compose = ferrexGuideTrials.compose;
          ferrex-guide-nixos = ferrexGuideTrials.nixos;
          ferrex-guide-synology = ferrexGuideTrials.synology;
          ferrex-guide-truenas = ferrexGuideTrials.truenas;
          ferrex-guide-unraid = ferrexGuideTrials.unraid;

          # LG native release and project Homebrew Channel repository.
          ferrex-player-webos = (webosFor system).release {
            inherit crane src;
            cargoVendorDir = stableCargoVendorDir;
            version = releaseVersion;
            revision = releaseRevision;
          };

          # Windows release: ferrex-player-windows-x86_64.zip and its -setup.exe installer.
          ferrex-player-windows = (windowsFor system).release {
            inherit src;
            cargoVendorDir = windowsPlayerCargoVendorDir;
            version = releaseVersion;
            revision = releaseRevision;
          };
        }
      );

      checks = forAllSystems (system: {
        ferrex-player-default-check =
          self.packages.${system}.ferrex-player-default-check;
        ferrex-player-vulkan-composited-tests =
          self.packages.${system}.ferrex-player-vulkan-composited-tests;
        ferrex-player-hdr-tests =
          self.packages.${system}.ferrex-player-hdr-tests;
        ferrex-player-vulkan-composited-ui-tests =
          self.packages.${system}.ferrex-player-vulkan-composited-ui-tests;
        ferrex-player-setup-recovery-tests =
          self.packages.${system}.ferrex-player-setup-recovery-tests;
        regular-wayland-acceptance-contract =
          self.packages.${system}.regular-wayland-acceptance-contract;
      });

      apps = forAllSystems (
        system:
        let
          pkgs = self.packages.${system};
        in
        {
          ferrex-player = {
            type = "app";
            program = "${pkgs.ferrex-player}/bin/ferrex-player";
          };
          ferrex-server = {
            type = "app";
            program = "${pkgs.ferrex-server}/bin/ferrex-server";
          };
          ferrexctl = {
            type = "app";
            program = "${pkgs.ferrexctl}/bin/ferrexctl";
          };
          regular-wayland-acceptance = {
            type = "app";
            program = "${pkgs.regular-wayland-acceptance}/bin/ferrex-regular-wayland-acceptance";
          };
          default = self.apps.${system}.ferrex-player;
        }
      )
      # macOS: only the player; `nix run .#ferrex-player` on a Mac.
      // nixpkgs.lib.genAttrs darwinSystems (system: {
        ferrex-player = {
          type = "app";
          program = "${self.packages.${system}.ferrex-player}/bin/ferrex-player";
        };
        default = self.apps.${system}.ferrex-player;
      });

      nixosModules.ferrex-server = import ./nix/modules/ferrex-server.nix;
      nixosModules.ferrex-connect-directory = import ./nix/modules/ferrex-connect-directory.nix;

      overlays.default = final: prev: {
        ferrex-player = self.packages.${final.stdenv.hostPlatform.system}.ferrex-player;
        ferrex-server = self.packages.${final.stdenv.hostPlatform.system}.ferrex-server;
        ferrexctl = self.packages.${final.stdenv.hostPlatform.system}.ferrexctl;
        ferrex-connect-directory = self.packages.${final.stdenv.hostPlatform.system}.ferrex-connect-directory;
      };

      homeManagerModules.ferrex-player = import ./nix/modules/ferrex-player-hm.nix;

      devShells = forAllSystems (
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
            config.allowUnfree = true;
          };

          pkgsPlayer = import nixpkgs {
            inherit system;
            overlays = [
              self.overlays.mpv_0_41_0_lgpl
              rust-overlay.overlays.default
            ];
            config.allowUnfree = true;
          };

          # Stable 1.92 plus a pinned Cranelift nightly behind one `cargo`, with
          # optimised dependencies and mold; see nix/dev-toolchain.nix.
          rustToolchain = pkgs.callPackage ./nix/dev-toolchain.nix { };
          # Android targets for the shared presentation FFI (cargo-ndk builds and
          # the purity guard's `cargo check --target aarch64-linux-android`). The
          # ABI set matches decoder-ffmpeg and JNA so 32-bit devices keep working.
          androidRustTargets = [
            "aarch64-linux-android"
            "armv7-linux-androideabi"
            "i686-linux-android"
            "x86_64-linux-android"
          ];
          rustToolchainPlayer = pkgsPlayer.callPackage ./nix/dev-toolchain.nix {
            # The server console in the browser is WebAssembly.
            targets = androidRustTargets ++ [ "wasm32-unknown-unknown" ];
          };

          ffmpegPkg = if pkgs ? ffmpeg-full then pkgs.ffmpeg-full else pkgs.ffmpeg;
          ffmpegPkgPlayer =
            pkgsPlayer.ffmpeg_8-full;
          libclang = pkgs.llvmPackages.libclang;
          libclangPlayer = pkgsPlayer.llvmPackages.libclang;
          postgresqlWithPgUuidv7 = pkgs.postgresql.withPackages (ps: [ ps.pg_uuidv7 ]);
          postgresqlWithPgUuidv7Player = pkgsPlayer.postgresql.withPackages (ps: [ ps.pg_uuidv7 ]);
          # A server from `cargo run` brings its own database, as the packages do. These programs
          # are ordinary ones without an extension, so its tests need no more than people have.
          ownPostgres = ''
            export FERREX_POSTGRES_BIN="${pkgs.postgresql_17}/bin"
          '';
          playerMpv = (import ./nix/prototypes/mpv-vulkan-render {
            inherit pkgs pkgsPlayer;
          }).mpv;
          playerRuntime = makePlayerRuntimeEnv { pkgs = pkgsPlayer; mpv = playerMpv; };
          playerShellBuildInputs = [
            libclangPlayer
            ffmpegPkgPlayer.dev
          ] ++ playerMediaInputs { pkgs = pkgsPlayer; mpv = playerMpv; };

          serverShell = pkgs.mkShell {
            nativeBuildInputs = with pkgs; [
              rustToolchain
              pkg-config
              llvmPackages.clang
              # Host linker for dev builds (nix/dev-toolchain.nix). The nixpkgs
              # package is wrapped, so it keeps the Nix rpaths and dynamic linker.
              mold
              just
              # Node includes Corepack; docs/package.json pins the pnpm version.
              nodejs_24
              jq
              python3
              gh
              curl
              git
              wl-clipboard
              postgresqlWithPgUuidv7
              sqlx-cli
              flatpak
              flatpak-builder
              appstream
              prek
              uv
              shfmt
              shellcheck
              hadolint
            ];

            buildInputs = [
              libclang
              ffmpegPkg.dev
            ];

            shellHook = ''
              export CARGO_TARGET_DIR="$PWD/target-nix"
              export LIBCLANG_PATH="${libclang.lib}/lib"

              # Helps crates like ffmpeg-sys-next when building outside Nix's build sandbox.
              export PKG_CONFIG_PATH="${ffmpegPkg.dev}/lib/pkgconfig:${ffmpegPkg.dev}/share/pkgconfig:''${PKG_CONFIG_PATH:-}"

              ${ownPostgres}
            '';
          };

          playerShell = pkgsPlayer.mkShell {
            nativeBuildInputs = with pkgsPlayer; [
              rustToolchainPlayer
              cargo-ndk
              patch
              pkg-config
              llvmPackages.clang
              mold
              # The server console for browsers (nix/web.nix).
              wasm-bindgen-cli_0_2_117
              binaryen
              brotli
              just
              # Node includes Corepack; docs/package.json pins the pnpm version.
              nodejs_24
              jq
              python3
              gh
              curl
              git
              wl-clipboard
              postgresqlWithPgUuidv7Player
              sqlx-cli
              flatpak
              flatpak-builder
              appstream
              libva-utils
              vulkan-tools
              mesa-demos
              prek
              uv
              shfmt
              shellcheck
              hadolint
            ];

            buildInputs = playerShellBuildInputs;

            shellHook = ''
              export CARGO_TARGET_DIR="$PWD/target-nix"
              export LIBCLANG_PATH="${libclangPlayer.lib}/lib"
              export FERREX_MPV_X11="disabled"

              # Legion starts Gradle directly. Make the pinned launcher
              # available in the build slot before the gate tries a download.
              if [[ "''${USER:-}" == ferrex-dev && -f mobile/android/gradle/test-cache/prepare.py ]]; then
                python3 mobile/android/gradle/test-cache/prepare.py --seed-gate
              fi

              # Helps native media bindings when building outside Nix's build sandbox.
              export PKG_CONFIG_PATH="${playerMpv.dev}/lib/pkgconfig:${ffmpegPkgPlayer.dev}/lib/pkgconfig:${ffmpegPkgPlayer.dev}/share/pkgconfig:''${PKG_CONFIG_PATH:-}"

              export LD_LIBRARY_PATH="${playerRuntime.gpuLibraryPath}:''${LD_LIBRARY_PATH:-}"

              ${playerRuntime.gpuEnvironment}

              ${ownPostgres}

              echo "libmpv: $(pkg-config --modversion mpv)"
            '';
          };
        in
        {
          default = playerShell;
          ferrex-player = playerShell;
          # Supplemental Linux Swift ABI/fixture execution. This is not an Apple SDK.
          # mkShell runs Swift/XCTest setup hooks; merely adding swift to PATH does not.
          swift-host = import ./nix/swift-host.nix { inherit system playerShell; };
          server = serverShell;
        }
        // pkgs.lib.optionalAttrs (system == "x86_64-linux") (windowsFor system).shells
        // pkgs.lib.optionalAttrs (system == "x86_64-linux") (webosFor system).shells
      );

      legacyPackages.x86_64-linux.windows = windowsFor "x86_64-linux";
      legacyPackages.x86_64-linux.webos = webosFor "x86_64-linux";
    };
}
