#!/usr/bin/env python3
"""Install the packet drivers on the pinned libmpv source, failing on drift."""
from pathlib import Path
from shutil import copyfile


def replace(name, before, after):
    file = Path(name)
    text = file.read_text()
    if text.count(before) != 1:
        raise ValueError(f"expected one {before!r} in {name}")
    file.write_text(text.replace(before, after))


here = Path(__file__).resolve().parent
copyfile(here / "packet.h", "packet.h")
copyfile(here / "packet.c", "packet.c")
replace("meson.build", "'filters/f_decoder_wrapper.c',",
        "'packet.c',\n    'filters/f_decoder_wrapper.c',")
replace("common/global.h", "struct mpv_global {", """struct mpv_global {
    const struct mpv_packet_sink *packet_sink;""")
replace("filters/f_decoder_wrapper.c", "if (!driver)\n        return false;",
        """if (driver && p->decf->global->packet_sink) {
        extern const struct mp_decoder_fns packet_decoder;
        talloc_free(list);
        list = NULL;
        driver = &packet_decoder;
        user_list = NULL;
    }
    if (!driver)
        return false;""")
for kind, name in [("ao", "audio"), ("vo", "video")]:
    file = f"{name}/out/{kind}.c"
    decl = f"extern const struct {kind}_driver {name}_out_"
    replace(file, decl + "null;", decl + "packet;\n" + decl + "null;")
    replace(file, f"&{name}_out_null,", f"&{name}_out_null,\n    &{name}_out_packet,")
