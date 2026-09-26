{
  fetchFromGitHub,
  fetchFromGitLab,
}:

let
  pins = {
    mpv = {
      # Current official master when the shared-renderer implementation began.
      upstream = "48e6c35c0e056d9e4ff04b98e012416697736d8a";
    };

    libplacebo = {
      api = 362;
      commit = "4c654e50a4eb63b16b6af3ffc480f910dd46b36a";
    };
  };
in
{
  inherit pins;

  # Exact official base for the ordered local upstream-candidate patch series.
  mpvUpstream = fetchFromGitHub {
    owner = "mpv-player";
    repo = "mpv";
    rev = pins.mpv.upstream;
    hash = "sha256-tpJO0s/DeKgzH13j2fs3HUlWI9qINqCbVnTGsEcAT/4=";
  };

  libplacebo = fetchFromGitLab {
    domain = "code.videolan.org";
    owner = "videolan";
    repo = "libplacebo";
    rev = pins.libplacebo.commit;
    hash = "sha256-qqFezc2qmFKH+Sd0h70DAjyvYut37K5HHjuKrHGOwsg=";
  };
}
