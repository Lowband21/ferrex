"""Release archive verification and packaging, on synthetic Mach-O archives (runs on Linux)."""
import datetime
import json
import os
from pathlib import Path
import plistlib
import shutil
import struct
import tempfile
import unittest
import uuid
import zipfile

import release_archive as ra

BUNDLE = "org.ferrex.client.placeholder"
EXECUTABLE_UUID = uuid.UUID(int=0x1111).bytes
VLCKIT_UUID = uuid.UUID(int=0x2222).bytes
PACKAGE_SWIFT = (Path(__file__).resolve().parents[1] / "Package.swift").read_text()


def _command(cmd, body):
    size = 8 + len(body)
    return struct.pack("<II", cmd, size + (-size) % 8) + body + b"\0" * ((-size) % 8)


def _dylib(cmd, name):
    return _command(cmd, struct.pack("<IIII", 24, 0, 0x10000, 0x10000) + name.encode() + b"\0")


def superblob(flags, certificate=False):
    blobs = [(ra.CSSLOT_CODEDIRECTORY, struct.pack(">IIII", ra.CSMAGIC_CODEDIRECTORY, 44, 0x20400, flags) + bytes(28))]
    if certificate:
        blobs.append((ra.CSSLOT_SIGNATURESLOT, struct.pack(">II", ra.CSMAGIC_BLOBWRAPPER, 12) + b"cert"))
    offset, index, payload = 12 + 8 * len(blobs), b"", b""
    for kind, blob in blobs:
        index += struct.pack(">II", kind, offset)
        payload += blob
        offset += len(blob)
    return struct.pack(">III", ra.CSMAGIC_EMBEDDED_SIGNATURE, offset, len(blobs)) + index + payload


def image(filetype, identity, *, platform=2, minos=(17, 0, 0), install=None, dylibs=(), weak=(), rpaths=(),
          signature=None, cputype=ra.CPU_TYPE_ARM64, subtype=0):
    def version(parts):
        return (parts[0] << 16) | (parts[1] << 8) | parts[2]

    commands = [_command(ra.LC_UUID, identity),
                _command(ra.LC_BUILD_VERSION, struct.pack("<IIII", platform, version(minos), version((26, 2, 0)), 0))]
    commands += [_dylib(ra.LC_ID_DYLIB, install)] if install else []
    commands += [_dylib(ra.LC_LOAD_DYLIB, name) for name in dylibs]
    commands += [_dylib(ra.LC_LOAD_WEAK_DYLIB, name) for name in weak]
    commands += [_command(ra.LC_RPATH, struct.pack("<I", 12) + path.encode() + b"\0") for path in rpaths]
    size = sum(map(len, commands)) + (16 if signature else 0)
    if signature:
        commands.append(_command(ra.LC_CODE_SIGNATURE, struct.pack("<II", 32 + size, len(signature))))
    header = struct.pack("<IiIIIIII", ra.MH_MAGIC_64, cputype, subtype, filetype, len(commands), size, 0, 0)
    return header + b"".join(commands) + (signature or b"")


def universal(*slices):
    header = struct.pack(">II", ra.FAT_MAGIC, len(slices))
    offset, table, body = 4096, b"", b""
    for data in slices:
        table += struct.pack(">iIIII", struct.unpack_from("<i", data, 4)[0], 0, offset, len(data), 12)
        body += data + bytes((-len(data)) % 4096)
        offset += len(data) + (-len(data)) % 4096
    return header + table + bytes(4096 - len(header) - len(table)) + body


def plist(path, value, binary=True):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(plistlib.dumps(value, fmt=plistlib.FMT_BINARY if binary else plistlib.FMT_XML))


