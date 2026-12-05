"""Verify an unsigned Release FerrexApp archive and write its bounded return set.

build.py release makes the Xcode archive; this module checks what Xcode actually
produced and packages it for signing outside the build. It never signs, installs,
uploads or publishes anything. The return set, written to a fresh directory:

  FerrexApp-unsigned.ipa   Payload/FerrexApp.app as a deterministic zip
  FerrexApp-dSYMs.zip      the archive's dSYMs as a deterministic zip
  FerrexApp.entitlements   the committed entitlements a signer starts from
  release-manifest.json    versions, Mach-O identities, signing order, file hashes

The manifest holds no timestamps or absolute paths. The zips use fixed entry
times, normalized modes and sorted names, so equal inputs give equal bytes.
Mach-O load commands are read directly rather than parsed from tool output.
Runs under Xcode's provisioned Python 3.9 on the Apple worker.
"""
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import stat
import struct
import uuid
import zipfile

SCHEMA = "ferrex-ios-release/1"
DEPLOYMENT_TARGET = (17, 0, 0)
# Everything returned from the worker for one release; see the release-chain design.
RETURN_LIMIT = 2 * 2**30
ZIP_TIME = (1980, 1, 1, 0, 0, 0)
IPA = "FerrexApp-unsigned.ipa"
DSYMS = "FerrexApp-dSYMs.zip"
ENTITLEMENTS = "FerrexApp.entitlements"
MANIFEST = "release-manifest.json"
# CFBundleShortVersionString takes at most three integers: no pre-release text.
VERSION = re.compile(r"(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})")
MAX_VERSION_CODE = 2**31 - 1
VLCKIT = "VLCKit"
VLCKIT_PIN = re.compile(r'\.binaryTarget\(name: "VLCKit",\s*url: "(https://[^"]+)",\s*checksum: "([0-9a-f]{64})"\)')

MH_MAGIC, MH_MAGIC_64 = 0xFEEDFACE, 0xFEEDFACF
FAT_MAGIC, FAT_MAGIC_64 = 0xCAFEBABE, 0xCAFEBABF
CPU_TYPE_ARM64 = 0x0100000C
ARM64_SUBTYPES = {0: "arm64", 1: "arm64", 2: "arm64e"}
LC_UUID, LC_CODE_SIGNATURE, LC_VERSION_MIN_IPHONEOS, LC_BUILD_VERSION = 0x1B, 0x1D, 0x25, 0x32
LC_ID_DYLIB, LC_RPATH = 0x0D, 0x8000001C
LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB = 0x0C, 0x80000018, 0x8000001F
LC_LAZY_LOAD_DYLIB, LC_LOAD_UPWARD_DYLIB = 0x20, 0x80000023
STRONG_DYLIB_COMMANDS = (LC_LOAD_DYLIB, LC_REEXPORT_DYLIB, LC_LOAD_UPWARD_DYLIB)
WEAK_DYLIB_COMMANDS = (LC_LOAD_WEAK_DYLIB, LC_LAZY_LOAD_DYLIB)
PLATFORMS = {1: "macos", 2: "ios", 3: "tvos", 4: "watchos", 6: "maccatalyst", 7: "iossimulator",
             8: "tvossimulator", 9: "watchossimulator", 11: "visionos", 12: "visionossimulator"}
FILETYPES = {1: "object", 2: "execute", 6: "dylib", 8: "bundle", 10: "dsym"}
SYSTEM_PREFIXES = ("/usr/lib/", "/System/Library/")
# Code-signing blobs (big-endian): embedded SuperBlob, CodeDirectory, CMS wrapper.
CSMAGIC_EMBEDDED_SIGNATURE, CSMAGIC_CODEDIRECTORY, CSMAGIC_BLOBWRAPPER = 0xFADE0CC0, 0xFADE0C02, 0xFADE0B01
CSSLOT_CODEDIRECTORY, CSSLOT_SIGNATURESLOT = 0, 0x10000
CS_ADHOC, CS_LINKER_SIGNED = 0x2, 0x20000


class ReleaseError(SystemExit):
    """A built product that must not be returned as a release candidate."""

    def __init__(self, message):
        super().__init__("release: " + message)


