# DefaultRenderersFactory locates this constructor reflectively.
-keep class androidx.media3.decoder.ffmpeg.FfmpegAudioRenderer { public <init>(...); }
# JNI_OnLoad locates growOutputBuffer by name; exported JNI names also require
# stable class and method names in minified release packages.
-keep class androidx.media3.decoder.ffmpeg.FfmpegAudioDecoder { *; }
-keep class androidx.media3.decoder.ffmpeg.FfmpegLibrary { *; }