def archive(root, version="0.46.0", code=47):
    """A minimal unsigned FerrexApp.xcarchive as Xcode lays it out."""
    archive = root / "FerrexApp.xcarchive"
    app = archive / "Products/Applications/FerrexApp.app"
    plist(app / "Info.plist", {
        "CFBundleShortVersionString": version, "CFBundleVersion": str(code), "CFBundleIdentifier": BUNDLE,
        "CFBundleExecutable": "FerrexApp", "MinimumOSVersion": "17.0", "UIDeviceFamily": [1],
        "CFBundleSupportedPlatforms": ["iPhoneOS"], "DTPlatformName": "iphoneos", "CFBundleDisplayName": "Ferrex"})
    (app / "FerrexApp").write_bytes(image(2, EXECUTABLE_UUID, rpaths=["/usr/lib/swift", "@executable_path/Frameworks"],
                                          dylibs=["/usr/lib/libSystem.B.dylib", "/usr/lib/swift/libswiftCore.dylib",
                                                  "@rpath/VLCKit.framework/VLCKit"],
                                          signature=superblob(ra.CS_ADHOC | ra.CS_LINKER_SIGNED)))
    (app / "FerrexApp").chmod(0o755)
    framework = app / "Frameworks/VLCKit.framework"
    plist(framework / "Info.plist", {"CFBundleExecutable": "VLCKit", "CFBundleIdentifier": "org.videolan.vlckit",
                                     "MinimumOSVersion": "15.0"})
    (framework / "VLCKit").write_bytes(image(6, VLCKIT_UUID, minos=(15, 0, 0), install="@rpath/VLCKit.framework/VLCKit",
                                             dylibs=["/usr/lib/libSystem.B.dylib",
                                                     "/System/Library/Frameworks/Foundation.framework/Foundation"]))
    (framework / "VLCKit").chmod(0o755)
    plist(app / "FerrexApple_FerrexFoundation.bundle/PrivacyInfo.xcprivacy", {"NSPrivacyTracking": False}, binary=False)
    (app / "Assets.car").write_bytes(b"compiled assets")
    dsym = archive / "dSYMs/FerrexApp.app.dSYM/Contents"
    plist(dsym / "Info.plist", {"CFBundleIdentifier": "com.apple.xcode.dsym." + BUNDLE}, binary=False)
    (dsym / "Resources/DWARF").mkdir(parents=True)
    (dsym / "Resources/DWARF/FerrexApp").write_bytes(image(10, EXECUTABLE_UUID))
    plist(archive / "Info.plist", {"ArchiveVersion": 2, "CreationDate": datetime.datetime(2026, 12, 5, 3, 0),
                                   "ApplicationProperties": {
                                       "ApplicationPath": "Applications/FerrexApp.app", "CFBundleIdentifier": BUNDLE,
                                       "CFBundleShortVersionString": version, "CFBundleVersion": str(code)}})
    plist(root / "FerrexApp.entitlements", {}, binary=False)
    return archive


def package(root, archive, name="release", **overrides):
    arguments = dict(commit="a" * 40, version="0.46.0", code=47, bundle_id=BUNDLE, product="FerrexApp",
                     entitlements=root / "FerrexApp.entitlements", package_manifest=PACKAGE_SWIFT,
                     tools={"xcode": "Xcode 26.2\nBuild version 17C52"})
    arguments.update(overrides)
    return ra.package(archive, root / name, **arguments)


class ReleaseVersionTests(unittest.TestCase):
    def test_versions_follow_the_queue_and_refuse_what_ios_cannot_carry(self):
        self.assertEqual(ra.release_version("0.46.0", "47"), ("0.46.0", 47))
        self.assertEqual(ra.release_version("12.0.3", 2**31 - 1), ("12.0.3", 2**31 - 1))
        for version in ("v0.46.0", "0.46", "0.46.0-rc.1", "0.46.0+build", "01.2.3", "1.2.3.4", None):
            with self.subTest(version=version), self.assertRaises(ValueError):
                ra.release_version(version, 47)
        for code in ("0", "-1", "47.1", "abc", 2**31, None):
            with self.subTest(code=code), self.assertRaises(ValueError):
                ra.release_version("0.46.0", code)


