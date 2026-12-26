# ferrex-player-repository

This crate provides `MediaRepo`, typed accessors, movie batches, series bundles, archived media caches and server-specific disk snapshots. See [the public modules](src/lib.rs) and [desktop architecture](https://docs.ferrexmedia.org/developer/player-dependency-boundaries/).

Keep UI handles and playback logic in the layers that consume these types.
