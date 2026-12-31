// swift-tools-version: 6.0
import PackageDescription

// Upstream VideoLAN binary, pinned independently of its moving master branch.
// Linux checks exercise portable contracts only and cannot consume XCFrameworks.
#if os(macOS)
let localEngineTargets: [Target] = [
    .binaryTarget(name: "VLCKit",
        url: "https://download.videolan.org/cocoapods/unstable/VLCKit-4.0-20261203-1741.zip",
        checksum: "0b64fb3008c1a4d8d8733d96e3ac726522fc814a4f026a0b1ac94bbd7bb4533d"),
]
let localEngineDependencies: [Target.Dependency] = [
    .target(name: "VLCKit", condition: .when(platforms: [.iOS])),
]
#else
let localEngineTargets: [Target] = []
let localEngineDependencies: [Target.Dependency] = []
#endif

// scripts/build.py stages one Apple suite at a time and sets the other suite's switch to
// false in its staged copy: the client suite has no engineering tests to build, and the
// engineering suite no product client. Everything else, Linux checks too, keeps both.
let stagesClient = true
let stagesEngineeringTests = true

// The product client is iOS-only SwiftUI, so Linux host checks never see it and
// its sources need no per-file platform guards. Sources, resources and tests are
// discovered recursively: client slices add files and never edit this manifest.
// Generated/FerrexTokens.swift is copied into FerrexDesign by scripts/build.py.
#if os(macOS)
let clientProducts: [Product] = !stagesClient ? [] : [
    .library(name: "FerrexDesign", targets: ["FerrexDesign"]),
    .library(name: "FerrexClient", targets: ["FerrexClient"]),
]
let clientTargets: [Target] = !stagesClient ? [] : [
    .target(name: "FerrexDesign", resources: [.process("Resources")]),
    .target(name: "FerrexClient", dependencies: [
        // REMOTE_DEPENDENCY
        "FerrexDesign", "FerrexFoundation", "FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi",
        .product(name: "FlatBuffers", package: "flatbuffers"),
    ]),
    // Executed by the generated FerrexApp scheme (hosted by FerrexApp), as the
    // engineering tests are; build.py stages the canonical corpora under Fixtures.
    .testTarget(name: "FerrexClientTests", dependencies: [
        // REMOTE_DEPENDENCY
        "FerrexClient", "FerrexDesign", "FerrexFoundation", "FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi",
        .product(name: "FlatBuffers", package: "flatbuffers"),
    ], path: "AppTests", resources: [.copy("Fixtures/PresentationCorpus"), .copy("Fixtures/RemoteCorpus"),
                                     .copy("Fixtures/BroadcastCorpus")]),
]
#else
let clientProducts: [Product] = []
let clientTargets: [Target] = []
#endif

let engineeringTestTargets: [Target] = !stagesEngineeringTests ? [] : [
    .testTarget(name: "FerrexFoundationTests", dependencies: [
        // REMOTE_DEPENDENCY
        "FerrexFoundation", "FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi",
        .product(name: "FlatBuffers", package: "flatbuffers"),
    ], path: "Tests", resources: [.copy("PresentationFixtures/Corpus"), .copy("ClientContracts/RemoteCorpus")]),
]

let package = Package(
    name: "FerrexApple",
    platforms: [.iOS(.v17)],
    products: [
        // REMOTE_PRODUCTS
        .library(name: "FerrexFoundation", targets: ["FerrexFoundation"]),
        .library(name: "FerrexPresentationCore", targets: ["FerrexPresentationCore"]),
        .library(name: "FerrexPresentationFfi", targets: ["FerrexPresentationFfi"]),
        .library(name: "FerrexConnectFfi", targets: ["FerrexConnectFfi"]),
    ] + clientProducts,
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
        ] + localEngineDependencies, resources: [.copy("Resources/PrivacyInfo.xcprivacy")]),
    ] + engineeringTestTargets + localEngineTargets + clientTargets
)
