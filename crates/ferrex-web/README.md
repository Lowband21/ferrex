# ferrex-web

The server console in a browser.

What to ask the server, what its answers mean and what follows from a press is
decided in `ferrex-console`, which the desktop uses too. This crate draws it
with HTML and CSS and does what only a browser can do.

`nix/web.nix` compiles it to WebAssembly and writes the folder that a server
shows at its own address. `FERREX_WEB_DIR` names that folder.
