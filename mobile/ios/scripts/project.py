#!/usr/bin/env python3
"""Generate a deterministic Xcode engineering app + hosted test project.

Used only against the assembled package. Native source and test directories are
scanned so peer-owned modules require no concurrent project-file edits.
"""
import hashlib
import json
from pathlib import Path
import re
import xml.etree.ElementTree as ET


def generate(stage, *, remote=False):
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

    app_sources = [build_file(str(p.relative_to(stage)), "sourcecode.swift")
                   for p in sorted((stage / "EngineeringApp").rglob("*.swift"))]
    test_sources = [build_file(str(p.relative_to(stage)), "sourcecode.swift")
                    for p in sorted((stage / "Tests").rglob("*.swift"))]
    resources = [build_file("Tests/PresentationFixtures/Corpus", "folder"),
                 build_file("Tests/ClientContracts/RemoteCorpus", "folder")]
    if (stage / "Tests/MediaCompatibility/GeneratedCorpus").is_dir():
        resources.append(build_file("Tests/MediaCompatibility/GeneratedCorpus", "folder"))
    products = []
    targets = []
    for name, source, resource, modules, kind, ext in (
        ("FerrexEngineering", app_sources, [], ["FerrexFoundation"], "application", "app"),
        ("FerrexFoundationTests", test_sources, resources,
         ["FerrexFoundation", "FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi", "FlatBuffers"],
         "bundle.unit-test", "xctest"),
    ):
        if remote and ext == "xctest":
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
        target = add(name, "PBXNativeTarget", name=name, productName=name, productReference=product,
                     productType="com.apple.product-type." + kind,
                     buildConfigurationList=configurations(name, settings),
                     buildPhases=[add(name + "sources", "PBXSourcesBuildPhase", buildActionMask=2147483647, files=source, runOnlyForDeploymentPostprocessing=0),
                                  add(name + "frameworks", "PBXFrameworksBuildPhase", buildActionMask=2147483647, files=frameworks, runOnlyForDeploymentPostprocessing=0),
                                  add(name + "resources", "PBXResourcesBuildPhase", buildActionMask=2147483647, files=resource, runOnlyForDeploymentPostprocessing=0)],
                     buildRules=[], dependencies=[], packageProductDependencies=dependencies)
        targets.append(target)
    products_group = add("products", "PBXGroup", name="Products", children=products, sourceTree="<group>")
    group = add("root", "PBXGroup", children=group_files + [products_group], sourceTree="<group>")
    project = add("project", "PBXProject", buildConfigurationList=configurations("project", {
        "IPHONEOS_DEPLOYMENT_TARGET": "17.0", "SDKROOT": "iphoneos", "SWIFT_VERSION": "6.0",
        "CLANG_ENABLE_MODULES": "YES", "SUPPORTED_PLATFORMS": "iphoneos iphonesimulator",
    }), compatibilityVersion="Xcode 14.0", developmentRegion="en", hasScannedForEncodings=0,
        knownRegions=["en", "Base"], mainGroup=group, productRefGroup=products_group,
        projectDirPath="", projectRoot="", targets=targets, packageReferences=[package, flatbuffers],
        attributes={"BuildIndependentTargetsInParallel": "YES"})
    proxy = add("test proxy", "PBXContainerItemProxy", containerPortal=project, proxyType=1,
                remoteGlobalIDString=targets[0], remoteInfo="FerrexEngineering")
    objects[targets[1]]["dependencies"] = [add("test dependency", "PBXTargetDependency", target=targets[0], targetProxy=proxy)]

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
    scheme = ET.Element("Scheme", LastUpgradeVersion="1600", version="1.3")

    def reference(parent, index):
        ET.SubElement(parent, "BuildableReference", BuildableIdentifier="primary", BlueprintIdentifier=targets[index],
                      BuildableName=("FerrexEngineering.app" if index == 0 else "FerrexFoundationTests.xctest"),
                      BlueprintName=("FerrexEngineering" if index == 0 else "FerrexFoundationTests"),
                      ReferencedContainer="container:FerrexEngineering.xcodeproj")

    build = ET.SubElement(scheme, "BuildAction", parallelizeBuildables="YES", buildImplicitDependencies="YES")
    entries = ET.SubElement(build, "BuildActionEntries")
    entry = ET.SubElement(entries, "BuildActionEntry", buildForTesting="YES", buildForRunning="YES", buildForProfiling="YES", buildForArchiving="YES", buildForAnalyzing="YES")
    reference(entry, 0)
    test = ET.SubElement(scheme, "TestAction", buildConfiguration="Debug", selectedDebuggerIdentifier="Xcode.DebuggerFoundation.Debugger.LLDB",
                         selectedLauncherIdentifier="Xcode.IDEFoundation.Launcher.LLDB", shouldUseLaunchSchemeArgsEnv="YES")
    testables = ET.SubElement(test, "Testables")
    reference(ET.SubElement(testables, "TestableReference", skipped="NO"), 1)
    launch = ET.SubElement(scheme, "LaunchAction", buildConfiguration="Debug", selectedDebuggerIdentifier="Xcode.DebuggerFoundation.Debugger.LLDB",
                           selectedLauncherIdentifier="Xcode.IDEFoundation.Launcher.LLDB", launchStyle="0", useCustomWorkingDirectory="NO", ignoresPersistentStateOnLaunch="NO", debugDocumentVersioning="YES")
    reference(ET.SubElement(launch, "BuildableProductRunnable", runnableDebuggingMode="0"), 0)
    ET.SubElement(scheme, "AnalyzeAction", buildConfiguration="Debug")
    ET.SubElement(scheme, "ArchiveAction", buildConfiguration="Release", revealArchiveInOrganizer="YES")
    path = directory / "xcshareddata/xcschemes"
    path.mkdir(parents=True)
    ET.indent(scheme)
    ET.ElementTree(scheme).write(path / "FerrexEngineering.xcscheme", encoding="utf-8", xml_declaration=True)
