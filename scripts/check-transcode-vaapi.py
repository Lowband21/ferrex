#!/usr/bin/env python3
"""Synthetic SDR acceptance; use check --gpu DEVICE -- scripts/with-transcode-tools.sh python3 THIS_FILE.

This is a regression corpus, not a claim of perceptual equivalence on all films.
Natural grain, difficult motion and display review remain release certification work.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


def run(*args):
    result = subprocess.run(args, capture_output=True, text=True, timeout=120)
    if result.returncode:
        raise RuntimeError(f'{args[0]} failed: {result.stderr[-4000:]}')
    return result.stdout


def main():
    device = os.environ['FERREX_TEST_GPU']
    binary = Path(shutil.which('ffmpeg')).resolve()
    assert str(binary).startswith('/nix/store/'), 'Use the pinned tool wrapper'
    result = {'schema': 1, 'commit': os.environ['FERREX_DEV_COMMIT'], 'device': device,
              'ffmpeg_binary': str(binary), 'ffmpeg': run('ffmpeg', '-version'),
              'sample_manifest': [], 'results': []}
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        for name, depth, filter_graph in (
            ('motion', 8, 'testsrc2=size=1280x720:rate=24:duration=5'),
            ('grain', 8, 'testsrc2=size=1280x720:rate=24:duration=5,noise=alls=8:allf=t+u:all_seed=1729'),
            ('ten-bit', 10, 'gradients=size=1280x720:rate=24:duration=5:seed=1729,format=yuv420p10le'),
        ):
            source = root / f'{name}.mkv'
            pixel = 'yuv420p10le' if depth == 10 else 'yuv420p'
            run('ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', filter_graph,
                '-pix_fmt', pixel, '-color_primaries', 'bt709', '-color_trc', 'bt709',
                '-colorspace', 'bt709', '-color_range', 'tv', '-c:v', 'ffv1', str(source))
            result['sample_manifest'].append({'id': name, 'generator': filter_graph,
                'sha256': hashlib.sha256(source.read_bytes()).hexdigest(), 'depth': depth,
                'frames': 120, 'width': 1280, 'height': 720, 'rate': '24/1', 'color': 'bt709'})
            for codec in (('hevc',) if depth == 10 else ('h264', 'hevc')):
                output = root / f'{name}-{codec}.mp4'
                start = time.monotonic()
                run('ffmpeg', '-v', 'error', '-vaapi_device', device, '-i', str(source),
                    '-vf', f'format={"p010le" if depth == 10 else "nv12"},hwupload',
                    '-c:v', f'{codec}_vaapi', '-profile:v', 'high' if codec == 'h264' else ('main10' if depth == 10 else 'main'),
                    '-rc_mode', 'CQP', '-qp', '18', '-color_primaries', 'bt709',
                    '-color_trc', 'bt709', '-colorspace', 'bt709', '-color_range', 'tv',
                    '-bsf:v', f'{codec}_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0', str(output))
                elapsed = time.monotonic() - start
                info = json.loads(run('ffprobe', '-v', 'error', '-count_frames', '-show_streams',
                                     '-of', 'json', str(output)))['streams'][0]
                assert info['codec_name'] == codec and int(info['nb_read_frames']) == 120, info
                assert (info['width'], info['height']) == (1280, 720), info
                assert info['pix_fmt'] == pixel, info
                for key in ('color_primaries', 'color_transfer', 'color_space'):
                    assert info.get(key) == 'bt709', (name, codec, info)
                run('ffmpeg', '-v', 'error', '-xerror', '-i', str(output), '-f', 'null', '-')
                metrics = root / 'vmaf.json'
                run('ffmpeg', '-v', 'error', '-i', str(output), '-i', str(source),
                    '-lavfi', f'[0:v]settb=1/24,setpts=N[d];[1:v]settb=1/24,setpts=N[r];[d][r]libvmaf=log_fmt=json:log_path={metrics}:feature=name=float_ssim',
                    '-an', '-f', 'null', '-')
                measured = json.loads(metrics.read_text())
                pooled = measured['pooled_metrics']
                assert pooled['vmaf']['mean'] >= 95, (name, codec, pooled)
                assert pooled['float_ssim']['mean'] >= 0.98, (name, codec, pooled)
                result['results'].append({'sample': name, 'codec': codec, 'seconds': elapsed,
                    'bytes': output.stat().st_size, 'stream': info, 'metrics': pooled})
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
