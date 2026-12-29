# The server console for browsers: `ferrex-web` as WebAssembly, in the folder
# that a server shows at its own address.
#
# The tool that finishes the module has to be of the same version as
# wasm-bindgen in Cargo.lock, which crates/ferrex-web/Cargo.toml pins.
{
  pkgs,
  craneLib,
  cargoArgs,
}:
let
  toolchain = pkgs.rust-bin.stable."1.92.0".minimal.override {
    targets = [ "wasm32-unknown-unknown" ];
  };
  crane = craneLib.overrideToolchain toolchain;
  args = cargoArgs // {
    pname = "ferrex-web";
    CARGO_BUILD_TARGET = "wasm32-unknown-unknown";
    CARGO_PROFILE = "release-web";
    cargoExtraArgs = "--locked -p ferrex-web";
    # A module runs in a browser. `trial` below does that.
    doCheck = false;
  };
  module = crane.buildPackage (
    args
    // {
      cargoArtifacts = crane.buildDepsOnly args;
      doNotPostBuildInstallCargoBinaries = true;
      installPhaseCommand = ''
        install -Dm644 -t "$out" target/wasm32-unknown-unknown/release-web/ferrex-web.wasm
      '';
    }
  );

  # The letters of European languages. Titles in others use what the reader's
  # own device has.
  font = pkgs.runCommand "inter-for-browsers" {
    nativeBuildInputs = [
      (pkgs.python3.withPackages (python: [ python.fonttools python.brotli ]))
    ];
  } ''
    pyftsubset ${pkgs.inter}/share/fonts/truetype/InterVariable.ttf \
      --unicodes=U+0000-024F,U+02B0-036F,U+0370-03FF,U+0400-04FF,U+1E00-1EFF,U+2000-206F,U+20A0-20CF,U+2100-214F,U+2190-21FF,U+2212 \
      --layout-features='*' --flavor=woff2 --output-file="$out"
  '';

  folder = pkgs.runCommand "ferrex-web" {
    nativeBuildInputs = with pkgs; [
      python3
      wasm-bindgen-cli_0_2_117
      binaryen
      brotli
    ];
  } ''
    python3 ${../crates/ferrex-web}/build.py ${module}/ferrex-web.wasm ${font} "$out"
  '';

  samples = craneLib.buildPackage (
    cargoArgs
    // {
      pname = "ferrex-console-samples";
      cargoArtifacts = null;
      CARGO_PROFILE = "dev";
      cargoExtraArgs = "--locked -p ferrex-console --features sample --example samples";
      doCheck = false;
      doNotPostBuildInstallCargoBinaries = true;
      installPhaseCommand = ''
        target/debug/examples/samples "$out"
      '';
    }
  );
in
folder.overrideAttrs (old: {
  passthru = (old.passthru or { }) // {
    # Opens every page in real browsers, large and small, with a household
    # that is not real. The pictures stay in the output.
    trial = pkgs.runCommand "ferrex-web-trial" {
      nativeBuildInputs = [
        (pkgs.python3.withPackages (python: [ python.playwright ]))
      ];
      PLAYWRIGHT_BROWSERS_PATH = pkgs.playwright-driver.browsers;
      # Nix hides the rules of the system, which say what "monospace" is. WebKit
      # would take a font whose lines have no height.
      FONTCONFIG_FILE = pkgs.makeFontsConf {
        fontDirectories = [ pkgs.dejavu_fonts ];
        includes = [ "${pkgs.fontconfig.out}/etc/fonts/conf.d" ];
      };
      # WebKit draws with OpenGL. Without a driver it opens no page, and says
      # nothing.
      __EGL_VENDOR_LIBRARY_DIRS = "${pkgs.mesa}/share/glvnd/egl_vendor.d";
    } ''
      export HOME=$(mktemp -d)
      timeout --verbose 180 python3 ${../crates/ferrex-server/lab}/trial.py
      # All three take less than ten minutes.
      timeout --verbose 1500 python3 ${../crates/ferrex-web}/trial.py \
        ${folder} ${samples} "$out"
    '';
  };
})
