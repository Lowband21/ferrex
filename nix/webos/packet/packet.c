/* SPDX-License-Identifier: LGPL-2.1-or-later
 * Compressed packet output for TV appliances. No decoder surfaces, audio
 * samples or window system are shared with the application.
 */
#include <math.h>
#include <string.h>
#include <libavcodec/avcodec.h>
#include <libavcodec/bsf.h>
#include <libavutil/buffer.h>
#include <libavutil/dovi_meta.h>
#include <libavutil/mastering_display_metadata.h>
#include <libplacebo/utils/libav.h>

#include "packet.h"
#include "osdep/timer.h"
#include "audio/aframe.h"
#include "audio/format.h"
#include "audio/out/internal.h"
#include "common/av_common.h"
#include "common/codecs.h"
#include "common/global.h"
#include "common/msg.h"
#include "demux/packet.h"
#include "demux/stheader.h"
#include "filters/f_decoder_wrapper.h"
#include "filters/filter_internal.h"
#include "player/client.h"
#include "sub/draw_bmp.h"
#include "sub/osd.h"
#include "video/mp_image.h"
#include "video/out/vo.h"

int mpv_set_packet_sink(mpv_handle *ctx, size_t size,
                        const struct mpv_packet_sink *sink)
{
    if (!ctx || !sink || size != sizeof(*sink) ||
        sink->format_size != sizeof(struct packet_format) || !sink->configure ||
        !sink->submit || !sink->event || !sink->clock || !sink->overlay)
        return MPV_ERROR_INVALID_PARAMETER;
    struct mpv_global *g = mp_client_get_global(ctx);
    if (g->packet_sink)
        return MPV_ERROR_INVALID_PARAMETER;
    g->packet_sink = sink;
    return 0;
}

static void notify(const struct mpv_packet_sink *s, int stream, int event)
{
    s->event(s->user, stream, event);
}

static double stamp(double value)
{
    return value == MP_NOPTS_VALUE ? NAN : value;
}

struct timestamp {
    double pts, duration;
};

struct decoder {
    struct mp_decoder public;
    const struct mpv_packet_sink *sink;
    int stream;
    struct mp_codec_params *codec;
    AVBSFContext *annexb;
    AVPacket *pkt;
    struct mp_image *blank;
    struct timestamp reorder[17];
    int queued, depth;
    int rate, format;
    bool active, eof, done;
    struct mp_aframe *audio;
};

// av_frame_ref keeps the attachment alive through mpv's passthrough queue.
// The first member is reserved for mp_aframe's speed metadata. Do not stuff
// arbitrary-length codec payloads into a fixed number of PCM samples.
struct access_unit {
    double speed;
    uint32_t tag;
    int length;
    double dts;
    bool last;
    uint8_t bytes[];
};

#define ACCESS_TAG 0x66786175

static struct access_unit *audio_unit(struct mp_aframe *a)
{
    AVBufferRef *ref = mp_aframe_get_raw_avframe(a)->opaque_ref;
    if (!ref || ref->size < sizeof(struct access_unit))
        return NULL;
    struct access_unit *u = (void *)ref->data;
    return u->tag == ACCESS_TAG && u->length > 0 &&
           u->length <= ref->size - sizeof(*u) ? u : NULL;
}

static struct mp_aframe *audio_frame(struct decoder *d, struct demux_packet *p)
{
    struct mp_aframe *a = mp_aframe_create();
    int samples = d->format == AF_FORMAT_S_AAC ? 1024 : 1536;
    if (p->duration > 0 && p->duration < 0.25)
        samples = MPMAX(1, (int)lrint(p->duration * d->rate));
    struct mp_chmap map;
    mp_chmap_from_channels(&map, 2);
    if (p->len <= 0 || p->len > 1024 * 1024 ||
        !mp_aframe_set_format(a, d->format) ||
        !mp_aframe_set_rate(a, d->rate) || !mp_aframe_set_chmap(a, &map) ||
        !mp_aframe_alloc_data(a, samples) || !mp_aframe_set_silence(a, 0, samples))
        goto fail;
    mp_aframe_set_pts(a, p->pts);
    AVFrame *raw = mp_aframe_get_raw_avframe(a);
    raw->opaque_ref = av_buffer_allocz(sizeof(struct access_unit) + p->len);
    if (!raw->opaque_ref)
        goto fail;
    struct access_unit *u = (void *)raw->opaque_ref->data;
    u->tag = ACCESS_TAG;
    u->speed = 1;
    u->length = p->len;
    u->dts = stamp(p->dts);
    memcpy(u->bytes, p->buffer, p->len);
    return a;
fail:
    talloc_free(a);
    return NULL;
}

