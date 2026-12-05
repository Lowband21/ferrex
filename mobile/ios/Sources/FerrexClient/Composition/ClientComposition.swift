import Foundation
import UIKit
import FerrexFoundation
import FerrexPresentationCore

/// What the app is built from: the session runtime, where the shell keeps its
/// state, and the data each slice reads. This is the one place the open
/// foundation seams are decided:
///
/// - Session (U2, landed): `LiveSessionRuntime.product()` over
///   `NativeAuthorityOwner`, device-bound sign-in (U3, landed).
/// - Library, Home, Search, detail records and watch state, artwork and the
///   shell's restore reads: nil in the live composition until the U4 DTO
///   decision and the client data layer (report slice 8) provide them, so
///   those screens show the explicit unavailable state.
/// - Account data (`AccountServiceSource` and the page sources): U4 too.
/// - Diagnostics export: U23. Playback: the player slice (substrate off).
///
/// Three compositions exist: `live` (a user launch), `inert` (FerrexApp
/// hosting tests: nothing live starts) and `development` (fixture data behind
/// an in-memory session, selected only by `developmentArgument` in a debug
/// build, so the app can be walked end to end in the simulator).
@MainActor
struct ClientComposition {
    enum Kind: String, Sendable {
        case live, inert, development
    }

    /// The launch argument that selects the development composition in a
    /// debug build: `xcrun simctl launch booted <bundle id> -FerrexDevelopmentComposition`,
    /// or the scheme's Arguments Passed On Launch.
    static let developmentArgument = "-FerrexDevelopmentComposition"

    let kind: Kind
    let makeRuntime: @MainActor () -> any SessionRuntime
    let clock: any PresentationClock
    let shellStore: (any ShellStateStore)?
    let restoreReader: (any ShellRestoreReader)?
    let preferences: any FerrexPreferenceStore
    let data: ClientData

    /// The composition this process launches with: inert while FerrexApp
    /// hosts tests (decided before anything else), development only when a
    /// debug build is launched with `developmentArgument`, live otherwise.
    static func forLaunch(mode: SessionLaunchMode = .current,
                          arguments: [String] = ProcessInfo.processInfo.arguments) -> ClientComposition {
        if mode == .hostingTests { return .inert() }
        #if DEBUG
        if arguments.contains(developmentArgument) { return .development() }
        #endif
        return .live()
    }

    /// A user launch: the product session owner, file-backed shell state, and
    /// every data seam still open (see the type's documentation).
    static func live() -> ClientComposition {
        ClientComposition(kind: .live, makeRuntime: { LiveSessionRuntime.product() }, clock: HostPresentationClock(),
                          shellStore: FileShellStateStore(), restoreReader: nil,
                          preferences: UserDefaultsPreferenceStore(), data: ClientData())
    }

    /// FerrexApp hosting tests: an inert runtime and nothing stored.
    static func inert() -> ClientComposition {
        ClientComposition(kind: .inert, makeRuntime: { InertSessionRuntime() }, clock: HostPresentationClock(),
                          shellStore: nil, restoreReader: nil,
                          preferences: UserDefaultsPreferenceStore(suiteName: "ferrex.preferences.inert"), data: ClientData())
    }

    /// The development composition: `DevelopmentSessionRuntime` and the
    /// development library's sources, with shell state (and restore) in its
    /// own folder. `shellStore` and `preferences` are injectable for tests.
    static func development(shellStore: (any ShellStateStore)? = nil, clock: any PresentationClock = HostPresentationClock(),
                            preferences: (any FerrexPreferenceStore)? = nil) -> ClientComposition {
        let watch = DevelopmentWatchState()
        let images = DevelopmentImages()
        let data = ClientData(catalog: DevelopmentCatalog(watch: watch), home: DevelopmentHome(watch: watch),
                              search: DevelopmentSearch(), browseImages: images, detailRecords: DevelopmentDetailRecords(),
                              detailWatch: DevelopmentDetailWatch(state: watch), detailImages: images, detailChanges: watch,
                              suggestedServer: DevelopmentLibrary.server)
        let store = shellStore ?? FileShellStateStore(directory: URL.applicationSupportDirectory
            .appending(path: "Ferrex/DevelopmentShellState", directoryHint: .isDirectory))
        return ClientComposition(kind: .development, makeRuntime: { DevelopmentSessionRuntime() }, clock: clock,
                                 shellStore: store, restoreReader: DevelopmentRestoreReader(),
                                 preferences: preferences ?? UserDefaultsPreferenceStore(suiteName: "ferrex.preferences.development"),
                                 data: data)
    }
}

/// The data sources the slices read. Each nil field is an open seam with an
/// explicit unavailable state in its slice; nothing is faked in its place.
@MainActor
struct ClientData {
    /// Libraries and their orders (Browse). Without it, no `BrowseStore`
    /// exists and Home, Libraries and Search are unavailable.
    var catalog: (any LibraryCatalog)? = nil
    var home: (any HomeFeed)? = nil
    var search: (any SearchService)? = nil
    var browseImages: (any BrowseImageSource)? = nil
    /// Detail records and watch state; without both, detail pages are unavailable.
    var detailRecords: (any DetailRecordSource)? = nil
    var detailWatch: (any DetailWatchSource)? = nil
    var detailImages: (any DetailImageSource)? = nil
    var detailChanges: (any DetailChangeSignal)? = nil
    /// Account data (U4); the unavailable service until it lands.
    var account: any AccountServiceSource = UnavailableAccountService()
    /// The connection field's starting text (the development server's address).
    var suggestedServer: String? = nil
}

/// Images for Browse cards while no image source is supplied: every card
/// shows its placeholder (the image pipeline is slice 8).
@MainActor
final class UnavailableBrowseImages: BrowseImageSource {
    func image(for key: BrowseImageKey) async -> UIImage? { nil }
}
