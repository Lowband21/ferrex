package androidx.media3.decoder.ffmpeg;

import android.app.Instrumentation;
import android.app.Activity;
import android.os.Bundle;
import android.os.SystemClock;
import androidx.media3.common.C;
import androidx.media3.common.Format;
import androidx.media3.decoder.DecoderInputBuffer;
import androidx.media3.decoder.SimpleDecoderOutputBuffer;
import java.io.InputStream;
import java.io.ByteArrayOutputStream;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.Arrays;

/**
 * Runs the real packaged JNI decoder on generated 48 kHz, centre-only 5.1 packets, and on AC-3
 * that drops from 5.1 to 2.0 mid-stream.
 */
@androidx.media3.common.util.UnstableApi
public final class AudioDecoderInstrumentation extends Instrumentation {
  private boolean truehdResetOnly;
  @Override public void onCreate(Bundle arguments) {
    super.onCreate(arguments);
    truehdResetOnly = arguments != null && "true".equals(arguments.getString("truehd_reset_only"));
    start();
  }

  @Override public void onStart() {
    Bundle result = new Bundle();
    try {
      require(FfmpegLibrary.isAvailable(), "JNI library not available");
      if (truehdResetOnly) {
        require(FfmpegLibrary.supportsFormat("audio/true-hd"), "TrueHD decoder not available");
        decode("truehd", "audio/true-hd");
        result.putString("stream", "PASS: truehd decode/flush/decode; identical centre-channel 6ch 48000Hz PCM; " + FfmpegLibrary.getVersion());
        finish(Activity.RESULT_OK, result);
        return;
      }
      for (String mime : new String[] {"audio/vnd.dts", "audio/vnd.dts.hd", "audio/ac3", "audio/eac3", "audio/eac3-joc", "audio/true-hd", "audio/mp4a-latm", "audio/flac", "audio/opus"}) {
        require(FfmpegLibrary.supportsFormat(mime), "Missing decoder: " + mime);
      }
      StringBuilder decoded = new StringBuilder();
      for (String[] item : new String[][] {
          {"dts", "audio/vnd.dts"}, {"ac3", "audio/ac3"}, {"eac3", "audio/eac3"}, {"truehd", "audio/true-hd"}}) {
        decode(item[0], item[1]);
        decoded.append(item[0]).append(" ");
      }
      decodeLayoutSwitch();
      result.putString("stream", "PASS: " + decoded + "6ch 48000Hz; centre-channel PCM preserved; ac3 5.1-to-2.0 switch kept 6ch PCM; " + FfmpegLibrary.getVersion());
      finish(Activity.RESULT_OK, result);
    } catch (Throwable error) {
      result.putString("stream", "FAIL: " + error);
      finish(Activity.RESULT_CANCELED, result);
    }
  }

  private void decode(String suffix, String mime) throws Exception {
    byte[] packet = readAsset("centre-5.1." + suffix);
    FfmpegAudioDecoder decoder = new FfmpegAudioDecoder(
        new Format.Builder().setSampleMimeType(mime).setChannelCount(6).setSampleRate(48000).build(),
        2, 2, packet.length, false);
    try {
      byte[] initial = decodePackets(decoder, packet, suffix, mime);
      if ("truehd".equals(suffix)) {
        // SimpleDecoder.flush makes the next real input call decode(reset=true),
        // reaching ffmpegReset's release/recreate path on this same decoder.
        decoder.flush();
        byte[] reset = decodePackets(decoder, packet, suffix, mime);
        require(Arrays.equals(initial, reset), "TrueHD reset changed PCM output/format");
      }
    } finally {
      decoder.release();
    }
  }

