/* SPDX-License-Identifier: LGPL-2.1-or-later
 * Ferrex extension to libmpv. Only the packet build exports this ABI.
 */
#pragma once
#include <stdint.h>
#include <mpv/client.h>

enum packet_stream { PACKET_VIDEO = 1, PACKET_AUDIO = 2 };
enum packet_event {
    PACKET_RESET = 1,   // discard all outstanding data for this stream
    PACKET_PLAY,
    PACKET_PAUSE,
    PACKET_EOF,         // final compressed packet has been submitted
    PACKET_STOP,        // decoder destroyed
    PACKET_ERROR,
};

struct packet_mastering {
    uint32_t rgb[3][2], white[2]; // CIE xy, units of 1/50000
    uint32_t luminance[2];        // min, max in 1/10000 cd/m²
    uint32_t light[2];            // MaxCLL, MaxFALL in cd/m²
};

struct packet_format {
    const char *codec;
    const uint8_t *extra;
    int extra_size;
    int width, height;
    int sample_rate, channels;
    int transfer, primaries, matrix;
    int dv_profile, dv_level;
    double fps;
    int full_range;
    struct packet_mastering mastering;
};

// Callbacks may be made concurrently. Pointers are borrowed only for the
// duration of a call. Times are in seconds on the original media timeline.
// pts/dts can be NAN. configure and submit return 0 for success. Do not
// call mpv from any callback. The clock returns NAN until playback starts.
struct mpv_packet_sink {
    void *user;
    int (*configure)(void *, int stream, const struct packet_format *);
    int (*submit)(void *, int stream, const uint8_t *, int len,
                  double pts, double dts, double duration, int key);
    void (*event)(void *, int stream, int event);
    double (*clock)(void *);
    // Premultiplied BGRA, positioned in a 1920x1080 plane. NULL clears it.
    void (*overlay)(void *, const uint8_t *, int stride,
                    int x, int y, int width, int height);
    size_t format_size; // reject a mismatched packet_format before binding
};

// Call once on a newly-created handle before mpv_initialize. Keep the
// table and user pointer alive until mpv_terminate_destroy returns.
MPV_EXPORT int mpv_set_packet_sink(mpv_handle *ctx, size_t size,
                                   const struct mpv_packet_sink *sink);
