# Atmosphere 001

Three abstract, dark textures: `copper.png`, `plum.png` and `teal.png`, each
1536x1024. They were made for Ferrex on 2026-10-03 with OpenAI's image model,
from a written description alone: no photograph, film still or other picture was
given to it. Each file still holds the signed Content Credentials (C2PA) that
came with it, which name the tool and the time.

The desktop player makes its wallpapers from gray JPEG copies of all three, in
`crates/ferrex-player-ui/src/infra/wallpaper`. A gray there is as bright as the
color was. The Android app uses `teal.png` for its background.
`crates/ferrex-design/tools/source_flow_assets.py` turns it into the tables under
`crates/ferrex-design/assets/background/source-flow-fixed-v1`, whose manifest
records its SHA-256.