def release_version(version, code):
    """(CFBundleShortVersionString, CFBundleVersion integer) from the queue's version and code."""
    if not isinstance(version, str) or not VERSION.fullmatch(version):
        raise ValueError(f"release version must be the queue's plain X.Y.Z version, not {version!r}")
    text = str(code)
    if not re.fullmatch(r"[1-9][0-9]{0,9}", text) or int(text) > MAX_VERSION_CODE:
        raise ValueError(f"release version code must be an integer from 1 to {MAX_VERSION_CODE}, not {code!r}")
    return version, int(text)


def _version(value):
    return (value >> 16, (value >> 8) & 0xFF, value & 0xFF)


def _version_text(parts):
    return ".".join(map(str, parts[:2] if parts[2] == 0 else parts))


def _plist_version(text):
    if not isinstance(text, str) or not re.fullmatch(r"[0-9]+(\.[0-9]+){0,2}", text):
        return None
    parts = [int(part) for part in text.split(".")]
    return tuple(parts + [0] * (3 - len(parts)))


def _read(data, fmt, offset, limit):
    if offset < 0 or offset + struct.calcsize(fmt) > limit:
        raise ReleaseError("malformed Mach-O: a structure lies outside its slice")
    return struct.unpack_from(fmt, data, offset)


def _cstring(data, start, limit):
    end = data.find(b"\0", start, limit)
    if start >= limit or end < 0:
        raise ReleaseError("malformed Mach-O: unterminated load command string")
    return data[start:end].decode("utf-8", "strict")


def _signature(data, start, size, limit):
    """unsigned, linker-adhoc, adhoc, certificate or unknown, from the embedded SuperBlob."""
    end = start + size
    if size < 12 or end > limit:
        raise ReleaseError("malformed Mach-O: code signature lies outside its slice")
    magic, _, count = _read(data, ">III", start, end)
    if magic != CSMAGIC_EMBEDDED_SIGNATURE or count > 64:
        return "unknown"
    flags = None
    for index in range(count):
        kind, offset = _read(data, ">II", start + 12 + 8 * index, end)
        blob_magic, length = _read(data, ">II", start + offset, end)
        if kind == CSSLOT_CODEDIRECTORY and blob_magic == CSMAGIC_CODEDIRECTORY:
            flags = _read(data, ">I", start + offset + 12, end)[0]
        elif kind == CSSLOT_SIGNATURESLOT and blob_magic == CSMAGIC_BLOBWRAPPER and length > 8:
            return "certificate"
    if flags is None:
        return "unknown"
    if flags & CS_LINKER_SIGNED:
        return "linker-adhoc"
    return "adhoc" if flags & CS_ADHOC else "unknown"


def _slice(data, offset, size):
    limit = offset + size
    magic = _read(data, "<I", offset, limit)[0]
    if magic not in (MH_MAGIC, MH_MAGIC_64):
        raise ReleaseError("malformed Mach-O: a slice is not a little-endian Mach-O image")
    cputype, cpusubtype, filetype, ncmds, sizeofcmds = _read(data, "<iIIII", offset + 4, limit)
    position = offset + (32 if magic == MH_MAGIC_64 else 28)
    end = position + sizeofcmds
    if end > limit or ncmds > 4096:
        raise ReleaseError("malformed Mach-O: load commands exceed their slice")
    info = {"cputype": cputype, "cpusubtype": cpusubtype & 0x00FFFFFF, "bits": 64 if magic == MH_MAGIC_64 else 32,
            "filetype": FILETYPES.get(filetype, str(filetype)), "uuid": None, "platform": None, "minos": None,
            "sdk": None, "install_name": None, "dylibs": [], "weak_dylibs": [], "rpaths": [], "signature": "unsigned"}
    for _ in range(ncmds):
        cmd, cmdsize = _read(data, "<II", position, end)
        if cmdsize < 8 or position + cmdsize > end:
            raise ReleaseError("malformed Mach-O: invalid load command size")
        stop = position + cmdsize
        if cmd == LC_UUID:
            info["uuid"] = str(uuid.UUID(bytes=_read(data, "16s", position + 8, stop)[0])).upper()
        elif cmd == LC_BUILD_VERSION:
            kind, minos, sdk = _read(data, "<III", position + 8, stop)
            info.update(platform=PLATFORMS.get(kind, str(kind)), minos=_version(minos), sdk=_version(sdk))
        elif cmd == LC_VERSION_MIN_IPHONEOS:
            minos, sdk = _read(data, "<II", position + 8, stop)
            info.update(platform="ios", minos=_version(minos), sdk=_version(sdk))
        elif cmd in STRONG_DYLIB_COMMANDS + WEAK_DYLIB_COMMANDS + (LC_ID_DYLIB,):
            name = _cstring(data, position + _read(data, "<I", position + 8, stop)[0], stop)
            if cmd == LC_ID_DYLIB:
                info["install_name"] = name
            else:
                info["weak_dylibs" if cmd in WEAK_DYLIB_COMMANDS else "dylibs"].append(name)
        elif cmd == LC_RPATH:
            info["rpaths"].append(_cstring(data, position + _read(data, "<I", position + 8, stop)[0], stop))
        elif cmd == LC_CODE_SIGNATURE:
            dataoff, datasize = _read(data, "<II", position + 8, stop)
            info["signature"] = _signature(data, offset + dataoff, datasize, limit)
        position = stop
    return info