static int video_data(struct decoder *d, struct demux_packet *p)
{
    const struct mpv_packet_sink *s = d->sink;
    if (!d->annexb)
        return s->submit(s->user, PACKET_VIDEO, p->buffer, p->len,
                         stamp(p->pts), stamp(p->dts), p->duration, p->keyframe);

    // MP4 and Matroska frequently carry length-prefixed access units. The
    // packet path needs start codes and in-band parameter sets on recovery.
    AVPacket *a = d->pkt;
    av_packet_unref(a);
    if (av_new_packet(a, p->len) < 0)
        return -1;
    memcpy(a->data, p->buffer, p->len);
    a->flags = p->keyframe ? AV_PKT_FLAG_KEY : 0;
    if (av_bsf_send_packet(d->annexb, a) < 0)
        return -1;
    int err;
    while ((err = av_bsf_receive_packet(d->annexb, a)) >= 0) {
        int result = s->submit(s->user, PACKET_VIDEO, a->data, a->size,
                               stamp(p->pts), stamp(p->dts), p->duration, p->keyframe);
        av_packet_unref(a);
        if (result)
            return -1;
    }
    return err == AVERROR(EAGAIN) ? 0 : -1;
}

// Send compressed video in decode order. Give mpv inexpensive references to
// one black frame in presentation order for timing and subtitle selection.
static void present(struct mp_filter *f)
{
    struct decoder *d = f->priv;
    struct mp_image *image = mp_image_new_ref(d->blank);
    image->pts = d->reorder[0].pts;
    image->dts = MP_NOPTS_VALUE;
    image->pkt_duration = d->reorder[0].duration;
    d->queued--;
    memmove(d->reorder, d->reorder + 1, d->queued * sizeof(*d->reorder));
    mp_pin_in_write(f->ppins[1], MAKE_FRAME(MP_FRAME_VIDEO, image));
}

static void process(struct mp_filter *f)
{
    struct decoder *d = f->priv;
    struct mp_pin *out = f->ppins[1];
    // A drain ends with one EOF. Re-emitting it on every downstream
    // request keeps the audio filter graph runnable indefinitely, starving
    // video after a short seek near the end of the file. A seek or a new
    // segment resets the decoder before it can receive another packet.
    if (d->done || !mp_pin_in_needs_data(out))
        return;
    if (!d->eof) {
        struct mp_frame input = mp_pin_out_read(f->ppins[0]);
        if (!input.type)
            return;
        if (input.type == MP_FRAME_EOF) {
            d->eof = true;
        } else if (input.type == MP_FRAME_PACKET) {
            struct demux_packet *p = input.data;
            bool ok = p->len > 0;
            if (ok && d->stream == PACKET_AUDIO) {
                struct mp_aframe *a = audio_frame(d, p);
                ok = !!a;
                if (ok) {
                    if (d->audio)
                        mp_pin_in_write(out, MAKE_FRAME(MP_FRAME_AUDIO, d->audio));
                    d->audio = a;
                }
            } else if (ok) {
                ok = video_data(d, p) == 0;
                if (ok) {
                    double pts = p->pts == MP_NOPTS_VALUE ? p->dts : p->pts;
                    int i = d->queued++;
                    while (i > 0 && d->reorder[i - 1].pts > pts) {
                        d->reorder[i] = d->reorder[i - 1];
                        i--;
                    }
                    d->reorder[i] = (struct timestamp){pts, p->duration};
                    if (!d->active || d->queued > d->depth)
                        present(f);
                }
            }
            mp_frame_unref(&input);
            if (ok) {
                d->active = true;
                mp_filter_internal_mark_progress(f);
                return;
            }
            goto failed;
        } else {
            mp_frame_unref(&input);
            goto failed;
        }
    }

    if (d->queued) {
        present(f);
    } else if (d->audio) {
        audio_unit(d->audio)->last = true;
        mp_pin_in_write(out, MAKE_FRAME(MP_FRAME_AUDIO, d->audio));
        d->audio = NULL;
    } else {
        if (d->stream == PACKET_VIDEO || !d->active)
            notify(d->sink, d->stream, PACKET_EOF);
        d->done = true;
        mp_pin_in_write(out, MP_EOF_FRAME);
    }
    return;
failed:
    notify(d->sink, d->stream, PACKET_ERROR);
    mp_filter_internal_mark_failed(f);
}

