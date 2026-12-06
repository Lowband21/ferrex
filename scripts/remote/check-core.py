#!/usr/bin/env python3
"""Architecture gate for ferrex-remote-core and the native clients that call it.

Wire behaviour is exercised by the Rust fixture tests and, through the generated
bindings, by Android's RemoteCoreFfiParityTest. This reads sources only, so it runs
before any build, and checks the shape those tests cannot see."""
import json
import pathlib
import re
import tomllib

root = pathlib.Path(__file__).resolve().parents[2]
crate = root / 'crates/ferrex-remote-core'
manifest = tomllib.loads((crate / 'Cargo.toml').read_text())
dependencies = manifest['dependencies']
optional = {name for name, spec in dependencies.items() if isinstance(spec, dict) and spec.get('optional')}
assert set(dependencies) - optional == {'serde', 'serde_json', 'uuid'}, 'P5: production dependencies'
assert optional == {'uniffi'} and manifest.get('features') == {'uniffi': ['dep:uniffi']}, 'P5: the FFI is opt-in and off by default'
assert 'ferrex-remote-core' in (root / 'Cargo.toml').read_text(), 'workspace registration'
sources = {path.relative_to(crate / 'src').as_posix(): path.read_text() for path in (crate / 'src').rglob('*.rs')}
assert re.search(r'#\[cfg\(feature = "uniffi"\)\]\s*pub mod foreign;', sources['lib.rs']), 'P5: foreign.rs builds only with the uniffi feature'
# UniFFI objects are Send + Sync and called from any host thread, so foreign.rs's handles
# lock their state, and it alone turns frames into bytes. The core neither locks nor encodes.
adapter_only = [r'\bMutex\b', r'\bserde_json\b']
for name, source in sources.items():
    for pattern in [r'\basync\b', r'\b(tokio|sqlx|SystemTime|Instant)\b', r'std::(fs|net|thread)',
                    r'deny_unknown_fields', r'serde\(other\)', r'auth_session_id|control_epoch|issued_at|incarnation',
                    *(adapter_only if name != 'foreign.rs' else [])]:
        assert not re.search(pattern, source), f'P1/P4/P5/P8/P12: banned source {pattern} in {name}'
wire = sources['wire.rs']
body = wire.split('pub enum ClientFrame {', 1)[1].split('\n}', 1)[0]
assert re.findall(r'^    (\w+)[ ({,]', body, re.M) == ['Hello', 'State', 'Intent', 'Result', 'Ping', 'Bye'], 'P3: exactly six client frame families'
outcome = wire.split('pub enum IntentOutcome {', 1)[1].split('\n}', 1)[0]
assert 'Done' in outcome and 'Failed' in outcome and 'Unknown' not in outcome, 'P6: definite outcomes'
assert 'pub struct OwnerRev(' in wire, 'P9: typed ownership'
reasons = wire.split('pub enum FailedReason {', 1)[1].split('\n}', 1)[0]
assert 'Timeout' in reasons and not re.search(r'^\s*(Unknown|Other)\b', reasons, re.M), 'P12: closed refusals'

# Android calls this crate through the bindings the presentation cdylib carries; it keeps no
# Kotlin copy of the protocol.
ffi = tomllib.loads((root / 'crates/ferrex-presentation-ffi/Cargo.toml').read_text())['dependencies']['ferrex-remote-core']
assert 'uniffi' in ffi.get('features', []), 'FFI: the native bindings link remote-core with its uniffi feature'
package = tomllib.loads((crate / 'uniffi.toml').read_text())['bindings']['kotlin']['package_name']
kept = re.findall(r'^-keep class ([\w.]+)\.\*\* ', (root / 'mobile/android/presentation-ffi/consumer-rules.pro').read_text(), re.M)
assert any(package == p or package.startswith(p + '.') for p in kept), f'FFI: R8 keeps {package} (JNA binds it by name)'
exported = set(re.findall(r'uniffi::(?:Record|Enum|Object|Error)\b[^\n]*\n(?:\s*(?:#\[|///)[^\n]*\n)*\s*pub (?:struct|enum) (\w+)',
                          '\n'.join(sources.values())))
assert {'ClientFrame', 'DeviceState', 'FailedReason', 'RemoteClientHandle'} <= exported, 'FFI: exported types found'
android = root / 'mobile/android/app/src/main/kotlin'
remote = {path.name: path.read_text() for path in (android / 'com/ferrex/android/core/remote').rglob('*.kt')}
assert any(f'import {package}.' in source for source in remote.values()), f'FFI: Android remote uses {package}'
declared = re.compile(r'^\s*(?:(?:internal|private|public|sealed|data|enum|abstract|open|value|inner)\s+)*(?:class|interface|object|typealias)\s+(\w+)', re.M)
for name, source in remote.items():
    assert 'kotlinx.serialization' not in source, f'FFI: {name} encodes or decodes frames itself'
    assert not set(declared.findall(source)) & exported, f'FFI: {name} redeclares {sorted(set(declared.findall(source)) & exported)}'
refusals = [match.group(1) for path in android.rglob('*.kt')
            for match in re.finditer(r'fun \w+\(\w+: FailedReason\)[^{=]*=\s*when\s*\([^)]*\)\s*\{(.*?)\n\}', path.read_text(), re.S)]
assert refusals and not any(re.search(r'^\s*else\s*->', body, re.M) for body in refusals), 'P12: Android names every FailedReason'

fixtures = sorted(path.name for path in (root / 'fixtures/remote').glob('*.json'))
rust_tests = '\n'.join(path.read_text() for path in (crate / 'tests').rglob('*.rs'))
parity = (root / 'mobile/android/app/src/test/kotlin/com/ferrex/remote/core/RemoteCoreFfiParityTest.kt').read_text()
assert len(fixtures) >= 3, 'P14: shared fixtures'
for name in fixtures:
    assert f'fixtures/remote/{name}' in rust_tests, f'P14: no ferrex-remote-core test replays {name}'
    assert f'"{name.removesuffix(".json")}"' in parity, f'P14: RemoteCoreFfiParityTest does not replay {name}'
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
print(f'Remote core architecture checks passed (P1/P3/P4/P5/P6/P8/P9/P12/P14, FFI): '
      f'{len(exported)} exported types, {len(remote)} Android remote sources, {len(fixtures)} fixtures on both sides.')
