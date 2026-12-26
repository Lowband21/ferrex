# ferrex-console

The [server console](https://docs.ferrexmedia.org/operator/console/) shares page state, permissions, request types and actions between the [browser](../ferrex-web/) and [desktop](../ferrex-player-console/) implementations.

Keep shared behavior here. Each host supplies rendering, network access and time. The crate builds for both native targets and WebAssembly. See [the API map](https://docs.ferrexmedia.org/reference/api/#administration).
