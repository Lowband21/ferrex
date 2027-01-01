// Test double for the small Ferrex C bridge. No vendor headers or hardware.
// Validate every field we consume, including the contents at bufferAddr.
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef void (*callback)(int, int64_t, const char *, void *);
struct player {
    callback report;
    void *key;
    int tries, has_video, has_audio, started, playing, eos, frequency, ddp;
    int hdr, profile;
    int64_t run_at, offset, end;
};
static void *previous;
static int video_open;
static const char window[] = "export-test";

static int mode(const char *name) {
    const char *value = getenv("TV_TEST");
    return value && strcmp(value, name) == 0;
}

static int64_t ticks(void) {
    struct timespec t;
    assert(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    // Only the simulated decoder runs faster for the long input. Condition
    // variables, mpv wakeups and failure deadlines stay on the system clock.
    int64_t now = (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
    return mode("soak") ? 8 * now : now;
}
int fx_limits(const char *name, int32_t *out) {
    out[0] = 4096;
    out[1] = 2304;
    out[2] = !strcmp(name, "H265") ? 120 : 60;
    return 1;
}

const char *fx_window(void) {
    assert(!video_open);
    video_open = 1;
    return window;
}
int fx_place(const char *id, int w, int h, int x, int y, int dw, int dh) {
    assert(id == window && video_open && w > 0 && h > 0);
    assert(x >= 0 && y >= 0 && dw > 0 && dh > 0);
    return x + dw <= 1920 && y + dh <= 1080;
}
void fx_close(const char *id) {
    assert(id == window && video_open);
    video_open = 0;
}
struct player *fx_new(void) {
    return calloc(1, sizeof(struct player));
}
int fx_load(struct player *p, const char *payload, callback report, void *key) {
    assert(!p->key && report && key && key != previous);
    assert(strstr(payload, "\"mediaTransportType\":\"BUFFERSTREAM\""));
    assert(strstr(payload, "\"windowId\":\"export-test\""));
    assert(strstr(payload, "\"videoWidth\":160"));
    assert(strstr(payload, "\"seperatedPTS\":true"));
    p->ddp = !!strstr(payload, "\"audio\":\"AC3 PLUS\"");
    if (!p->ddp) {
        assert(strstr(payload, "\"audio\":\"AAC\""));
        assert(strstr(payload, "\"format\":\"adts\""));
    }
    if (mode("dv5") || mode("dv7") || mode("dv8") ||
        (!getenv("TV_TEST") && strstr(payload, "\"DolbyHdrInfo\""))) {
        int is_five = mode("dv5") || (!getenv("TV_TEST") && strstr(payload, "\"profileId\":5"));
        assert(strstr(payload, "\"DolbyHdrInfo\":"));
        assert(strstr(payload, is_five ? "\"profileId\":5" : "\"profileId\":8"));
        assert(strstr(payload, "\"trackType\":\"single\""));
        assert(strstr(payload, "\"encryptionType\":\"clear\""));
        assert(p->ddp);
        p->profile = is_five ? 5 : 8;
        printf("SIGNAL Dolby Vision %d, DD+\n", p->profile);
    } else {
        assert(!strstr(payload, "\"DolbyHdrInfo\""));
    }
    if (mode("refused"))
        return 0;
    p->key = key;
    p->report = report;
    if (previous) {
        report(0x13, 1, NULL, previous);
        report(0x17, 0, NULL, previous);
    }
    if (!mode("missing"))
        report(0x16, 0, NULL, key);
    return 1;
}
int64_t fx_position(struct player *p) {
    int64_t elapsed = p->offset + (p->playing ? ticks() - p->run_at : 0);
    if (mode("frozen"))
        return 0;
    if (mode("taken") && elapsed > 110000000) {
        previous = p->key;
        p->report(0x17, 0, NULL, p->key);
        return 0;
    }
    if (elapsed > p->end)
        elapsed = p->end;
    if (p->eos && elapsed == p->end) {
        p->report(0x1c, 0, NULL, p->key);
        p->eos = 0;
    }
    if (mode("lost") && elapsed > 110000000)
        p->report(0x13, 99, NULL, p->key);
    p->report(0, elapsed, NULL, p->key);
    return elapsed;
}
int fx_hdr(struct player *p, const char *metadata) {
    assert(p->key && !p->hdr && !p->started && !p->profile);
    int hlg = mode("hlg") || (!getenv("TV_TEST") && strstr(metadata, "\"hdrType\":\"HLG\""));
    assert(!getenv("TV_TEST") || hlg || mode("hdr") || mode("hdr-error"));
    assert(strstr(metadata, hlg ? "\"hdrType\":\"HLG\"" : "\"hdrType\":\"HDR10\""));
    assert(strstr(metadata, hlg ? "\"transferCharacteristics\":18" : "\"transferCharacteristics\":16"));
    assert(strstr(metadata, "\"colorPrimaries\":9"));
    assert(strstr(metadata, "\"matrixCoeffs\":9"));
    if (!hlg) {
        assert(strstr(metadata, "\"maxDisplayMasteringLuminance\":10000000"));
        assert(strstr(metadata, "\"displayPrimariesX0\":34000"));
        assert(strstr(metadata, "\"maxContentLightLevel\":1000"));
    }
    printf("SIGNAL %s\n", metadata);
    p->hdr = 1;
    return !mode("hdr-error");
}
int fx_control(struct player *p, int op) {
    assert(p->key && p->key != previous);
    switch (op) {
    case 1: break;
    case 2:
        assert(p->has_video && p->has_audio && !p->playing);
        assert(!getenv("TV_TEST") || p->hdr == (mode("hdr") || mode("hlg")));
        p->started = 1;
        p->playing = 1;
        p->run_at = ticks();
        p->report(0x1a, 0, NULL, p->key);
        break;
    case 3:
        assert(p->playing);
        p->offset = fx_position(p);
        p->playing = 0;
        p->report(0x1b, 0, NULL, p->key);
        break;
    case 4:
        assert(p->started && !p->eos);
        p->eos = 1;
        break;
    case 5: break;
    case 6:
        previous = p->key;
        if (!mode("no-release"))
            p->report(0x17, 0, NULL, p->key);
        break;
    default: assert(0);
    }
    return 1;
}
static int respond(char *reply, size_t cap, const char *text) {
    size_t len = strlen(text);
    assert(len <= cap);
    memcpy(reply, text, len);
    return (int)len;
}
int fx_feed(struct player *p, const char *message, char *reply, size_t cap) {
    assert(p->key && p->key != previous);
    size_t len = 0;
    long long pts;
    void *raw = NULL;
    int kind;
    int count = sscanf(message,
        "{\"pts\":%lld,\"esData\":%d,\"bufferSize\":%zu,\"bufferAddr\":\"%p\"}",
        &pts, &kind, &len, &raw);
    assert(count == 4 && pts >= 0 && raw && len > 4);
    const uint8_t *bytes = raw;
    if (mode("missing"))
        return respond(reply, cap, "NotReady");
    if (mode("error"))
        return respond(reply, cap, "Error");
    if (++p->tries <= 3 || mode("full"))
        return respond(reply, cap, "{\"status\":\"BufferFull\"}");
    int64_t end = pts + (kind == 1 ? 41666667 : p->ddp ? 32000000 : 21333333);
    if (end > p->end)
        p->end = end;
    // Keep reporting media time from the hot path as a hardware decoder
    // would. Polling only every 100 ms at 8x starves the small mpv read-ahead.
    if (mode("soak") && p->playing)
        fx_position(p);
    if (kind == 1) {
        assert(bytes[0] == 0 && bytes[1] == 0 &&
               (bytes[2] == 1 || (bytes[2] == 0 && bytes[3] == 1)));
        if (p->profile) {
            // An RPU in every generated access unit. Profile 7 input
            // also has a type-63 unit, which must be gone after conversion.
            int rpus = 0;
            for (size_t i = 3; i + 2 < len; i++) {
                if (bytes[i - 3] || bytes[i - 2] || bytes[i - 1] != 1)
                    continue;
                assert((bytes[i] >> 1) != 63);
                rpus += (bytes[i] >> 1) == 62;
            }
            assert(rpus == 1);
        }
        if (!p->has_video++)
            p->report(4, 0, NULL, p->key);
    } else {
        assert(kind == 2);
        if (p->ddp) {
            assert(bytes[0] == 0x0b && bytes[1] == 0x77);
        } else {
            assert(len >= 7 && bytes[0] == 0xff && (bytes[1] & 0xf6) == 0xf0);
            size_t size = ((bytes[3] & 3) << 11) | (bytes[4] << 3) | (bytes[5] >> 5);
            assert(size == len);
        }
        if (!p->has_audio++)
            p->report(7, 0, NULL, p->key);
    }
    return respond(reply, cap, "\"Ok\"");
}
void fx_free(struct player *p) {
    assert(!p->key || p->key == previous);
    free(p);
}
