import Foundation
import Observation
import FerrexPresentationCore

// Typed slots other slices plug into the shell's chrome. The shell never imports
// their internals: the integration step sets `PhoneShellModel.playback`, `.menu`
// and `.connection` to its implementations, and each stays nil (its chrome
// hidden, never faked) until then. Conformers are `@Observable`: the chrome
// reads their properties in view bodies, so a change redraws it.

/// The player's half of the shell (PLAY-24, LINK-02). The player slice
/// implements it; Rust owns the playback layer (`playStarted`, `playbackEnded`).
@MainActor
public protocol ShellPlaybackSlot: AnyObject, Observable {
    /// What the Now Playing bar shows while something plays or is paused; nil hides the bar.
    var nowPlaying: ShellNowPlaying? { get }
    /// Navigation stopped playback layer `op` (Back from the player, an Open over
    /// it, a destination change), or cancels its launch when no player is installed yet.
    func stopPlayback(_ op: OpId)
    /// The Now Playing bar was activated: present the player.
    func presentPlayer()
}

/// The Now Playing bar's content.
public struct ShellNowPlaying: Hashable, Sendable {
    public let title: String
    public let subtitle: String?
    public let isPlaying: Bool
    /// Elapsed fraction (0...1) for the bar's progress rule; nil hides it.
    public let progress: Double?

    public init(title: String, subtitle: String? = nil, isPlaying: Bool, progress: Double? = nil) {
        self.title = title
        self.subtitle = subtitle
        self.isPlaying = isPlaying
        self.progress = progress.map { min(max($0, 0), 1) }
    }
}

/// The header's More actions (SHELL-06): Manage Home, Save collection, Library
/// status and recovery, Diagnostics. Each slice offers its own for the frame on top.
@MainActor
public protocol ShellMenuSource: AnyObject, Observable {
    /// The actions for `view`; an empty list hides the menu.
    func menuActions(for view: NavView) -> [ShellMenuAction]
}

/// One More action.
public struct ShellMenuAction: Identifiable {
    public let id: String
    public let title: String
    /// An SF Symbol name.
    public let symbol: String
    public let isDestructive: Bool
    public let perform: @MainActor () -> Void

    public init(id: String, title: String, symbol: String, isDestructive: Bool = false,
                perform: @escaping @MainActor () -> Void) {
        self.id = id
        self.title = title
        self.symbol = symbol
        self.isDestructive = isDestructive
        self.perform = perform
    }
}

/// A root surface that runs its own page stack inside its frame (Account's
/// settings pages, Android's account workspace). System Back (VoiceOver's
/// escape gesture) pops that stack before Rust's Back applies.
@MainActor
public protocol ShellRootStack: AnyObject {
    /// Pops one page of `destination`'s own stack; false when none is open.
    func popPage(of destination: NavDestination) -> Bool
}

/// The Home header's connection indicator (SHELL-06), which opens Account.
@MainActor
public protocol ShellConnectionSource: AnyObject, Observable {
    var indicator: ShellConnectionIndicator? { get }
}

public struct ShellConnectionIndicator: Hashable, Sendable {
    public enum Health: Hashable, Sendable {
        case online
        case checking
        case offline
    }

    public let health: Health
    /// Rust's connection status copy (`ConnectionView.status`).
    public let title: String

    public init(health: Health, title: String) {
        self.health = health
        self.title = title
    }
}

/// How iOS presents Back (SHELL-03). There is no system Back: the leading-edge
/// swipe (and VoiceOver's escape gesture) sends `.system` and the header's Back
/// sends `.explicit`; Rust's `back_action` decides what either does, and
/// `ExitApp` is a no-op on iOS.
enum ShellBackAffordance {
    /// What a leading-edge swipe does for `action` (`backAction(.system)`), or nil
    /// when the swipe is off: at Home, Android exits and iOS stays.
    static func edgeSwipe(_ action: BackAction) -> BackAction? {
        switch action {
        case .exitApp, .stayOnSurface: nil
        case .closeDiagnostics, .closePlayback, .popFrame, .returnHome: action
        }
    }

    /// Whether the header shows Back for `action` (`backAction(.explicit)`).
    static func showsBackButton(_ action: BackAction) -> Bool {
        edgeSwipe(action) != nil
    }

    /// Whether the leading-edge strip is armed for `action` (`backAction(.system)`):
    /// only over a layer the shell owns (a frame above its root, playback,
    /// diagnostics). A root's own surface may run its own stack (Account's
    /// settings pages), whose native back swipe the strip must not take; Return
    /// Home stays on VoiceOver's escape gesture and the destination bar.
    static func armsEdgeStrip(_ action: BackAction) -> Bool {
        switch action {
        case .popFrame, .closePlayback, .closeDiagnostics: true
        case .returnHome, .stayOnSurface, .exitApp: false
        }
    }
}