static void reset_decoder(struct mp_filter *f)
{
    struct decoder *d = f->priv;
    if (d->active)
        notify(d->sink, d->stream, PACKET_RESET);
    if (d->annexb)
        av_bsf_flush(d->annexb);
    TA_FREEP(&d->audio);
    d->queued = 0;
    d->active = d->done = d->eof = false;
}

static void destroy_decoder(struct mp_filter *f)
{
    struct decoder *d = f->priv;
    if (d->sink)
        notify(d->sink, d->stream, PACKET_STOP);
    av_bsf_free(&d->annexb);
    av_packet_free(&d->pkt);
    talloc_free(d->blank);
    talloc_free(d->audio);
}

static const struct mp_filter_info packet_filter = {
    .name = "packet",
    .priv_size = sizeof(struct decoder),
    .process = process,
    .reset = reset_decoder,
    .destroy = destroy_decoder,
};

// Keep the CPU demux path in control. The native Matroska demuxer puts
// colour in mp_codec_params, while lavf exports it in AVCodecParameters.
// No decoded surface exists from which to infer these values later.
static uint32_t scaled(double value, unsigned factor, unsigned largest)
{
    return isfinite(value) && value > 0 && value <= largest
        ? (uint32_t)llround(value * factor) : 0;
}

static void video_color(struct packet_format *f, const struct mp_codec_params *c,
                        const AVCodecParameters *par)
{
    if (par->color_trc == AVCOL_TRC_UNSPECIFIED)
        f->transfer = pl_transfer_to_av(c->color.transfer);
    if (par->color_primaries == AVCOL_PRI_UNSPECIFIED)
        f->primaries = pl_primaries_to_av(c->color.primaries);
    if (par->color_space == AVCOL_SPC_UNSPECIFIED)
        f->matrix = pl_system_to_av(c->repr.sys);
    f->full_range = par->color_range == AVCOL_RANGE_JPEG ||
        (par->color_range == AVCOL_RANGE_UNSPECIFIED && c->repr.levels == PL_COLOR_LEVELS_FULL);

    struct packet_mastering *m = &f->mastering;
    const struct pl_hdr_metadata *hdr = &c->color.hdr;
    const struct pl_cie_xy points[3] = {hdr->prim.red, hdr->prim.green, hdr->prim.blue};
    for (int i = 0; i < 3; i++) {
        m->rgb[i][0] = scaled(points[i].x, 50000, 1);
        m->rgb[i][1] = scaled(points[i].y, 50000, 1);
    }
    m->white[0] = scaled(hdr->prim.white.x, 50000, 1);
    m->white[1] = scaled(hdr->prim.white.y, 50000, 1);
    m->luminance[0] = scaled(hdr->min_luma, 10000, 10000);
    m->luminance[1] = scaled(hdr->max_luma, 10000, 10000);
    m->light[0] = scaled(hdr->max_cll, 1, 65535);
    m->light[1] = scaled(hdr->max_fall, 1, 65535);

    const AVPacketSideData *side = av_packet_side_data_get(
        par->coded_side_data, par->nb_coded_side_data, AV_PKT_DATA_MASTERING_DISPLAY_METADATA);
    if (side && side->size >= sizeof(AVMasteringDisplayMetadata)) {
        const AVMasteringDisplayMetadata *md = (const void *)side->data;
        if (md->has_primaries) {
            for (int j = 0; j < 2; j++) {
                for (int i = 0; i < 3; i++)
                    m->rgb[i][j] = scaled(av_q2d(md->display_primaries[i][j]), 50000, 1);
                m->white[j] = scaled(av_q2d(md->white_point[j]), 50000, 1);
            }
        }
        if (md->has_luminance) {
            m->luminance[0] = scaled(av_q2d(md->min_luminance), 10000, 10000);
            m->luminance[1] = scaled(av_q2d(md->max_luminance), 10000, 10000);
        }
    }
    side = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data,
                                   AV_PKT_DATA_CONTENT_LIGHT_LEVEL);
    if (side && side->size >= sizeof(AVContentLightMetadata)) {
        const AVContentLightMetadata *light = (const void *)side->data;
        m->light[0] = scaled(light->MaxCLL, 1, 65535);
        m->light[1] = scaled(light->MaxFALL, 1, 65535);
    }
    side = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data,
                                   AV_PKT_DATA_DOVI_CONF);
    if (side && side->size >= sizeof(AVDOVIDecoderConfigurationRecord)) {
        const AVDOVIDecoderConfigurationRecord *dv = (const void *)side->data;
        f->dv_profile = dv->dv_profile;
        f->dv_level = dv->dv_level;
    }
}

