#!/usr/bin/env python3
"""Generate a deterministic Xcode project: the engineering app and the product app.

Each app hosts its own unit tests under its own shared scheme (FerrexEngineering,
FerrexApp). Used only against the assembled package. Native source, test and
resource directories are scanned so peer-owned modules require no concurrent
project-file edits. With `suite`, only that app, its tests and its scheme are
generated, from a package build.py staged for that suite alone.
"""
import hashlib
import json
from pathlib import Path
import plistlib
import re
import xml.etree.ElementTree as ET

# The product bundle identifier, chosen by the owner. Changing it after a first
# install orphans that install's Keychain items and app data.
CLIENT_BUNDLE_ID = "app.ferrex.client"
CLIENT_APP = "FerrexApp"
# App resources Xcode must process by type; anything else is copied as is.
RESOURCE_TYPES = {".json": "text.json", ".png": "image.png", ".jpg": "image.jpeg", ".pdf": "image.pdf",
                  ".strings": "text.plist.strings", ".ttf": "file", ".otf": "file"}
# Application-identifier prefix of the simulator-only test identity. It is not
# an Apple team: simulator test hosts are signed ad hoc, with no certificate.
SIMULATOR_TEST_PREFIX = "FERREXTEST"


def simulator_entitlements(stage, target, bundle_id, committed=None):
    """Write an app target's simulator-only entitlements and return their path.

    A hosted test runs inside its app; without an application identifier and a
    Keychain access group every Keychain call there fails with -34018. The
    entitlements the target itself names (`committed`, its CODE_SIGN_ENTITLEMENTS)
    are kept. Device and release builds never use this file.
    """
    entitlements = {}
    if committed:
        source = stage / committed
        if not source.is_file():
            raise FileNotFoundError(f"{target} names missing entitlements {committed}")
        entitlements = plistlib.loads(source.read_bytes())
    identifier = SIMULATOR_TEST_PREFIX + "." + bundle_id
    entitlements.update({"application-identifier": identifier, "keychain-access-groups": [identifier]})
    path = "SimulatorTesting-" + target + ".entitlements"
    (stage / path).write_bytes(plistlib.dumps(entitlements, sort_keys=True))
    return path