  private byte[] decodePackets(FfmpegAudioDecoder decoder, byte[] packet, String suffix, String mime) throws Exception {
    ByteArrayOutputStream decoded = new ByteArrayOutputStream();
    long centreEnergy = 0;
    int frames = 0;
    int offset = 0;
    try (BufferedReader sizes = new BufferedReader(new InputStreamReader(
        getContext().getAssets().open("centre-5.1." + suffix + ".packets")))) {
      String size;
      while ((size = sizes.readLine()) != null) {
        int length = Integer.parseInt(size);
        long deadline = SystemClock.elapsedRealtime() + 5000;
        DecoderInputBuffer input;
        while ((input = decoder.dequeueInputBuffer()) == null && SystemClock.elapsedRealtime() < deadline) Thread.sleep(5);
        require(input != null, "Input timeout: " + mime);
        input.ensureSpaceForWrite(length);
        input.data.put(packet, offset, length);
        offset += length;
        input.flip();
        decoder.queueInputBuffer(input);
        SimpleDecoderOutputBuffer output;
        while ((output = decoder.dequeueOutputBuffer()) == null && SystemClock.elapsedRealtime() < deadline) Thread.sleep(5);
        require(output != null && output.data != null, "Output timeout: " + mime);
        try {
          require(decoder.getChannelCount() == 6 && decoder.getSampleRate() == 48000, "Wrong PCM layout: " + mime);
          ByteBuffer pcm = output.data.order(ByteOrder.nativeOrder());
          ByteBuffer copy = pcm.duplicate();
          byte[] samples = new byte[copy.remaining()];
          copy.get(samples);
          decoded.write(samples);
          while (pcm.remaining() >= 12) {
            for (int channel = 0; channel < 6; channel++) {
              int sample = pcm.getShort();
              if (channel == 2) centreEnergy += (long) sample * sample;
            }
            frames++;
          }
        } finally { output.release(); }
      }
    }
    require(frames > 0 && centreEnergy / frames > 10000, "Centre dialogue channel lost: " + mime);
    return decoded.toByteArray();
  }

  /**
   * Four centre-only 5.1 frames followed by four left-only 2.0 frames. The decoder must keep
   * producing the 6-channel PCM format it first reported, with each frame filling all 6 channels.
   */
  private void decodeLayoutSwitch() throws Exception {
    String name = "switch-5.1-2.0.ac3";
    byte[] packet = readAsset(name);
    FfmpegAudioDecoder decoder = new FfmpegAudioDecoder(
        new Format.Builder().setSampleMimeType("audio/ac3").setChannelCount(6).setSampleRate(48000).build(),
        2, 2, packet.length, false);
    long centreEnergy = 0;
    long leftEnergy = 0;
    int frames = 0;
    int offset = 0;
    try (BufferedReader sizes = new BufferedReader(new InputStreamReader(
        getContext().getAssets().open(name + ".packets")))) {
      String size;
      while ((size = sizes.readLine()) != null) {
        int length = Integer.parseInt(size);
        long deadline = SystemClock.elapsedRealtime() + 5000;
        DecoderInputBuffer input;
        while ((input = decoder.dequeueInputBuffer()) == null && SystemClock.elapsedRealtime() < deadline) Thread.sleep(5);
        require(input != null, "Input timeout: AC-3 layout switch");
        input.ensureSpaceForWrite(length);
        input.data.put(packet, offset, length);
        offset += length;
        input.flip();
        decoder.queueInputBuffer(input);
        SimpleDecoderOutputBuffer output;
        while ((output = decoder.dequeueOutputBuffer()) == null && SystemClock.elapsedRealtime() < deadline) Thread.sleep(5);
        require(output != null && output.data != null, "Output timeout: AC-3 layout switch");
        try {
          require(decoder.getChannelCount() == 6 && decoder.getSampleRate() == 48000, "AC-3 layout switch changed the PCM format");
          ByteBuffer pcm = output.data.order(ByteOrder.nativeOrder());
          require(pcm.remaining() == 1536 * 6 * 2, "AC-3 layout switch produced " + pcm.remaining() + " bytes for a 1536-sample frame");
          while (pcm.remaining() >= 12) {
            for (int channel = 0; channel < 6; channel++) {
              int sample = pcm.getShort();
              if (channel == 0) leftEnergy += (long) sample * sample;
              if (channel == 2) centreEnergy += (long) sample * sample;
            }
            frames++;
          }
        } finally { output.release(); }
      }
    } finally {
      decoder.release();
    }
    require(frames > 0 && centreEnergy / frames > 10000 && leftEnergy / frames > 10000, "AC-3 layout switch lost the 5.1 centre or the 2.0 left channel");
  }

  private byte[] readAsset(String name) throws Exception {
    try (InputStream input = getContext().getAssets().open(name)) {
      ByteArrayOutputStream bytes = new ByteArrayOutputStream();
      byte[] chunk = new byte[4096];
      int count;
      while ((count = input.read(chunk)) != -1) bytes.write(chunk, 0, count);
      return bytes.toByteArray();
    }
  }
  private static void require(boolean condition, String message) {
    if (!condition) throw new AssertionError(message);
  }
}
