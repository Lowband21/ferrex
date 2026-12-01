#!/usr/bin/env python3
"""Opt-in synthetic SDR encode/decode acceptance. Run through ferrex-dev check --gpu."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=120).stdout


def main():
    device = os.environ['FERREX_TEST_GPU']
    result = {'commit': os.environ['FERREX_DEV_COMMIT'], 'device': device,
              'ffmpeg': run('ffmpeg', '-version'), 'results': []}
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / 'source.mkv'
        run('ffmpeg', '-v', 'error', '-f', 'lavfi', '-i',
            'testsrc2=size=1280x720:rate=24:duration=5', '-c:v', 'ffv1', str(source))
        result['source_sha256'] = hashlib.sha256(source.read_bytes()).hexdigest()
        for codec in ('h264', 'hevc'):
            output = Path(directory) / f'{codec}.mp4'
            start = time.monotonic()
            run('ffmpeg', '-v', 'error', '-vaapi_device', device, '-i', str(source),
                '-vf', 'format=nv12,hwupload', '-c:v', f'{codec}_vaapi',
                '-rc_mode', 'CQP', '-qp', '18', str(output))
            elapsed = time.monotonic() - start
            info = json.loads(run('ffprobe', '-v', 'error', '-count_frames', '-show_streams',
                                 '-of', 'json', str(output)))['streams'][0]
            assert info['codec_name'] == codec and int(info['nb_read_frames']) == 120, info
            assert (info['width'], info['height']) == (1280, 720), info
            run('ffmpeg', '-v', 'error', '-xerror', '-i', str(output), '-f', 'null', '-')
            result['results'].append({'codec': codec, 'seconds': elapsed,
                                      'bytes': output.stat().st_size, 'stream': info})
    print(json.dumps(result, indent=2))

if __name__ == '__main__':
    main()