def macho(data):
    """Slices of a Mach-O or universal file, or None for any other file."""
    if len(data) < 8:
        return None
    if struct.unpack_from(">I", data)[0] in (FAT_MAGIC, FAT_MAGIC_64):
        wide = struct.unpack_from(">I", data)[0] == FAT_MAGIC_64
        count = struct.unpack_from(">I", data, 4)[0]
        if not 1 <= count <= 32:
            raise ReleaseError("malformed universal Mach-O header")
        slices = []
        for index in range(count):
            if wide:
                _, _, offset, size, _, _ = _read(data, ">iIQQII", 8 + 32 * index, len(data))
            else:
                _, _, offset, size, _ = _read(data, ">iIIII", 8 + 20 * index, len(data))
            if offset + size > len(data):
                raise ReleaseError("malformed universal Mach-O: a slice lies outside the file")
            slices.append(_slice(data, offset, size))
        return slices
    if struct.unpack_from("<I", data)[0] in (MH_MAGIC, MH_MAGIC_64):
        return [_slice(data, 0, len(data))]
    return None


def _sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def _plist(path, what):
    try:
        value = plistlib.loads(path.read_bytes())
    except (OSError, ValueError, plistlib.InvalidFileException) as error:
        raise ReleaseError(f"{what} is missing or not a property list ({error})") from None
    if not isinstance(value, dict):
        raise ReleaseError(f"{what} is not a dictionary")
    return value


def _walk(root):
    """Every directory and file below root, by POSIX relative path; links are refused."""
    entries = []
    for path in root.rglob("*"):
        relative = path.relative_to(root).as_posix()
        if path.is_symlink():
            raise ReleaseError(f"{root.name}/{relative} is a symbolic link; iOS bundles must not contain links")
        if not path.is_dir() and not path.is_file():
            raise ReleaseError(f"{root.name}/{relative} is not a regular file or directory")
        entries.append((relative, path))
    return sorted(entries)


def _mode(path):
    return 0o755 if path.stat().st_mode & 0o111 else 0o644


def deterministic_zip(root, prefix, destination):
    """Zip a tree under an archive prefix with fixed times, normalized modes and sorted names."""
    names = []
    parts = [part for part in prefix.split("/") if part]
    for index in range(len(parts)):
        names.append(("/".join(parts[:index + 1]) + "/", None))
    base = "/".join(parts) + "/" if parts else ""
    for relative, path in _walk(root):
        names.append((base + relative + ("/" if path.is_dir() else ""), None if path.is_dir() else path))
    with zipfile.ZipFile(destination, "x", compression=zipfile.ZIP_DEFLATED) as archive:
        for name, path in sorted(names):
            info = zipfile.ZipInfo(name, date_time=ZIP_TIME)
            info.create_system = 3
            if path is None:
                info.external_attr = ((stat.S_IFDIR | 0o755) << 16) | 0x10
                info.compress_type = zipfile.ZIP_STORED
                archive.writestr(info, b"")
                continue
            info.external_attr = (stat.S_IFREG | _mode(path)) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            with path.open("rb") as source, archive.open(info, "w", force_zip64=path.stat().st_size >= 2**31) as sink:
                shutil.copyfileobj(source, sink, 1 << 20)
    return {"sha256": _sha256(destination), "bytes": destination.stat().st_size}


def _expect(info, key, expected, what):
    if info.get(key) != expected:
        raise ReleaseError(f"{what} {key} is {info.get(key)!r}, expected {expected!r}")