static bool video_init(struct decoder *d, const AVCodecParameters *par)
{
    int w = par->width, h = par->height;
    if (w <= 0 || w > 4096 || h <= 0 || h > 4096 || (w > 2304 && h > 2304))
        return false;
    d->blank = mp_image_alloc(IMGFMT_420P, w, h);
    if (!d->blank)
        return false;
    mp_image_clear(d->blank, 0, 0, w, h);
    d->blank->params.p_w = MPMAX(1, d->codec->par_w);
    d->blank->params.p_h = MPMAX(1, d->codec->par_h);
    d->depth = MPCLAMP(par->video_delay > 0 ? par->video_delay : 4, 1, 16);
    const char *name = NULL;
    if (par->codec_id == AV_CODEC_ID_H264)
        name = "h264_mp4toannexb";
    if (par->codec_id == AV_CODEC_ID_HEVC)
        name = "hevc_mp4toannexb";
    if (!name || !par->extradata_size || par->extradata[0] != 1)
        return true;
    const AVBitStreamFilter *filter = av_bsf_get_by_name(name);
    d->pkt = av_packet_alloc();
    if (!d->pkt || !filter || av_bsf_alloc(filter, &d->annexb) < 0 ||
        avcodec_parameters_copy(d->annexb->par_in, par) < 0)
        return false;
    d->annexb->time_base_in = mp_get_codec_timebase(d->codec);
    return av_bsf_init(d->annexb) >= 0;
}

static struct mp_decoder *create_decoder(struct mp_filter *parent,
                                          struct mp_codec_params *codec,
                                          const char *name)
{
    const struct mpv_packet_sink *s = parent->global->packet_sink;
    if (!s)
        return NULL;
    struct mp_filter *f = mp_filter_create(parent, &packet_filter);
    if (!f)
        return NULL;
    struct decoder *d = f->priv;
    d->codec = codec;
    d->public.f = f;
    mp_filter_add_pin(f, MP_PIN_IN, "in");
    mp_filter_add_pin(f, MP_PIN_OUT, "out");
    AVCodecParameters *par = mp_codec_params_to_av(codec);
    if (!par)
        goto failed;
    d->stream = codec->type == STREAM_VIDEO ? PACKET_VIDEO : PACKET_AUDIO;
    if (d->stream == PACKET_VIDEO) {
        if (!video_init(d, par))
            goto failed;
    } else {
        d->rate = par->sample_rate;
        if (d->rate < 8000 || d->rate > 192000)
            goto failed;
        switch (par->codec_id) {
        case AV_CODEC_ID_AAC:  d->format = AF_FORMAT_S_AAC; break;
        case AV_CODEC_ID_AC3:  d->format = AF_FORMAT_S_AC3; break;
        case AV_CODEC_ID_EAC3: d->format = AF_FORMAT_S_EAC3; break;
        default: goto failed;
        }
    }
    struct packet_format format = {
        .codec = codec->codec,
        .extra = par->extradata,
        .extra_size = par->extradata_size,
        .width = par->width,
        .height = par->height,
        .sample_rate = par->sample_rate,
        .channels = par->ch_layout.nb_channels,
        .transfer = par->color_trc,
        .primaries = par->color_primaries,
        .matrix = par->color_space,
        .dv_profile = codec->dv_profile,
        .dv_level = codec->dv_level,
        .fps = codec->fps,
    };
    if (d->stream == PACKET_VIDEO)
        video_color(&format, codec, par);
    if (s->configure(s->user, d->stream, &format))
        goto failed;
    d->sink = s;
    avcodec_parameters_free(&par);
    return &d->public;
failed:
    avcodec_parameters_free(&par);
    talloc_free(f);
    return NULL;
}

