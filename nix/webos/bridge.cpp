// Thin C ABI for the system player. Compile against OpenLGTV's public
// Buildroot sysroot. Distribution includes this bridge and no platform stubs.
#include <cstddef>
#include <cstdint>
#include <new>
#include <string>
#include <SDL.h>
#include <SDL_webOS.h>
#include <StarfishMediaAPIs.h>

#define EXPORT extern "C" __attribute__((visibility("default")))
using Player = StarfishMediaAPIs;
using Report = void (*)(int, int64_t, const char *, void *);

// The C6H exposes the const-reference overload. The by-value overload
// resolved by the cross toolchain is absent on the set. Keep this optional
// so a missing table uses the conservative limits, even with eager binding.
namespace smp::util {
bool getMaxVideoResolution(const std::string &, int32_t *, int32_t *, int32_t *)
    __attribute__((weak));
}

EXPORT int fx_limits(const char *codec, int32_t *size) noexcept {
    using Ref = bool (*)(const std::string &, int32_t *, int32_t *, int32_t *);
    Ref lookup = smp::util::getMaxVideoResolution;
    try {
        if (lookup) return lookup(codec, size, size + 1, size + 2);
    } catch (...) {}
    return -1;
}

// These three functions belong to SDL's window thread. The identifier is
// borrowed from SDL until the matching destroy call.
EXPORT const char *fx_window() noexcept {
    return SDL_webOSCreateExportedWindow(SDL_WEBOS_EXPORED_WINDOW_TYPE_VIDEO);
}

EXPORT int fx_place(const char *id, int w, int h, int x, int y, int dw, int dh) noexcept {
    SDL_Rect source{0, 0, w, h}, destination{x, y, dw, dh};
    return SDL_webOSSetExportedWindow(id, &source, &destination) ? 1 : 0;
}

EXPORT void fx_close(const char *id) noexcept {
    SDL_webOSDestroyExportedWindow(id);
}

// The remaining functions run serially on one decoder thread. The caller
// waits for the unload notification before destroying a loaded player.
EXPORT Player *fx_new() noexcept {
    try {
        return new Player;
    } catch (...) {
        return nullptr;
    }
}

EXPORT int fx_load(Player *p, const char *payload, Report report, void *key) noexcept {
    try {
        return p->Load(payload, report, key) ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

EXPORT int fx_hdr(Player *p, const char *metadata) noexcept {
    try {
        return p->setHdrInfo(metadata) ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

EXPORT int fx_control(Player *p, int command) noexcept {
    try {
        switch (command) {
        case 1: return p->notifyForeground();
        case 2: return p->Play();
        case 3: return p->Pause();
        case 4: return p->pushEOS();
        case 5: return p->notifyBackground();
        case 6: return p->Unload();
        }
    } catch (...) {
    }
    return 0;
}

EXPORT int fx_feed(Player *p, const char *message, char *reply, size_t capacity) noexcept {
    try {
        const std::string result = p->Feed(message);
        if (result.empty() || result.size() > capacity)
            return 0;
        return static_cast<int>(result.copy(reply, capacity));
    } catch (...) {
        return 0;
    }
}

EXPORT int64_t fx_position(Player *p) noexcept {
    try {
        return p->getCurrentPlaytime();
    } catch (...) {
        return -1;
    }
}

EXPORT void fx_free(Player *p) noexcept {
    delete p;
}