def _resolve(reference, binary, rpaths, app, executable_dir):
    """The app-relative file a dylib reference loads, 'system', or None when unresolvable."""
    if reference.startswith(SYSTEM_PREFIXES):
        return "system"
    loader = binary.parent

    def expand(path):
        if path.startswith("@executable_path/") or path == "@executable_path":
            return executable_dir / path[len("@executable_path/"):]
        if path.startswith("@loader_path/") or path == "@loader_path":
            return loader / path[len("@loader_path/"):]
        return None

    if reference.startswith("@rpath/"):
        tail = reference[len("@rpath/"):]
        candidates = [expand(rpath) for rpath in rpaths]
        candidates = [base / tail for base in candidates if base is not None]
        # Only Swift runtime libraries may come from a system runpath (/usr/lib/swift).
        system_rpath = (re.fullmatch(r"libswift[A-Za-z0-9_]*\.dylib", tail) is not None and
                        any(rpath.startswith(SYSTEM_PREFIXES) for rpath in rpaths))
    else:
        candidates, system_rpath = [expand(reference)], False
    for candidate in candidates:
        if candidate is None:
            continue
        resolved = Path(os.path.normpath(str(candidate)))
        if (resolved == app or app in resolved.parents) and resolved.is_file():
            return resolved.relative_to(app).as_posix()
    return "system" if system_rpath else None