static void add_decoders(struct mp_decoder_list *list)
{
    const char *const names[] = {"h264", "hevc", "av1", "vp9", "aac", "ac3", "eac3"};
    for (int i = 0; i < MP_ARRAY_SIZE(names); i++)
        mp_add_decoder(list, names[i], names[i], "Ferrex packet output");
}

const struct mp_decoder_fns packet_decoder = {
    .create = create_decoder,
    .add_decoders = add_decoders,
};

// The whole-frame AO keeps mpv's own queue, seek and track-switch machinery.
// Its reported delay is the time from the hardware clock to our last packet.
struct audio_state {
    const struct mpv_packet_sink *sink;
    bool playing, failed, draining;
    double start, end, written;
};

static void audio_reset(struct ao *ao)
{
    struct audio_state *p = ao->priv;
    *p = (struct audio_state) {
        .sink = ao->global->packet_sink,
        .start = NAN,
        .end = NAN,
    };
}

static int audio_init(struct ao *ao)
{
    if (!ao->global->packet_sink || !af_fmt_is_spdif(ao->format))
        return -1;
    ao->device_buffer = ao->samplerate;
    audio_reset(ao);
    return 0;
}

static void audio_start(struct ao *ao)
{
    struct audio_state *p = ao->priv;
    p->playing = true;
    notify(p->sink, PACKET_AUDIO, PACKET_PLAY);
}

static bool audio_pause(struct ao *ao, bool paused)
{
    struct audio_state *p = ao->priv;
    notify(p->sink, PACKET_AUDIO, paused ? PACKET_PAUSE : PACKET_PLAY);
    return true;
}

static bool audio_write(struct ao *ao, void **data, int count)
{
    struct audio_state *p = ao->priv;
    const struct mpv_packet_sink *s = p->sink;
    struct mp_aframe *a = *(struct mp_aframe **)data;
    struct access_unit *u = audio_unit(a);
    double pts = stamp(mp_aframe_get_pts(a));
    double duration = mp_aframe_get_size(a) / (double)ao->samplerate;
    // mpv may pad a gap with a synthetic, silent burst.
    if (!u)
        return true;
    if (s->submit(s->user, PACKET_AUDIO, u->bytes, u->length, pts, u->dts, duration, 1)) {
        notify(s, PACKET_AUDIO, PACKET_ERROR);
        p->failed = true;
        return false;
    }
    if (!isfinite(pts))
        pts = isfinite(p->end) ? p->end : 0;
    if (!isfinite(p->start))
        p->start = pts;
    p->end = pts + duration;
    p->written = mp_time_sec();
    p->draining = u->last;
    if (u->last)
        notify(s, PACKET_AUDIO, PACKET_EOF);
    return true;
}

