# ferrex-settings

Every setting of a Ferrex server is defined once, in `src/catalog/`. The definition gives its key, title, help, limits, default and what it takes to apply it. Everything else follows from it:

- the settings file and its error messages (`file`)
- the names of environment variables (`environment`)
- which value is in use and where it comes from (`Settings`)
- what the server tells the console about each setting (`wire`)
- the reference page and the NixOS options (`reference`)

The crate reads no files and opens no connections, so the server, `ferrexctl`, the desktop app and the browser console can all use it.

To add a setting, add it to the right file in `src/catalog/`, use its key where the server needs the value, and run the tests with `FERREX_WRITE_REFERENCE=1` to update the generated files.
