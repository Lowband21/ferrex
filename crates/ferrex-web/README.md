# ferrex-web

The browser [server console](https://docs.ferrexmedia.org/operator/console/) renders [shared console state and actions](../ferrex-console/) with Dioxus, HTML and CSS.

From the repository root, `nix build .#ferrex-web` uses [nix/web.nix](../../nix/web.nix) to build the WebAssembly app. Set `FERREX_WEB_DIR` to the output directory when running a server from source. See [local setup](https://docs.ferrexmedia.org/developer/#run-the-server).
