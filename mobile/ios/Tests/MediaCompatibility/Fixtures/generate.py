#!/usr/bin/env python3
"""Generate synthetic media for physical-player acceptance; never library data.

Run through ferrex-dev check. The output directory must not already exist.
Generation verifies containers/streams only, not native playback or HDR display.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import time


def command(args):
    result = subprocess.run(args, capture_output=True, text=True, check=False)
    if result.returncode:
        raise RuntimeError(f"{args[0]} failed: {result.stderr[-4000:]}")
    return result.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--ffmpeg", default="ffmpeg")
    parser.add_argument("--ffprobe", default="ffprobe")
    args = parser.parse_args()
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=False)
    cases = []

    def encode(name, arguments, exercises, limitation=None):
        path = root / name
        started = time.monotonic()
        command([args.ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error", "-n", *arguments, str(path)])
        info = json.loads(command([args.ffprobe, "-v", "error", "-show_streams", "-show_format", "-of", "json", str(path)]))
        # Remove the local absolute path so reports are portable and shareable.
        info.get("format", {}).pop("filename", None)
        video = next(stream for stream in info["streams"] if stream["codec_type"] == "video")
        if video["width"] != 640 or video["height"] != 360:
            raise RuntimeError(f"{name}: fixture dimensions changed")
        if not 17.8 <= float(info["format"]["duration"]) <= 18.2:
            raise RuntimeError(f"{name}: fixture duration changed")
        if name.startswith("surround-"):
            audio = next(stream for stream in info["streams"] if stream["codec_type"] == "audio")
            if audio.get("channels") != 6:
                raise RuntimeError(f"{name}: surround fixture lost channels")
        if name in ("hdr10.mp4", "hlg.mp4"):
            expected = "smpte2084" if name == "hdr10.mp4" else "arib-std-b67"
            if (video.get("color_transfer") != expected or video.get("color_primaries") != "bt2020"
                    or video.get("color_space") != "bt2020nc" or video.get("pix_fmt") != "yuv420p10le"):
                raise RuntimeError(f"{name}: HDR signaling did not survive encoding: {video}")
        cases.append({"id": path.name, "file": name, "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                      "generation_seconds": round(time.monotonic() - started, 3),
                      "exercises": exercises, "known_limitation": limitation,
                      "physical_acceptance": "not_run", "probe": info})
        return path

    base = encode("video.mp4", ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=18",
                  "-an", "-c:v", "libx264", "-threads", "2", "-pix_fmt", "yuv420p", "-profile:v", "high",
                  "-level:v", "3.0", "-g", "48", "-bf", "2", "-movflags", "+faststart"], ["video_only", "seeking"])
    stereo = "aevalsrc=0.08*sin(2*PI*440*t)|0.08*sin(2*PI*880*t):s=48000:d=18:c=stereo"
    surround = "aevalsrc=0.06*sin(2*PI*220*t)|0.06*sin(2*PI*330*t)|0.06*sin(2*PI*440*t)|0.06*sin(2*PI*60*t)|0.06*sin(2*PI*660*t)|0.06*sin(2*PI*880*t):s=48000:d=18:c=5.1"

    def audio_file(name, codec, signal=stereo, extra=(), exercises=(), limitation=None):
        return encode(name, ["-i", str(base), "-f", "lavfi", "-i", signal,
                      "-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-c:a", codec, *extra], exercises, limitation)

    direct = audio_file("direct-aac.mp4", "aac", extra=["-b:a", "384k", "-movflags", "+faststart"], exercises=["direct_play", "seeking", "episode_a"])
    encode("remux-aac.mkv", ["-i", str(direct), "-map", "0", "-c", "copy"], ["remux", "source_origin_validation"])
    audio_file("convert-flac.mkv", "flac", exercises=["audio_conversion", "seeking", "episode_b"])
    audio_file("surround-pcm.mov", "pcm_s16le", surround, exercises=["audio_conversion", "channel_identity"])
    audio_file("surround-ac3.mp4", "ac3", surround, ["-b:a", "640k"], ["surround_copy", "channel_identity"])
    audio_file("surround-eac3.mp4", "eac3", surround, ["-b:a", "640k"], ["surround_copy", "channel_identity"])
    audio_file("surround-dts.mkv", "dca", surround, ["-strict", "-2", "-b:a", "1536k"], ["local_decoder_coverage", "channel_identity"], "No assumed AVPlayer DTS decode; selected unsupported layout must refuse conversion.")
    audio_file("surround-truehd.mkv", "truehd", surround, ["-strict", "-2"], ["local_decoder_coverage", "channel_identity"], "No assumed AVPlayer TrueHD decode or Atmos preservation.")
    encode("alternate-audio.mkv", ["-i", str(base), "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=18",
           "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=18", "-map", "0:v", "-map", "1:a", "-map", "2:a",
           "-c:v", "copy", "-c:a", "flac", "-metadata:s:a:0", "language=eng", "-metadata:s:a:0", "title=440 Hz",
           "-metadata:s:a:1", "language=spa", "-metadata:s:a:1", "title=880 Hz", "-disposition:a:0", "default", "-disposition:a:1", "0"], ["track_switch", "audio_conversion"])
    srt = root / "captions.srt"
    srt.write_text("1\n00:00:00,500 --> 00:00:07,000\nFIRST — crosses six-second seek boundary\n\n2\n00:00:11,000 --> 00:00:17,500\nSECOND — survives forward and backward seek\n", encoding="utf-8")
    encode("text-subtitles.mkv", ["-i", str(direct), "-i", str(srt), "-map", "0", "-map", "1", "-c", "copy", "-disposition:s:0", "default"],
           ["subtitles", "seeking"], "Native local fallback must preserve both cues across seeks.")
    encode("text-subtitles.mp4", ["-i", str(direct), "-i", str(srt), "-map", "0", "-map", "1", "-c:v", "copy", "-c:a", "copy", "-c:s", "mov_text"], ["direct_subtitles", "seeking"])
    ass = root / "styled.ass"
    ass.write_text("""[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360
WrapStyle: 0
[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Dialogue,Arial,24,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,20,20,24,1
Style: Sign,Arial,34,&H0000FFFF,&H000000FF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,3,1,8,20,20,20,1
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.50,0:00:07.00,Dialogue,,0,0,0,,FIRST — bottom dialogue
Dialogue: 1,0:00:00.50,0:00:07.00,Sign,,0,0,0,,{\\pos(320,70)\\frz-12}YELLOW ROTATED SIGN
Dialogue: 0,0:00:11.00,0:00:17.50,Dialogue,,0,0,0,,SECOND — survives backward seek
Dialogue: 1,0:00:11.00,0:00:17.50,Sign,,0,0,0,,{\\pos(320,80)\\c&H00FFFF00&\\bord4}CYAN POSITIONED SIGN
""", encoding="utf-8")
    encode("styled-subtitles.mkv", ["-i", str(direct), "-i", str(ass), "-map", "0", "-map", "1", "-c", "copy", "-disposition:s:0", "default"],
           ["ass_subtitles", "positioned_signs", "color_outline_rotation"], "Native visual comparison must retain both positioned signs and dialogue styling.")
    for name, transfer, extra in [
        ("hdr10.mp4", "smpte2084", ":master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400"),
        ("hlg.mp4", "arib-std-b67", ""),
    ]:
        encode(name, ["-i", str(base), "-an", "-c:v", "libx265", "-threads", "2", "-pix_fmt", "yuv420p10le", "-tag:v", "hvc1",
               "-color_primaries", "bt2020", "-color_trc", transfer, "-colorspace", "bt2020nc",
               "-x265-params", "pools=1:frame-threads=1:keyint=48:min-keyint=48:scenecut=0:colorprim=9:colormatrix=9:transfer=" + ("16" if transfer == "smpte2084" else "18") + extra,
               "-bsf:v", "hevc_metadata=colour_primaries=9:matrix_coefficients=9:transfer_characteristics=" + ("16" if transfer == "smpte2084" else "18")],
               ["hdr_signaling", "ten_bit", "seeking"], "Synthetic signaling fixture, not a mastered HDR visual reference; physical display validation remains required.")
    manifest = {"schema": 1, "generator": "ferrex-media-compatibility", "ffmpeg": command([args.ffmpeg, "-version"]).splitlines()[0],
                "ffprobe": command([args.ffprobe, "-version"]).splitlines()[0], "cases": cases,
                "external_media_required": ["licensed Dolby Vision profiles 5/7/8 with reference display", "HDR10+ dynamic metadata", "PGS and VobSub bitmap subtitles", "styled ASS with positioned signs/fonts", "DTS-HD MA and TrueHD Atmos reference tracks", "high-bitrate 4K and long-duration library samples"]}
    (root / "matrix.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps({"generated": len(cases), "physical_acceptance": "not_run", "cases": [{"id": c["id"], "sha256": c["sha256"], "streams": [{k: s.get(k) for k in ["codec_name", "profile", "channels", "channel_layout", "pix_fmt", "color_transfer", "color_primaries", "color_space", "side_data_list"]} for s in c["probe"]["streams"]]} for c in cases]}, indent=2))


if __name__ == "__main__":
    main()
