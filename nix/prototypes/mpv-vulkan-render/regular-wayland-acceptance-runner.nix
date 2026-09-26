{
  coreutils,
  findutils,
  gawk,
  gnugrep,
  gnused,
  hyprland,
  jq,
  lib,
  vulkan-validation-layers,
  wayland-utils,
  weston,
  writeShellApplication,
}:

let
  acceptanceScript =
    ../../../scripts/qa/regular-wayland-acceptance.sh;
  validationLayerDirectory =
    "${vulkan-validation-layers}/share/vulkan/explicit_layer.d";
  validationSettings = ./vk_layer_settings.txt;
  validationSettingsSha256 = builtins.hashFile "sha256" validationSettings;
  reviewedValidationApi = "1.4.341";
  minimumHyprlandVersion = "0.55.0";
  runner = writeShellApplication {
    name = "ferrex-regular-wayland-acceptance";
    runtimeInputs = [
      coreutils
      findutils
      gawk
      gnugrep
      gnused
      hyprland
      jq
      wayland-utils
      weston
    ];
    text = ''
      export FERREX_PINNED_HYPRCTL=${hyprland}/bin/hyprctl
      export FERREX_PINNED_HYPRLAND_VERSION=${hyprland.version}
      export FERREX_PINNED_HYPRLAND_MINIMUM_VERSION=${minimumHyprlandVersion}
      export FERREX_PINNED_WESTON=${weston}/bin/weston
      export FERREX_PINNED_WESTON_DEBUG=${weston}/bin/weston-debug
      export FERREX_PINNED_WESTON_VERSION=${weston.version}
      export FERREX_PINNED_WAYLAND_INFO=${wayland-utils}/bin/wayland-info
      export FERREX_PINNED_VALIDATION_ROOT=${vulkan-validation-layers}
      export FERREX_PINNED_VALIDATION_LAYER_DIR=${validationLayerDirectory}
      export FERREX_PINNED_VALIDATION_SETTINGS=${validationSettings}
      export FERREX_PINNED_VALIDATION_SETTINGS_SHA256=${validationSettingsSha256}
      export FERREX_PINNED_VALIDATION_REVIEWED_API=${reviewedValidationApi}
    '' + builtins.readFile acceptanceScript;
  };
in
runner.overrideAttrs (old: {
  passthru = (old.passthru or { }) // {
    inherit
      acceptanceScript
      minimumHyprlandVersion
      reviewedValidationApi
      validationSettings
      ;
    nestedUnsupportedCompositor = weston;
    namedSupportedCompositor = hyprland;
  };

  meta = (old.meta or { }) // {
    description =
      "Capability-gated regular Wayland HDR and SDR-fallback acceptance runner for Ferrex";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
})