class MachOTests(unittest.TestCase):
    def test_reads_identity_links_and_signature_kind(self):
        data = image(6, VLCKIT_UUID, minos=(15, 0, 0), install="@rpath/X.framework/X", dylibs=["/usr/lib/libz.1.dylib"],
                     weak=["@rpath/libswiftCompatibilitySpan.dylib"], rpaths=["@loader_path/Frameworks"],
                     signature=superblob(ra.CS_ADHOC | ra.CS_LINKER_SIGNED))
        [slice_] = ra.macho(data)
        self.assertEqual((slice_["filetype"], slice_["platform"], slice_["minos"]), ("dylib", "ios", (15, 0, 0)))
        self.assertEqual(slice_["uuid"], str(uuid.UUID(bytes=VLCKIT_UUID)).upper())
        self.assertEqual(slice_["install_name"], "@rpath/X.framework/X")
        self.assertEqual((slice_["dylibs"], slice_["weak_dylibs"], slice_["rpaths"]),
                         (["/usr/lib/libz.1.dylib"], ["@rpath/libswiftCompatibilitySpan.dylib"], ["@loader_path/Frameworks"]))
        self.assertEqual(slice_["signature"], "linker-adhoc")
        self.assertEqual(ra.macho(image(2, EXECUTABLE_UUID))[0]["signature"], "unsigned")
        self.assertEqual(ra.macho(image(2, EXECUTABLE_UUID, signature=superblob(ra.CS_ADHOC)))[0]["signature"], "adhoc")
        self.assertEqual(ra.macho(image(2, EXECUTABLE_UUID, signature=superblob(0, certificate=True)))[0]["signature"],
                         "certificate")
        fat = ra.macho(universal(image(2, EXECUTABLE_UUID), image(2, VLCKIT_UUID, platform=7)))
        self.assertEqual([s["platform"] for s in fat], ["ios", "iossimulator"])
        self.assertEqual(ra.macho(universal(image(6, VLCKIT_UUID), image(6, EXECUTABLE_UUID, subtype=2)))[1]["cpusubtype"], 2)
        self.assertIsNone(ra.macho(b"compiled assets"))
        with self.assertRaises(ra.ReleaseError):
            ra.macho(image(2, EXECUTABLE_UUID)[:40])


