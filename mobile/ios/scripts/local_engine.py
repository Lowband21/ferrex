"""Stage a hash-pinned synthetic media corpus from an isolated test service.

Generate with Tests/MediaCompatibility/Fixtures/generate.py through the queue.
No library content, account credentials or host-home mounts are used. The archive
hash is a required check input and the archive is bounded before extraction.
"""
import hashlib
import json
from pathlib import Path
import tarfile
import shutil
import urllib.request

LIMIT = 128 * 1024 * 1024


def stage_fixture_archive(url, expected_sha256, stage, output):
    if len(expected_sha256) != 64 or any(c not in '0123456789abcdef' for c in expected_sha256):
        raise ValueError('media fixture SHA-256 is required')
    archive = output / 'media-fixtures.tar.gz'
    digest = hashlib.sha256()
    size = 0
    with urllib.request.urlopen(url, timeout=60) as source, archive.open('xb') as target:
        while chunk := source.read(1024 * 1024):
            size += len(chunk)
            if size > LIMIT:
                raise ValueError('media fixture archive exceeds limit')
            digest.update(chunk)
            target.write(chunk)
    if digest.hexdigest() != expected_sha256:
        raise ValueError('media fixture archive hash mismatch')
    destination = stage / 'Tests/MediaCompatibility/GeneratedCorpus'
    destination.mkdir()
    with tarfile.open(archive) as source:
        members = source.getmembers()
        if len(members) > 128 or sum(m.size for m in members) > LIMIT:
            raise ValueError('media fixture expansion exceeds limit')
        for member in members:
            path = Path(member.name)
            if path.parts[0] != 'matrix' or len(path.parts) > 2 or '..' in path.parts or not (member.isfile() or member.isdir()):
                raise ValueError('invalid media fixture archive entry')
        # Xcode's provisioned Python is 3.9; do not rely on the newer tarfile
        # extraction-filter API. Extract only the validated regular files and
        # directories, with exclusive creation and no archive permissions/links.
        for member in members:
            target = destination / member.name
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with source.extractfile(member) as data, target.open('xb') as output_file:
                    shutil.copyfileobj(data, output_file, length=1024 * 1024)
    matrix = destination / 'matrix/matrix.json'
    document = json.loads(matrix.read_text())
    if document.get('generator') != 'ferrex-media-compatibility':
        raise ValueError('not a Ferrex synthetic media matrix')
    for case in document['cases']:
        name = case['file']
        if Path(name).name != name:
            raise ValueError('invalid fixture file name')
        data = (matrix.parent / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != case['sha256']:
            raise ValueError('media fixture content hash mismatch')
    (output / 'media-fixture-provenance.json').write_text(json.dumps({
        'archive_sha256': expected_sha256, 'cases': document['cases'],
        'ffmpeg': document['ffmpeg'], 'ffprobe': document['ffprobe'],
        'physical_acceptance': 'not_run',
    }, indent=2) + '\n')