def inspect_app(app, *, version, code, bundle_id, product):
    """Check the archived app and describe every file, Mach-O and embedded framework."""
    info = _plist(app / "Info.plist", "the app Info.plist")
    expectations = {"CFBundleShortVersionString": version, "CFBundleVersion": str(code),
                    "CFBundleIdentifier": bundle_id, "CFBundleExecutable": product,
                    "MinimumOSVersion": _version_text(DEPLOYMENT_TARGET), "UIDeviceFamily": [1],
                    "CFBundleSupportedPlatforms": ["iPhoneOS"], "DTPlatformName": "iphoneos"}
    for key, expected in expectations.items():
        _expect(info, key, expected, "the app")
    for forbidden in ("embedded.mobileprovision", "_CodeSignature"):
        if (app / forbidden).exists():
            raise ReleaseError(f"the unsigned app contains {forbidden}")
    files, binaries, directories = {}, {}, []
    for relative, path in _walk(app):
        if path.is_dir():
            directories.append(relative)
            continue
        if path.name == "embedded.mobileprovision":
            raise ReleaseError(f"the unsigned app contains {relative}")
        with path.open("rb") as source:
            head = source.read(8)
        slices = None
        if len(head) >= 4 and (struct.unpack_from(">I", head)[0] in (FAT_MAGIC, FAT_MAGIC_64) or
                               struct.unpack_from("<I", head)[0] in (MH_MAGIC, MH_MAGIC_64)):
            slices = macho(path.read_bytes())
        files[relative] = {"sha256": _sha256(path), "bytes": path.stat().st_size, "mode": format(_mode(path), "o")}
        if slices is not None:
            binaries[relative] = slices
    if product not in binaries:
        raise ReleaseError(f"the app has no {product} Mach-O executable")
    archs = {}
    for relative, slices in sorted(binaries.items()):
        archs[relative] = [ARM64_SUBTYPES.get(image["cpusubtype"], "other") if image["cputype"] == CPU_TYPE_ARM64
                           and image["bits"] == 64 else "other" for image in slices]
        # Toolchain dylibs may also carry arm64e; the device runs the arm64 slice.
        if "other" in archs[relative] or archs[relative].count("arm64") != 1:
            raise ReleaseError(f"{relative} must hold one arm64 slice and only arm64 iOS-device slices, "
                               f"found {archs[relative]}")
        for image in slices:
            if image["filetype"] not in ("execute", "dylib", "bundle"):
                continue
            if image["platform"] != "ios":
                raise ReleaseError(f"{relative} is built for {image['platform']}, not an iOS device")
            if image["minos"] is None or image["minos"] > DEPLOYMENT_TARGET:
                raise ReleaseError(f"{relative} requires iOS {_version_text(image['minos'] or (0, 0, 0))}, "
                                   f"above the app's {_version_text(DEPLOYMENT_TARGET)} minimum")
        # From here on, each binary is described by the slice the device loads.
        binaries[relative] = [slices[archs[relative].index("arm64")]]
    executable = binaries[product][0]
    if (archs[product] != ["arm64"] or executable["filetype"] != "execute" or
            executable["minos"] != DEPLOYMENT_TARGET or not executable["uuid"]):
        raise ReleaseError(f"{product} must be a single-slice arm64 iOS {_version_text(DEPLOYMENT_TARGET)} "
                           "executable with a UUID")
    if executable["signature"] == "certificate":
        raise ReleaseError(f"{product} carries a certificate signature; the release build must not sign")

    unresolved = []
    links = {}
    for relative, slices in sorted(binaries.items()):
        image = slices[0]
        if image["filetype"] not in ("execute", "dylib", "bundle"):
            continue
        resolved = {}
        for reference in image["dylibs"] + image["weak_dylibs"]:
            target = _resolve(reference, app / relative, image["rpaths"], app, app)
            if target is None and reference in image["dylibs"]:
                unresolved.append(f"{relative} -> {reference}")
            resolved[reference] = target
        links[relative] = resolved
    if unresolved:
        raise ReleaseError("strong dylib references not embedded in the app: " + ", ".join(unresolved))

    frameworks = {}
    for bundle in sorted((app / "Frameworks").glob("*.framework")) if (app / "Frameworks").is_dir() else []:
        plist = _plist(bundle / "Info.plist", f"Frameworks/{bundle.name}/Info.plist")
        name = plist.get("CFBundleExecutable")
        binary = f"Frameworks/{bundle.name}/{name}"
        if not isinstance(name, str) or binary not in binaries:
            raise ReleaseError(f"Frameworks/{bundle.name} has no Mach-O executable named by its Info.plist")
        minimum = plist.get("MinimumOSVersion")
        if minimum is not None and (_plist_version(minimum) is None or _plist_version(minimum) > DEPLOYMENT_TARGET):
            raise ReleaseError(f"Frameworks/{bundle.name} declares MinimumOSVersion {minimum!r}, "
                               f"above the app's {_version_text(DEPLOYMENT_TARGET)} minimum")
        image = binaries[binary][0]
        frameworks[bundle.name] = {
            "binary": binary, "sha256": files[binary]["sha256"], "uuid": image["uuid"],
            "filetype": image["filetype"], "install_name": image["install_name"],
            "minos": _version_text(image["minos"]), "sdk": _version_text(image["sdk"] or (0, 0, 0)),
            "signature": image["signature"], "loaded_by": sorted(r for r, refs in links.items() if binary in refs.values()),
            "info": {key: plist.get(key) for key in ("CFBundleIdentifier", "CFBundleShortVersionString",
                                                     "CFBundleVersion", "MinimumOSVersion")},
        }

    # VLCKit is the LGPL local playback engine: one dynamic device framework,
    # embedded once, loaded by the app itself through its own runpath.
    vlckit = f"{VLCKIT}.framework"
    copies = [relative for relative in directories if relative.rsplit("/", 1)[-1] == vlckit]
    if copies != [f"Frameworks/{vlckit}"]:
        raise ReleaseError(f"{vlckit} must be embedded exactly once at Frameworks/{vlckit}, found {copies}")
    if frameworks[vlckit]["filetype"] != "dylib":
        raise ReleaseError(f"{vlckit} must be a dynamic framework")
    if links[product].get(f"@rpath/{vlckit}/{VLCKIT}") != f"Frameworks/{vlckit}/{VLCKIT}":
        raise ReleaseError(f"{product} does not load the embedded {vlckit} through @rpath")

    # Inside-out order for a signer: every nested code bundle or loose Mach-O, then the app.
    nested = set()
    for relative in binaries:
        if relative == product:
            continue
        parts = relative.split("/")
        bundle = next((index for index, part in enumerate(parts[:-1])
                       if part.endswith((".framework", ".appex", ".bundle", ".xctest"))), None)
        nested.add("/".join(parts[:bundle + 1]) if bundle is not None else relative)
    order = sorted(nested, key=lambda item: (-item.count("/"), item)) + ["."]

    tree = hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return {
        "info": {key: info.get(key) for key in sorted(set(expectations) | {"CFBundleDisplayName", "DTSDKName",
                                                                            "DTXcode", "DTXcodeBuild"})},
        "executable": {"path": product, "uuid": executable["uuid"], "minos": _version_text(executable["minos"]),
                       "sdk": _version_text(executable["sdk"] or (0, 0, 0)), "signature": executable["signature"],
                       "rpaths": executable["rpaths"], "links": links[product]},
        "frameworks": frameworks,
        "macho": {relative: {"uuid": slices[0]["uuid"], "filetype": slices[0]["filetype"], "archs": archs[relative],
                             "signature": slices[0]["signature"]} for relative, slices in sorted(binaries.items())},
        "signing_order": order,
        "files": files,
        "tree_sha256": tree,
    }


