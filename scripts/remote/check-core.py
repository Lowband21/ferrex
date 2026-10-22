#!/usr/bin/env python3
"""Focused Phase 0 architecture gate; wire behavior is exercised by Rust fixtures."""
import json
import pathlib
import re
import tomllib

root = pathlib.Path(__file__).resolve().parents[2]
crate = root / 'crates/ferrex-remote-core'
manifest = tomllib.loads((crate / 'Cargo.toml').read_text())
assert set(manifest['dependencies']) == {'serde', 'uuid'}, 'P5: production dependencies'
assert 'ferrex-remote-core' in (root / 'Cargo.toml').read_text(), 'workspace registration'
source = '\n'.join(p.read_text() for p in (crate / 'src').glob('*.rs'))
for pattern in [r'\basync\b', r'\b(tokio|sqlx|SystemTime|Instant|Mutex)\b',
                r'std::(fs|net|thread)', r'deny_unknown_fields',
                r'auth_session_id|control_epoch|issued_at|incarnation']:
    assert not re.search(pattern, source), f'P1/P4/P5/P8: banned source {pattern}'
wire = (crate / 'src/wire.rs').read_text()
body = wire.split('pub enum ClientFrame {', 1)[1].split('\n}', 1)[0]
assert re.findall(r'^    (\w+)[ ({,]', body, re.M) == ['Hello', 'State', 'Intent', 'Result', 'Ping', 'Bye'], 'P3: exactly six client frame families'
outcome = wire.split('pub enum IntentOutcome {', 1)[1].split('\n}', 1)[0]
assert 'Done' in outcome and 'Failed' in outcome and 'Unknown' not in outcome, 'P6: definite outcomes'
assert 'pub struct OwnerRev(' in wire, 'P9: typed ownership'
assert len(list((root / 'fixtures/remote').glob('*.json'))) >= 3, 'P14: shared fixtures'
kotlin = (root / 'mobile/android/app/src/main/kotlin/com/ferrex/android/core/remote/RemoteWire.kt').read_text()
assert not re.search(r'ignoreUnknownKeys\s*=\s*false', kotlin), 'P4: Kotlin additive fields'
assert 'sealed interface FailedReason' in kotlin, 'P12: closed Kotlin refusals'
writer = kotlin.split('override fun writeTag(value: FailedReason)', 1)[1].split('\n}', 1)[0]
assert 'else' not in writer, 'P12: exhaustive typed FailedReason handling'
for frame in json.loads((root / 'fixtures/remote/server-v1.json').read_text()):
    def keys(value):
        if isinstance(value, dict):
            for key, item in value.items():
                yield key
                yield from keys(item)
        elif isinstance(value, list):
            for item in value:
                yield from keys(item)
    assert not set(keys(frame)) & {'run', 'link', 'epoch', 'incarnation', 'auth_session_id'}, 'P1: controller-visible identity'
print('Phase 0 architecture checks passed (P1/P3/P4/P5/P6/P8/P9).')
