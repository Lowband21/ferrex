"""Generate test-only serde JSON readers for the pinned UniFFI Swift records/enums.

This is deliberately not a second production protocol model. The actual generated
Swift types are the schema, every value crosses the real FFI, and unknown fixture
shapes fail. Updating UniFFI requires reviewing this narrow parser too.
"""
import re


def snake(name):
    return re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", name.strip("`")).lower()


def lookup(name, variant, key, source):
    # Older fixtures omit optional per-cut Resume protection, as does
    # serde when a progress row follows the standard percentage policy.
    if name == "ProgressRow" and key == "protectedEnding":
        return f'{source}["protected_ending"] ?? NSNumber(value: false)'
    # These fields predate the coordinate addition; serde has explicit defaults.
    if name == "EpisodeRow" or (name == "EffectResult" and variant == "nextUp"):
        if key in ("seasonNumber", "episodeNumber"):
            fallback = 1 if key == "seasonNumber" else 0
            return f'{source}["{snake(key)}"] ?? NSNumber(value: {fallback})'
    return f'field({source}, "{snake(key)}")'


def generate(bindings, destination):
    result = ['// Generated test-only JSON readers; never shipped in FerrexFoundation.',
              'import Foundation', 'import FerrexPresentationCore', 'import FerrexPresentationFfi']
    count = 0
    for module in ("FerrexPresentationCore", "FerrexPresentationFfi"):
        text = (bindings / (module + '.swift')).read_text()
        text = re.sub(r'/\*.*?\*/', '', text, flags=re.S)
        text = re.sub(r'^\s*///.*$', '', text, flags=re.M)
        for match in re.finditer(r'^public (?:indirect )?(struct|enum) (\w+)[^{\n]*\{', text, re.M):
            kind, name = match.groups()
            if name.startswith('FfiConverter'):
                continue
            body = text[match.end():]
            if kind == 'struct':
                body = body.split('public init(', 1)[0]
                fields = re.findall(r'public (?:let|var) (`?\w+`?): ([^\n]+)', body)
                if not fields:
                    raise ValueError(f'No fields parsed for {name}')
                args = ',\n'.join(f'            {key}: try decode({lookup(name, None, key, "json")})' for key, _ in fields)
                code = f'        let json = try object(value)\n        return {name}(\n{args}\n        )'
            else:
                body = body.split('\n}', 1)[0]
                # Variant field declarations are the only multiline case syntax in pinned UniFFI.
                clean = re.sub(r'\s+', ' ', body).strip()
                chunks = re.split(r'\bcase ', clean)[1:]
                if not chunks:
                    raise ValueError(f'No variants parsed for {name}')
                cases = []
                for chunk in chunks:
                    m = re.fullmatch(r'(`?\w+`?)(?:\((.*?)\))?(?:\s*=\s*[-\d]+)?\s*', chunk)
                    if not m:
                        raise ValueError(f'Unrecognized enum declaration {name}: {chunk[:100]}')
                    variant, raw_fields = m.groups()
                    fields = []
                    if raw_fields:
                        for field in raw_fields.split(','):
                            key, _type = field.strip().split(':', 1)
                            if not re.fullmatch(r'`?\w+`?', key):
                                raise ValueError(f'Unnamed enum field unsupported: {name}.{variant}')
                            fields.append(key)
                    args = ', '.join(f'{key}: try decode({lookup(name, variant, key, "payload")})' for key in fields)
                    expr = f'.{variant}({args})' if fields else f'.{variant}'
                    cases.append(f'        case "{snake(variant)}": return {expr}')
                code = ('        let (tag, payload) = try variant(value)\n        switch tag {\n' + '\n'.join(cases)
                        + f'\n        default: throw FixtureError.invalid("Unknown {name} variant: \\(tag)")\n        }}')
            result.append(f'extension {name}: FixtureDecodable {{\n    static func fixture(_ value: Any) throws -> Self {{\n{code}\n    }}\n}}')
            count += 1
    if count < 100:
        raise ValueError(f'Unexpectedly few generated fixture types: {count}')
    destination.write_text('\n\n'.join(result) + '\n')
    return count
