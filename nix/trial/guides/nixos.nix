# What the guide for NixOS needs from outside. A machine of somebody builds
# Ferrex from its source, which takes too long in here and needs the internet.
# So GitHub gives it the same tree with a server that is built already. The
# rest of its systems is made here too, by the same flake.
{
  lib,
  runCommand,
  self,
  inputs,
}:
let
  page = builtins.readFile "${self}/docs/src/content/docs/install/nixos.md";
  blocks = map (rest: lib.head (lib.splitString "```" rest)) (
    lib.tail (lib.splitString "```nix\n" page)
  );
  flake = lib.elemAt blocks 0;
  backups = lib.elemAt blocks 1;

  revisions = [
    "1111111111111111111111111111111111111111"
    "2222222222222222222222222222222222222222"
  ];

  # The server that the flake of Ferrex builds from this revision.
  server =
    revision:
    let
      outputs = (import "${self}/flake.nix").outputs (
        inputs // { self = outputs // { rev = revision; }; }
      );
    in
    outputs.packages.x86_64-linux.ferrex-server;

  # The same one, as the published tree has it. Without its context, or the
  # machine would want to build it nevertheless.
  ready =
    revision:
    builtins.toFile "ready.nix" ''
      pkgs: pkgs.writeShellScriptBin "ferrex-server" '''
        exec ${builtins.unsafeDiscardStringContext "${server revision}"}/bin/ferrex-server "$@"
      '''
    '';

  tree =
    revision:
    runCommand "ferrex-${revision}" { } ''
      cp -r ${self} $out
      chmod u+w $out $out/flake.nix
      cp ${ready revision} $out/ready.nix
      # Without ferrexctl, nobody checks the settings while a system is built.
      substituteInPlace $out/flake.nix \
        --replace-fail 'releaseWrapped ferrexServerBin "ferrex-server"' \
          'import ./ready.nix pkgs' \
        --replace-fail 'ferrexctl = self.packages.''${final.stdenv.hostPlatform.system}.ferrexctl;' ""
    '';

  # What GitHub gives out. Nix takes the time of a commit from the files.
  archive =
    name: revision: time: tree:
    runCommand "${revision}.tar.gz" { } ''
      tar --create --gzip --file=$out --directory=${tree} --sort=name \
        --owner=0 --group=0 --hard-dereference --mtime=@${toString time} \
        --transform='flags=r;s,^\.,${name}-${revision},' .
    '';

  # What the flake of the page makes out of this configuration.
  system =
    configuration: ferrex:
    let
      text = lib.replaceStrings [ "./configuration.nix" ] [ "${configuration}" ] flake;
      outputs = (import (builtins.toFile "flake.nix" text)).outputs {
        inherit (inputs) nixpkgs;
        inherit ferrex;
      };
    in
    "${outputs.nixosConfigurations.server.config.system.build.toplevel}";

  published = revision: {
    inherit (self) nixosModules;
    overlays.default = _: _: {
      ferrex-server =
        import (ready revision) inputs.nixpkgs.legacyPackages.x86_64-linux;
    };
  };

  withBackups = builtins.toFile "configuration.nix" (
    lib.removeSuffix "}\n" (builtins.readFile ./server.nix) + backups + "}\n"
  );

  # The real flake of Ferrex, which the machine cannot evaluate.
  real = system withBackups self;
in
{
  constants = {
    CONFIGURATION = "${./server.nix}";
    NIXPKGS = "${
      archive "nixpkgs" inputs.nixpkgs.rev inputs.nixpkgs.lastModified inputs.nixpkgs
    }";
    RELEASES = map (revision: "${archive "ferrex" revision 1 (tree revision)}") revisions;
    REAL = real;
  };

  # So that the machine has nothing left to build or to get.
  paths =
    map (input: "${input}") (lib.attrValues inputs)
    ++ map (revision: "${server revision}") revisions
    ++ [
      (system ./server.nix (published (lib.elemAt revisions 0)))
      (system withBackups (published (lib.elemAt revisions 1)))
      real
    ];
}