class PackageTests(unittest.TestCase):
    def test_return_set_is_deterministic_and_describes_the_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            built = archive(root)
            first = package(root, built, "first")
            for path in built.rglob("*"):
                os.utime(path, (1_900_000_000, 1_900_000_000))  # build times must not reach the return set
            second = package(root, built, "second")
            names = sorted(p.name for p in (root / "first").iterdir())
            self.assertEqual(names, sorted([ra.IPA, ra.DSYMS, ra.ENTITLEMENTS, ra.MANIFEST]))
            for name in names:
                self.assertEqual((root / "first" / name).read_bytes(), (root / "second" / name).read_bytes(), name)
            self.assertEqual(first, second)
            self.assertEqual(json.loads((root / "first" / ra.MANIFEST).read_text()), first)

            self.assertEqual((first["version"], first["version_code"], first["signed"]), ("0.46.0", 47, False))
            self.assertTrue(first["bundle_id_placeholder"])
            self.assertEqual(first["archive"]["kind"], "ios-app")
            self.assertEqual(first["signing"]["order"], ["Frameworks/VLCKit.framework", "."])
            vlckit = first["app"]["frameworks"]["VLCKit.framework"]
            self.assertEqual((vlckit["loaded_by"], vlckit["minos"], vlckit["signature"]), (["FerrexApp"], "15.0", "unsigned"))
            self.assertEqual(first["app"]["executable"]["links"]["@rpath/VLCKit.framework/VLCKit"],
                             "Frameworks/VLCKit.framework/VLCKit")
            self.assertEqual(first["app"]["executable"]["links"]["/usr/lib/swift/libswiftCore.dylib"], "system")
            self.assertEqual(first["dsyms"]["by_binary"], {
                "FerrexApp": "FerrexApp.app.dSYM/Contents/Resources/DWARF/FerrexApp",
                "Frameworks/VLCKit.framework/VLCKit": None})
            self.assertTrue(first["third_party"]["VLCKit"]["url"].startswith("https://download.videolan.org/"))
            self.assertEqual(len(first["third_party"]["VLCKit"]["checksum"]), 64)
            self.assertNotIn(temporary, json.dumps(first))

            with zipfile.ZipFile(root / "first" / ra.IPA) as ipa:
                entries = {info.filename: info for info in ipa.infolist()}
                self.assertEqual(list(entries)[:2], ["Payload/", "Payload/FerrexApp.app/"])
                self.assertEqual(list(entries), sorted(entries))
                executable = entries["Payload/FerrexApp.app/FerrexApp"]
                self.assertEqual((executable.external_attr >> 16) & 0o777, 0o755)
                self.assertEqual((entries["Payload/FerrexApp.app/Assets.car"].external_attr >> 16) & 0o777, 0o644)
                self.assertTrue(all(info.date_time == ra.ZIP_TIME for info in ipa.infolist()))
                self.assertEqual(ipa.read("Payload/FerrexApp.app/FerrexApp"),
                                 (built / "Products/Applications/FerrexApp.app/FerrexApp").read_bytes())
            with zipfile.ZipFile(root / "first" / ra.DSYMS) as dsyms:
                self.assertIn("FerrexApp.app.dSYM/Contents/Resources/DWARF/FerrexApp", dsyms.namelist())

    def test_refuses_products_that_are_not_an_unsigned_device_release(self):
        app_path = "Products/Applications/FerrexApp.app"

        def plist_update(relative, **values):
            def change(built):
                path = built / relative
                plist(path, {**plistlib.loads(path.read_bytes()), **values})
            return change

        def replace(relative, data):
            return lambda built: (built / relative).write_bytes(data)

        def duplicate_vlckit(built):
            shutil.copytree(built / app_path / "Frameworks/VLCKit.framework",
                            built / app_path / "PlugIns/Extra.appex/Frameworks/VLCKit.framework")

        cases = {
            "CFBundleShortVersionString": plist_update(f"{app_path}/Info.plist", CFBundleShortVersionString="0.45.0"),
            "CFBundleIdentifier": plist_update(f"{app_path}/Info.plist", CFBundleIdentifier="org.example.other"),
            "built for iossimulator": replace(f"{app_path}/Frameworks/VLCKit.framework/VLCKit",
                                              image(6, VLCKIT_UUID, platform=7, install="@rpath/VLCKit.framework/VLCKit")),
            "only arm64 iOS-device slices": replace(f"{app_path}/Frameworks/VLCKit.framework/VLCKit", universal(
                image(6, VLCKIT_UUID, install="@rpath/VLCKit.framework/VLCKit"),
                image(6, EXECUTABLE_UUID, install="@rpath/VLCKit.framework/VLCKit", cputype=0x01000007))),
            "requires iOS 18.0": replace(f"{app_path}/Frameworks/VLCKit.framework/VLCKit",
                                         image(6, VLCKIT_UUID, minos=(18, 0, 0), install="@rpath/VLCKit.framework/VLCKit")),
            "MinimumOSVersion": plist_update(f"{app_path}/Frameworks/VLCKit.framework/Info.plist",
                                             MinimumOSVersion="18.0"),
            "not embedded": lambda built: shutil.rmtree(built / app_path / "Frameworks"),
            "exactly once": duplicate_vlckit,
            "no archived dSYM": replace("dSYMs/FerrexApp.app.dSYM/Contents/Resources/DWARF/FerrexApp",
                                        image(10, VLCKIT_UUID)),
            "certificate signature": replace(f"{app_path}/FerrexApp", image(
                2, EXECUTABLE_UUID, rpaths=["@executable_path/Frameworks"], dylibs=["@rpath/VLCKit.framework/VLCKit"],
                signature=superblob(0, certificate=True))),
            "symbolic link": lambda built: (built / app_path / "Link").symlink_to("Assets.car"),
            "embedded.mobileprovision": replace(f"{app_path}/embedded.mobileprovision", b"profile"),
        }
        for expected, defect in cases.items():
            with self.subTest(expected), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                built = archive(root)
                defect(built)
                with self.assertRaises(ra.ReleaseError) as raised:
                    package(root, built)
                self.assertIn(expected, str(raised.exception))
                self.assertFalse((root / "release" / ra.MANIFEST).exists())

    def test_return_set_stays_within_its_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            limit, ra.RETURN_LIMIT = ra.RETURN_LIMIT, 64
            try:
                with self.assertRaises(ra.ReleaseError) as raised:
                    package(root, archive(root))
            finally:
                ra.RETURN_LIMIT = limit
            self.assertIn("bound", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
