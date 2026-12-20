# Uses the repository's locked nixpkgs and never installs an unmanaged SDK.
{ play ? false }:
let
  lock = builtins.fromJSON (builtins.readFile ../../../flake.lock);
  pin = lock.nodes.nixpkgs.locked;
  source = builtins.fetchTarball {
    url = "https://github.com/${pin.owner}/${pin.repo}/archive/${pin.rev}.tar.gz";
    sha256 = pin.narHash;
  };
  pkgs = import source {
    system = builtins.currentSystem;
    config = { allowUnfree = true; android_sdk.accept_license = true; };
  };
  sdk = (pkgs.androidenv.composeAndroidPackages {
    platformVersions = [ "35" ] ++ pkgs.lib.optional play "36";
    buildToolsVersions = [ "35.0.0" ];
    includeNDK = true;
    ndkVersions = [ "28.2.13676358" ];
    includeEmulator = false;
  }).androidsdk;
in pkgs.mkShell {
  packages = [ pkgs.jdk17 pkgs.python3 pkgs.gnumake pkgs.pkg-config pkgs.flatbuffers ]
    ++ pkgs.lib.optional play pkgs.bundletool;
  ANDROID_HOME = "${sdk}/libexec/android-sdk";
  ANDROID_NDK_HOME = "${sdk}/libexec/android-sdk/ndk/28.2.13676358";
  JAVA_HOME = "${pkgs.jdk17}";
}
