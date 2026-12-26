# ferrex-player-foundation

Shared desktop primitives include repository errors and results, display units, authentication and PIN policy, host clocks and generic update and event types. See [the public modules](src/lib.rs).

Keep these types independent of UI toolkits, playback backends and other Ferrex crates. The [player dependency guide](https://docs.ferrexmedia.org/developer/player-dependency-boundaries/) explains which layer should own a new type.