def inspect_dsyms(dsyms, app_summary):
    """Map archived dSYMs to app binaries by UUID; the executable's must be present."""
    found = {}
    for bundle in sorted(dsyms.glob("*.dSYM")) if dsyms.is_dir() else []:
        dwarf = bundle / "Contents/Resources/DWARF"
        for path in sorted(dwarf.iterdir()) if dwarf.is_dir() else []:
            slices = macho(path.read_bytes()) if path.is_file() else None
            for image in slices or []:
                if image["uuid"]:
                    found[image["uuid"]] = f"{bundle.name}/Contents/Resources/DWARF/{path.name}"
    matched = {relative: found.get(image["uuid"]) for relative, image in app_summary["macho"].items()}
    executable = app_summary["executable"]["path"]
    if not matched.get(executable):
        raise ReleaseError(f"no archived dSYM matches {executable} UUID {app_summary['executable']['uuid']}")
    return {"by_binary": matched, "bundles": sorted(bundle.name for bundle in dsyms.glob("*.dSYM"))}


def package(archive, destination, *, commit, version, code, bundle_id, product, entitlements,
            package_manifest, tools):
    """Verify an unsigned .xcarchive and write the return set; returns the manifest."""
    version, code = release_version(version, code)
    archive_info = _plist(archive / "Info.plist", "the archive Info.plist")
    application = f"Applications/{product}.app"
    # An iOS app archive describes its app; a generic one (another target installed
    # products too) does not, but its app is still the one checked below.
    properties = archive_info.get("ApplicationProperties")
    if isinstance(properties, dict):
        for key, expected in (("ApplicationPath", application), ("CFBundleIdentifier", bundle_id),
                              ("CFBundleShortVersionString", version), ("CFBundleVersion", str(code))):
            _expect(properties, key, expected, "the archive")
    products = sorted(path.relative_to(archive / "Products").as_posix()
                      for path in (archive / "Products").glob("*/*")) if (archive / "Products").is_dir() else []
    app = archive / "Products" / application
    summary = inspect_app(app, version=version, code=code, bundle_id=bundle_id, product=product)
    dsyms = inspect_dsyms(archive / "dSYMs", summary)
    rights = _plist(entitlements, "the committed entitlements")
    pin = VLCKIT_PIN.search(package_manifest)
    if pin is None:
        raise ReleaseError("Package.swift has no pinned VLCKit binary target")

    destination.mkdir(parents=True, exist_ok=False)
    artifacts = {IPA: deterministic_zip(app, f"Payload/{product}.app", destination / IPA),
                 DSYMS: deterministic_zip(archive / "dSYMs", "", destination / DSYMS)}
    (destination / ENTITLEMENTS).write_bytes(plistlib.dumps(rights, fmt=plistlib.FMT_XML, sort_keys=True))
    artifacts[ENTITLEMENTS] = {"sha256": _sha256(destination / ENTITLEMENTS),
                               "bytes": (destination / ENTITLEMENTS).stat().st_size}
    total = sum(item["bytes"] for item in artifacts.values())
    if total > RETURN_LIMIT:
        raise ReleaseError(f"the return set is {total} bytes, above the {RETURN_LIMIT}-byte bound")
    manifest = {
        "schema": SCHEMA, "commit": commit, "product": product, "version": version, "version_code": code,
        "bundle_id": bundle_id, "bundle_id_placeholder": bundle_id.endswith(".placeholder"),
        "configuration": "Release", "platform": "iphoneos", "architectures": ["arm64"],
        "archive": {"kind": "ios-app" if isinstance(properties, dict) else "generic", "products": products},
        "deployment_target": _version_text(DEPLOYMENT_TARGET),
        "signed": False, "signing": {"required": True, "order": summary["signing_order"],
                                     "entitlements": ENTITLEMENTS, "entitlements_committed": rights},
        "artifacts": artifacts, "return_bytes": total, "return_limit": RETURN_LIMIT,
        "app": {key: summary[key] for key in ("info", "executable", "frameworks", "macho", "tree_sha256", "files")},
        "dsyms": dsyms,
        "third_party": {VLCKIT: {"url": pin[1], "checksum": pin[2], "license": "LGPL-2.1-or-later",
                                 "source": "https://code.videolan.org/videolan/VLCKit",
                                 "embedded": summary["frameworks"][f"{VLCKIT}.framework"]["binary"]}},
        "tools": dict(tools, python=platform.python_version()),
    }
    (destination / MANIFEST).write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    return manifest
