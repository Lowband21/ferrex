# Ferrex's Windows test image (docs/windows-validation.md), built by the Nix daemon with KVM in
# two stages, each well within a check's hour:
#
#   installed  Windows 11 IoT Enterprise LTSC 2024 (evaluation) installed unattended from its ISO
#              and provisioned at its first sign-in (provision.ps1): the VirtIO display driver,
#              the Vulkan loader and Mesa's software Vulkan drivers, a quiet desktop and the job
#              agent (agent.ps1). About 20 to 30 minutes.
#   ready      the installed image booted exactly as every run boots it, saved while running once
#              the agent is ready on a quiet desktop, so a run restores it in seconds.
#
# Neither has a GPU or a network. The ISO comes from Microsoft's Evaluation Center, which asks
# for a registration before the download, so it is added to the store by hand (the message below).
{
  lib,
  stdenvNoCC,
  requireFile,
  runCommand,
  qemu_kvm,
  OVMF,
  virtio-win,
  xorriso,
  python3,
  toolchain,
  lavapipe,
}:
let
  isoName = "windows-11-iot-enterprise-ltsc-2024-eval-x64-en-us.iso";
  iso = requireFile {
    name = isoName;
    # 26100.1742.240906-0331.ge_release_svc_refresh_CLIENT_IOT_LTSC_EVAL_x64FRE_en-us.iso, the
    # September 2024 refresh the Evaluation Center offered on 2026-12-20. Microsoft's hash list for
    # it is reached only through the Evaluation Center's download flow; this is the downloaded file's.
    sha256 = "2cee70bd183df42b92a2e0da08cc2bb7a2a9ce3a3841955a012c0f77aeb3cb29";
    message = ''
      Ferrex's Windows test image needs the Windows 11 IoT Enterprise LTSC 2024 evaluation ISO,
      x64, English (United States), from Microsoft's Evaluation Center:

        https://www.microsoft.com/en-us/evalcenter/evaluate-windows-11-iot-enterprise-ltsc

      Add the downloaded file to the Nix store under this name:

        nix store add --mode flat --hash-algo sha256 --name ${isoName} PATH/TO/THE.iso
    '';
  };

  qemu = qemu_kvm;
  firmware = OVMF.fd;
  runner = ./vm.py;
  sys = "${lavapipe}/clang64";

  # The Vulkan loader and Mesa's software drivers, lavapipe (Vulkan on the CPU) and dozen (Vulkan
  # on Direct3D 12, so on WARP here), each with the DLLs it loads. The ICD manifests name their
  # library beside them.
  vulkan = runCommand "ferrex-windows-vulkan-runtime" { nativeBuildInputs = [ python3 ]; } ''
    python3 -I ${runner} bundle --out "$out/vulkan" --search ${sys}/bin \
      --objdump ${toolchain.llvm}/bin/llvm-objdump ${sys}/bin/vulkan-1.dll
    python3 -I ${runner} bundle --out "$out/mesa" --search ${sys}/bin \
      --objdump ${toolchain.llvm}/bin/llvm-objdump ${sys}/bin/vulkan_lvp.dll ${sys}/bin/vulkan_dzn.dll
    for icd in lvp dzn; do
      python3 -I - ${sys}/share/vulkan/icd.d/''${icd}_icd.x86_64.json "$out/mesa/''${icd}_icd.x86_64.json" vulkan_''${icd}.dll <<'PY'
    import json, sys
    manifest = json.load(open(sys.argv[1]))
    manifest["ICD"]["library_path"] = ".\\" + sys.argv[3]
    json.dump(manifest, open(sys.argv[2], "w"), indent=1)
    PY
    done
  '';

  provisionIso = runCommand "ferrex-windows-provision.iso" { nativeBuildInputs = [ xorriso ]; } ''
    mkdir -p disc/drivers/viogpudo
    cp ${./autounattend.xml} disc/autounattend.xml
    cp ${./provision.ps1} disc/ferrex-provision.ps1
    cp ${./agent.ps1} disc/agent.ps1
    cp ${virtio-win}/viogpudo/w11/amd64/* disc/drivers/viogpudo/
    cp -r ${vulkan}/vulkan ${vulkan}/mesa disc/
    xorriso -as mkisofs -quiet -V FERREXPROV -J -joliet-long -R -o "$out" disc
  '';

  stage =
    name: command:
    stdenvNoCC.mkDerivation {
      inherit name;
      requiredSystemFeatures = [ "kvm" ];
      nativeBuildInputs = [ python3 ];
      buildCommand = ''
        mkdir -p work
        python3 -I ${runner} ${command} --qemu ${qemu}/bin/qemu-system-x86_64 --qemu-img ${qemu}/bin/qemu-img \
          --code ${firmware}/FV/OVMF_CODE.fd --out "$out" --work "$PWD/work"
      '';
    };

  installed = stage "ferrex-windows-11-ltsc-installed" (lib.escapeShellArgs [
    "install"
    "--vars-template"
    "${firmware}/FV/OVMF_VARS.fd"
    "--windows-iso"
    "${iso}"
    "--provision-iso"
    "${provisionIso}"
    "--timeout"
    "3300"
  ]);

  ready = stage "ferrex-windows-11-ltsc-ready" (lib.escapeShellArgs [
    "snapshot"
    "--base"
    "${installed}"
    "--timeout"
    "1800"
  ]);
in
{
  inherit
    iso
    vulkan
    provisionIso
    installed
    ready
    qemu
    ;
  ovmfCode = "${firmware}/FV/OVMF_CODE.fd";
}
