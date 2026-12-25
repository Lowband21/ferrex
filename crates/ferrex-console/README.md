# ferrex-console

What the server's console is made of, apart from drawing it. The desktop app draws it with Iced and the browser with Dioxus. Both use this crate for what they ask the server, what the answers mean and how to say it, so that they cannot drift apart.

It has no window, network or clock of its own and also compiles to WebAssembly.