static void audio_get_state(struct ao *ao, struct mp_pcm_state *state)
{
    struct audio_state *p = ao->priv;
    double now = p->sink->clock(p->sink->user);
    if (!isfinite(now))
        now = p->start;
    double delay = isfinite(p->end) && !p->failed ?
                   MPCLAMP(p->end - now, 0.0, 1.0) : 0;
    int samples = lrint(delay * ao->samplerate);
    *state = (struct mp_pcm_state) {
        .free_samples = delay < 0.60 ? ao->device_buffer - samples : 0,
        .queued_samples = samples,
        .delay = delay,
        // Preroll after a seek (or initial AAC encoder delay) may be
        // behind the first picture. Let the AO accept those packets
        // without an underrun loop while it fills. Never extend the tail.
        .playing = p->playing && !p->failed && (samples > 0 ||
                   (!p->draining && mp_time_sec() - p->written < 0.35)),
    };
}

static void audio_uninit(struct ao *ao) {}

const struct ao_driver audio_out_packet = {
    .name = "packet",
    .description = "Ferrex compressed audio",
    .priv_size = sizeof(struct audio_state),
    .init = audio_init,
    .uninit = audio_uninit,
    .reset = audio_reset,
    .start = audio_start,
    .set_pause = audio_pause,
    .write_frames = true,
    .write = audio_write,
    .get_state = audio_get_state,
};

struct video_state {
    struct mp_draw_sub_cache *cache;
    bool visible;
};

static int video_open(struct vo *vo)
{
    if (!vo->global->packet_sink)
        return -1;
    struct video_state *p = vo->priv;
    p->cache = mp_draw_sub_alloc(p, vo->global);
    return p->cache ? 0 : -1;
}

static void clear_overlay(struct vo *vo)
{
    const struct mpv_packet_sink *s = vo->global->packet_sink;
    struct video_state *p = vo->priv;
    if (p->visible)
        s->overlay(s->user, NULL, 0, 0, 0, 0, 0);
    p->visible = false;
}

static int video_format(struct vo *vo, int format)
{
    return format == IMGFMT_420P;
}

static int video_config(struct vo *vo, struct mp_image_params *params)
{
    vo->dwidth = 1920;
    vo->dheight = 1080;
    return 0;
}

static int video_control(struct vo *vo, uint32_t request, void *data)
{
    const struct mpv_packet_sink *s = vo->global->packet_sink;
    switch (request) {
    case VOCTRL_PAUSE:
        notify(s, PACKET_VIDEO, PACKET_PAUSE);
        return VO_TRUE;
    case VOCTRL_RESUME:
        notify(s, PACKET_VIDEO, PACKET_PLAY);
        return VO_TRUE;
    case VOCTRL_RESET:
        clear_overlay(vo);
        return VO_TRUE;
    }
    return VO_NOTIMPL;
}

static bool video_draw(struct vo *vo, struct vo_frame *frame)
{
    const struct mpv_packet_sink *s = vo->global->packet_sink;
    struct video_state *p = vo->priv;
    if (!frame->current) {
        clear_overlay(vo);
        return true;
    }
    struct mp_osd_res res = {.w = vo->dwidth, .h = vo->dheight, .display_par = 1};
    struct sub_bitmap_list *subs = osd_render(vo->osd, res, frame->current->pts,
                                              OSD_DRAW_SUB_ONLY, mp_draw_sub_formats);
    if (!subs) {
        clear_overlay(vo);
        return true;
    }
    struct mp_rect area, damage;
    int visible = 0, changed = 0;
    struct mp_image *image = mp_draw_sub_overlay(p->cache, subs, &area, 1,
                                                 &visible, &damage, 1, &changed);
    if (!image || !visible) {
        clear_overlay(vo);
    } else if (changed || !p->visible) {
        const uint8_t *ptr = image->planes[0] + image->stride[0] * area.y0 + area.x0 * 4;
        s->overlay(s->user, ptr, image->stride[0], area.x0, area.y0,
                   mp_rect_w(area), mp_rect_h(area));
        p->visible = true;
    }
    talloc_free(subs);
    return true;
}

static void video_flip(struct vo *vo) {}

const struct vo_driver video_out_packet = {
    .name = "packet",
    .description = "Ferrex subtitle plane",
    .priv_size = sizeof(struct video_state),
    .preinit = video_open,
    .query_format = video_format,
    .reconfig = video_config,
    .control = video_control,
    .draw_frame = video_draw,
    .flip_page = video_flip,
    .uninit = clear_overlay,
};