def generate(stage, *, remote=False, suite=None):
    if suite not in (None, "client", "engineering"):
        raise ValueError(f"Unknown Apple suite: {suite}")
    engineering, client = suite != "client", suite != "engineering"
    objects = {}

    def add(label, isa, **values):
        key = hashlib.sha256(label.encode()).hexdigest()[:24].upper()
        objects[key] = {"isa": isa, **values}
        return key

    def configurations(name, settings):
        configs = [add(name + mode, "XCBuildConfiguration", name=mode,
                       buildSettings={**settings,
                                      "SWIFT_OPTIMIZATION_LEVEL": "-Onone" if mode == "Debug" else "-O",
                                      # Match SwiftPM's Debug destination architecture.
                                      # The Rust XCFramework still contains every slice.
                                      "ONLY_ACTIVE_ARCH": "YES" if mode == "Debug" else "NO"})
                   for mode in ("Debug", "Release")]
        return add(name + "configs", "XCConfigurationList", buildConfigurations=configs,
                   defaultConfigurationIsVisible=0, defaultConfigurationName="Release")

    package = add("package", "XCLocalSwiftPackageReference", relativePath=".")
    # XCTest imports FlatBuffers directly. Resolve the same immutable dependency
    # as SwiftPM instead of relying on FerrexFoundation's transitive visibility.
    flatbuffers_pin = re.search(
        r'\.package\(url: "(https://github.com/google/flatbuffers.git)", revision: "([0-9a-f]{40})"\)',
        (stage / "Package.swift").read_text(),
    )
    if flatbuffers_pin is None:
        raise ValueError("Expected an immutable FlatBuffers package dependency")
    flatbuffers = add("flatbuffers", "XCRemoteSwiftPackageReference",
                     repositoryURL=flatbuffers_pin[1],
                     requirement={"kind": "revision", "revision": flatbuffers_pin[2]})
    group_files = []

    def file(path, kind):
        ref = add("file:" + path, "PBXFileReference", lastKnownFileType=kind, path=path, sourceTree="<group>")
        group_files.append(ref)
        return ref

    def build_file(path, kind):
        return add("build:" + path, "PBXBuildFile", fileRef=file(path, kind))

    app_sources, test_sources, resources = [], [], []
    if engineering:
        app_sources = [build_file(str(p.relative_to(stage)), "sourcecode.swift")
                       for p in sorted((stage / "EngineeringApp").rglob("*.swift"))]
        test_sources = [build_file(str(p.relative_to(stage)), "sourcecode.swift")
                        for p in sorted((stage / "Tests").rglob("*.swift"))]
        resources = [build_file("Tests/PresentationFixtures/Corpus", "folder"),
                     build_file("Tests/ClientContracts/RemoteCorpus", "folder")]
        if (stage / "Tests/MediaCompatibility/GeneratedCorpus").is_dir():
            resources.append(build_file("Tests/MediaCompatibility/GeneratedCorpus", "folder"))
    # Product client: FerrexApp hosts FerrexClientTests. App/FerrexApp and AppTests
    # are scanned recursively; the corpora are the copies build.py stages there.
    client_sources = [build_file(str(p.relative_to(stage)), "sourcecode.swift")
                      for p in sorted((stage / "App" / CLIENT_APP).rglob("*.swift"))] if client else []
    client_resources, resource_names = [], {}
    resource_root = stage / "App" / CLIENT_APP / "Resources"
    for p in sorted(resource_root.rglob("*")) if client else ():
        inner = p.relative_to(resource_root).parts
        # An asset catalog is one compiled item; any other directory only groups files.
        if any(part.startswith(".") for part in inner) or any(part.endswith(".xcassets") for part in inner[:-1]):
            continue
        if p.is_dir() and p.suffix != ".xcassets":
            continue
        # Xcode copies these flat into the app bundle, so names must be unique.
        if p.name in resource_names:
            raise ValueError(f"Duplicate app resource name: {resource_names[p.name]} and {p.relative_to(stage)}")
        resource_names[p.name] = p.relative_to(stage)
        client_resources.append(build_file(str(p.relative_to(stage)),
                                           "folder.assetcatalog" if p.is_dir() else RESOURCE_TYPES.get(p.suffix, "file")))
    client_test_sources, client_test_resources = [], []
    if client:
        client_test_sources = [build_file(str(p.relative_to(stage)), "sourcecode.swift")
                               for p in sorted((stage / "AppTests").rglob("*.swift"))]
        client_test_resources = [build_file("AppTests/Fixtures/PresentationCorpus", "folder"),
                                 build_file("AppTests/Fixtures/RemoteCorpus", "folder"),
                                 build_file("AppTests/Fixtures/BroadcastCorpus", "folder")]
    client_settings = {
        # Background audio (UIBackgroundModes) lives in a partial plist: the
        # generated-plist build settings cannot express it.
        "FerrexEngineering": {"INFOPLIST_FILE": "EngineeringApp/Info.plist"},
        CLIENT_APP: {
            "PRODUCT_BUNDLE_IDENTIFIER": CLIENT_BUNDLE_ID, "TARGETED_DEVICE_FAMILY": "1",
            # Development defaults, as Android's (versionName 0.1.0, versionCode 1). build.py
            # release passes the landing queue's version and code; Info.plist expands both.
            "MARKETING_VERSION": "0.1.0", "CURRENT_PROJECT_VERSION": "1",
            # Generated keys merge into the committed partial plist, which owns
            # the launch screen and background audio (URL types land there later).
            "INFOPLIST_FILE": f"App/{CLIENT_APP}/Info.plist", "INFOPLIST_KEY_UILaunchScreen_Generation": "NO",
            "INFOPLIST_KEY_CFBundleDisplayName": "Ferrex",
            "INFOPLIST_KEY_UIApplicationSceneManifest_Generation": "YES",
            "INFOPLIST_KEY_UIApplicationSupportsIndirectInputEvents": "YES",
            "INFOPLIST_KEY_UISupportedInterfaceOrientations":
                "UIInterfaceOrientationPortrait UIInterfaceOrientationLandscapeLeft UIInterfaceOrientationLandscapeRight",
            "CODE_SIGN_ENTITLEMENTS": f"App/{CLIENT_APP}/{CLIENT_APP}.entitlements",
            "ASSETCATALOG_COMPILER_GLOBAL_ACCENT_COLOR_NAME": "AccentColor",
        },
        "FerrexClientTests": {
            "PRODUCT_BUNDLE_IDENTIFIER": CLIENT_BUNDLE_ID + ".tests", "TARGETED_DEVICE_FAMILY": "1",
            "TEST_HOST": f"$(BUILT_PRODUCTS_DIR)/{CLIENT_APP}.app/{CLIENT_APP}",
        },
    }
    products = []
    targets = []
    named = {}
    # FerrexClientTests links what its host links, plus FlatBuffers. Linked by
    # the app and the tests, FerrexClient is built as one framework that holds
    # FerrexFoundation and the FFI modules. Linking those products into the
    # bundle as well gave it a second copy of every type in them, and an error
    # test code threw then missed FerrexClient's typed catches. The bundle still
    # imports those modules from the build products directory. FlatBuffers is a
    # product FerrexClient links too, so it stays a single shared framework.
    specs = []
    if engineering:
        specs += [
            ("FerrexEngineering", app_sources, [], ["FerrexFoundation"], "application", "app"),
            ("FerrexFoundationTests", test_sources, resources,
             ["FerrexFoundation", "FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi", "FlatBuffers"],
             "bundle.unit-test", "xctest"),
        ]
    if client:
        specs += [
            (CLIENT_APP, client_sources, client_resources, ["FerrexClient", "FerrexDesign"], "application", "app"),
            ("FerrexClientTests", client_test_sources, client_test_resources,
             ["FerrexClient", "FerrexDesign", "FlatBuffers"], "bundle.unit-test", "xctest"),
        ]
    for name, source, resource, modules, kind, ext in specs:
        if remote and name == "FerrexFoundationTests":
            modules = modules + ["FerrexRemoteCoreFfi"]
        dependencies = [add(name + m, "XCSwiftPackageProductDependency",
                            package=flatbuffers if m == "FlatBuffers" else package, productName=m) for m in modules]
        frameworks = [add(name + "link" + m, "PBXBuildFile", productRef=ref) for m, ref in zip(modules, dependencies)]
        product = add(name + "product", "PBXFileReference", explicitFileType="wrapper.application" if ext == "app" else "wrapper.cfbundle",
                      includeInIndex=0, path=name + "." + ext, sourceTree="BUILT_PRODUCTS_DIR")
        products.append(product)
        settings = {"PRODUCT_BUNDLE_IDENTIFIER": "org.ferrex.engineering" + (".tests" if ext == "xctest" else ""),
                    "PRODUCT_NAME": "$(TARGET_NAME)", "GENERATE_INFOPLIST_FILE": "YES", "TARGETED_DEVICE_FAMILY": "1,2"}
        settings["LD_RUNPATH_SEARCH_PATHS"] = ["$(inherited)", "@executable_path/Frameworks"]
        if ext == "xctest":
            settings["LD_RUNPATH_SEARCH_PATHS"].append("@loader_path/Frameworks")
        if ext == "app":
            settings.update(INFOPLIST_KEY_UILaunchScreen_Generation="YES",
                            INFOPLIST_KEY_NSLocalNetworkUsageDescription="Connect directly to your Ferrex server and set up a TV on your local network.")
        else:
            settings.update(TEST_HOST="$(BUILT_PRODUCTS_DIR)/FerrexEngineering.app/FerrexEngineering",
                            BUNDLE_LOADER="$(TEST_HOST)")
        settings.update(client_settings.get(name, {}))
        if ext == "app":
            # Only simulator builds, which build.py signs ad hoc for hosted tests.
            settings["CODE_SIGN_ENTITLEMENTS[sdk=iphonesimulator*]"] = simulator_entitlements(
                stage, name, settings["PRODUCT_BUNDLE_IDENTIFIER"], settings.get("CODE_SIGN_ENTITLEMENTS"))
        target = add(name, "PBXNativeTarget", name=name, productName=name, productReference=product,
                     productType="com.apple.product-type." + kind,
                     buildConfigurationList=configurations(name, settings),
                     buildPhases=[add(name + "sources", "PBXSourcesBuildPhase", buildActionMask=2147483647, files=source, runOnlyForDeploymentPostprocessing=0),
                                  add(name + "frameworks", "PBXFrameworksBuildPhase", buildActionMask=2147483647, files=frameworks, runOnlyForDeploymentPostprocessing=0),
                                  add(name + "resources", "PBXResourcesBuildPhase", buildActionMask=2147483647, files=resource, runOnlyForDeploymentPostprocessing=0)],
                     buildRules=[], dependencies=[], packageProductDependencies=dependencies)
        targets.append(target)
        named[name] = target
    products_group = add("products", "PBXGroup", name="Products", children=products, sourceTree="<group>")
    group = add("root", "PBXGroup", children=group_files + [products_group], sourceTree="<group>")
    project = add("project", "PBXProject", buildConfigurationList=configurations("project", {
        "IPHONEOS_DEPLOYMENT_TARGET": "17.0", "SDKROOT": "iphoneos", "SWIFT_VERSION": "6.0",
        "CLANG_ENABLE_MODULES": "YES", "SUPPORTED_PLATFORMS": "iphoneos iphonesimulator",
    }), compatibilityVersion="Xcode 14.0", developmentRegion="en", hasScannedForEncodings=0,
        knownRegions=["en", "Base"], mainGroup=group, productRefGroup=products_group,
        projectDirPath="", projectRoot="", targets=targets, packageReferences=[package, flatbuffers],
        attributes={"BuildIndependentTargetsInParallel": "YES"})
    if engineering:
        proxy = add("test proxy", "PBXContainerItemProxy", containerPortal=project, proxyType=1,
                    remoteGlobalIDString=named["FerrexEngineering"], remoteInfo="FerrexEngineering")
        objects[named["FerrexFoundationTests"]]["dependencies"] = [
            add("test dependency", "PBXTargetDependency", target=named["FerrexEngineering"], targetProxy=proxy)]
    if client:
        client_proxy = add("client test proxy", "PBXContainerItemProxy", containerPortal=project, proxyType=1,
                           remoteGlobalIDString=named[CLIENT_APP], remoteInfo=CLIENT_APP)
        objects[named["FerrexClientTests"]]["dependencies"] = [add("client test dependency", "PBXTargetDependency",
                                                                   target=named[CLIENT_APP], targetProxy=client_proxy)]

    def plist(value):
        if isinstance(value, dict):
            return "{\n" + "\n".join(json.dumps(k) + " = " + plist(v) + ";" for k, v in value.items()) + "\n}"
        if isinstance(value, list):
            return "(" + ",".join(plist(v) for v in value) + ")"
        return json.dumps(value)

    directory = stage / "FerrexEngineering.xcodeproj"
    directory.mkdir()
    (directory / "project.pbxproj").write_text("// !$*UTF8*$!\n" + plist({"archiveVersion": 1, "classes": {}, "objectVersion": 56,
                                                                        "objects": objects, "rootObject": project}) + "\n")
    path = directory / "xcshareddata/xcschemes"
    path.mkdir(parents=True)

    def shared_scheme(name, app, tests):
        """Build, run and archive the target named `app`; test the one named `tests`."""
        scheme = ET.Element("Scheme", LastUpgradeVersion="1600", version="1.3")

        def reference(parent, target_name):
            target = objects[named[target_name]]
            ET.SubElement(parent, "BuildableReference", BuildableIdentifier="primary", BlueprintIdentifier=named[target_name],
                          BuildableName=objects[target["productReference"]]["path"], BlueprintName=target["name"],
                          ReferencedContainer="container:FerrexEngineering.xcodeproj")

        build = ET.SubElement(scheme, "BuildAction", parallelizeBuildables="YES", buildImplicitDependencies="YES")
        entries = ET.SubElement(build, "BuildActionEntries")
        entry = ET.SubElement(entries, "BuildActionEntry", buildForTesting="YES", buildForRunning="YES", buildForProfiling="YES", buildForArchiving="YES", buildForAnalyzing="YES")
        reference(entry, app)
        test = ET.SubElement(scheme, "TestAction", buildConfiguration="Debug", selectedDebuggerIdentifier="Xcode.DebuggerFoundation.Debugger.LLDB",
                             selectedLauncherIdentifier="Xcode.IDEFoundation.Launcher.LLDB", shouldUseLaunchSchemeArgsEnv="YES")
        testables = ET.SubElement(test, "Testables")
        reference(ET.SubElement(testables, "TestableReference", skipped="NO"), tests)
        launch = ET.SubElement(scheme, "LaunchAction", buildConfiguration="Debug", selectedDebuggerIdentifier="Xcode.DebuggerFoundation.Debugger.LLDB",
                               selectedLauncherIdentifier="Xcode.IDEFoundation.Launcher.LLDB", launchStyle="0", useCustomWorkingDirectory="NO", ignoresPersistentStateOnLaunch="NO", debugDocumentVersioning="YES")
        reference(ET.SubElement(launch, "BuildableProductRunnable", runnableDebuggingMode="0"), app)
        ET.SubElement(scheme, "AnalyzeAction", buildConfiguration="Debug")
        ET.SubElement(scheme, "ArchiveAction", buildConfiguration="Release", revealArchiveInOrganizer="YES")
        ET.indent(scheme)
        ET.ElementTree(scheme).write(path / (name + ".xcscheme"), encoding="utf-8", xml_declaration=True)

    if engineering:
        shared_scheme("FerrexEngineering", "FerrexEngineering", "FerrexFoundationTests")
    if client:
        shared_scheme(CLIENT_APP, CLIENT_APP, "FerrexClientTests")
