// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "FerrexApple",
    platforms: [.iOS(.v17)],
    products: [
        // REMOTE_PRODUCTS
        .library(name: "FerrexFoundation", targets: ["FerrexFoundation"]),
        .library(name: "FerrexPresentationCore", targets: ["FerrexPresentationCore"]),
        .library(name: "FerrexPresentationFfi", targets: ["FerrexPresentationFfi"]),
        .library(name: "FerrexConnectFfi", targets: ["FerrexConnectFfi"]),
    ],
    dependencies: [
        // FlatBuffers v25.12.19, matching mobile/shared/codegen/generate-swift.sh.
        .package(url: "https://github.com/google/flatbuffers.git", revision: "7e163021e59cca4f8e1e35a7c828b5c6b7915953"),
    ],
    targets: [
        // REMOTE_TARGETS
        .binaryTarget(name: "FerrexNative", path: "Artifacts/FerrexNative.xcframework"),
        .target(name: "FerrexPresentationCore", dependencies: ["FerrexNative"]),
        .target(name: "FerrexPresentationFfi", dependencies: ["FerrexNative", "FerrexPresentationCore"]),
        .target(name: "FerrexConnectFfi", dependencies: ["FerrexNative"]),
        .target(name: "FerrexFoundation", dependencies: [
            // REMOTE_DEPENDENCY
            "FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi",
            .product(name: "FlatBuffers", package: "flatbuffers"),
        ]),
        .testTarget(name: "FerrexFoundationTests", dependencies: [
            // REMOTE_DEPENDENCY
            "FerrexFoundation", "FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi",
        ], path: "Tests", resources: [.copy("PresentationFixtures/Corpus"), .copy("ClientContracts/RemoteCorpus")]),
    ]
)
