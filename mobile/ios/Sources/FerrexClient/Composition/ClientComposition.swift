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
/// - Libraries and detail records (report slice 8): `LiveClientData`, library
///   sync over the session's request seam, bound to the session. Browse lists
///   the libraries and their cache status; its cards are the server's catalog
///   index order (decoded by ferrex-client-core) joined to that cache.
/// - Home: `LiveHomeFeed`, decoded by ferrex-client-core over the same seam.
/// - Detail watch state uses client-core reads and the verified owner's
///   journal for movie and episode actions.
/// - Collection saves and receipt checks use the same verified session and
///   its durable write queue. Test runtimes without that queue stay read-only.
/// - Artwork for Browse cards, Home and detail pages (slice 8): `LiveArtwork`,
///   image manifest and blob reads over the same seam, with bounded memory and
///   disk caches scoped to the signed-in account, following the session after
///   the data.
/// - Search and Collections share the authorized transport and have independent request owners.
/// - The live feature service answers the shell's restore reads after sign-in.
/// - Channels and account pages use the shared feature service. Account
///   pages are rebound when the login or the grant changes.
/// - Live PIN and TV operations use the session owner. PhoneDiagnostics
///   supplies redacted recording and sharing to Settings and recovery.
/// - Playback (slice 10): the live composition's player drives the session's
///   own owner (`LivePlaybackOwner` over `LiveSessionRuntime.owner`); the inert
///   and development compositions have none, so their pages keep Play off.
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
    /// The data the slices read, built once over the app's session.
    let makeData: @MainActor (SessionModel) -> ClientData
    /// The playback owner the player drives, from the session runtime; nil
    /// leaves detail pages without a player.
    var makePlayback: @MainActor (any SessionRuntime) -> (any PlaybackOwnerPort)? = { _ in nil }
    /// Only a product launch subscribes to playback and system crash counts. Hosted tests
    /// may provide an isolated recorder with an independent temporary folder.
    var makeDiagnostics: (@MainActor () -> PhoneDiagnostics)? = nil
    /// Where the look of each account is kept. Without it the app stays in the shipped one.
    var looks: LookFiles? = nil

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
    /// library data and artwork bound to the session (see the type's
    /// documentation). Nothing is read or synced before the session is ready.
    static func live() -> ClientComposition {
        let preferences = UserDefaultsPreferenceStore()
        return ClientComposition(kind: .live, makeRuntime: { LiveSessionRuntime.product() }, clock: HostPresentationClock(),
                          shellStore: FileShellStateStore(), restoreReader: nil,
                          preferences: preferences,
                          makeData: { session in
                              let writer: (any CollectionWriter)? = session.writeOwner == nil ? nil : session
                              return LiveClientData.over(session, collectionWriter: writer)
                                  .makeClientData().withArtwork(LiveArtwork.over(session))
                          },
                          makePlayback: { runtime in
                              guard let owner = (runtime as? LiveSessionRuntime)?.owner else { return nil }
                              owner.mobileDataLimit = { preferences.value(SettingsPreferenceKeys.mobileDataLimit) }
                              return LivePlaybackOwner(owner: owner)
                          },
                          makeDiagnostics: { PhoneDiagnostics(sources: .playbackAndCrashCounts) },
                          looks: LookFiles())
    }

    /// FerrexApp hosting tests: an inert runtime and nothing stored.
    static func inert() -> ClientComposition {
        ClientComposition(kind: .inert, makeRuntime: { InertSessionRuntime() }, clock: HostPresentationClock(),
                          shellStore: nil, restoreReader: nil,
                          preferences: UserDefaultsPreferenceStore(suiteName: "ferrex.preferences.inert"),
                          makeData: { _ in ClientData() })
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
                                 makeData: { _ in data })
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
    var features: LiveFeatureData? = nil
    var browseImages: (any BrowseImageSource)? = nil
    /// Detail records and watch state; without both, detail pages are unavailable.
    var detailRecords: (any DetailRecordSource)? = nil
    var detailWatch: (any DetailWatchSource)? = nil
    var detailImages: (any DetailImageSource)? = nil
    var detailChanges: (any DetailChangeSignal)? = nil
    /// Inert and development compositions can omit the account service.
    var account: any AccountServiceSource = UnavailableAccountService()
    /// The connection field's starting text (the development server's address).
    var suggestedServer: String? = nil
    /// Data bound to the session: it hears every session state and cache clear.
    var session: (any ClientDataSession)? = nil
}

/// Data that follows the session: binds to each ready account, keeps what it
/// has through a not-ready trip, and forgets an account that signed out.
@MainActor
protocol ClientDataSession: AnyObject {
    /// Every session state, before Browse and the shell follow it.
    func follow(_ state: NativeSessionState)
    /// The owner cleared its caches for this scope (`account` nil for the whole server).
    func clearCaches(server: ServerKey, account: AccountKey?)
}

/// Images for Browse cards while no image source is supplied (the inert
/// composition): every card shows its placeholder.
@MainActor
final class UnavailableBrowseImages: BrowseImageSource {
    func image(for key: BrowseImageKey) async -> UIImage? { nil }
}
