# Somebody's laptop. Its command `visit` does on the console what they do.
{ pkgs, ... }:
{
  environment = {
    systemPackages = [
      (pkgs.writers.writePython3Bin "visit" {
        libraries = [ pkgs.python3Packages.playwright ];
      } ./visit.py)
    ];
    variables = {
      PLAYWRIGHT_BROWSERS_PATH = pkgs.playwright-driver.browsers;
      FONTCONFIG_FILE = pkgs.makeFontsConf {
        fontDirectories = [ pkgs.dejavu_fonts ];
      };
    };
  };
}
