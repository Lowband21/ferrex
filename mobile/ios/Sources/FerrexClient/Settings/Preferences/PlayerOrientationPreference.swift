import UIKit

/// The interface orientations an iPhone player can be locked to. iPhones
/// without a Home button do not rotate upside down, so Android's reverse
/// portrait has no iOS counterpart.
public enum PlayerOrientation: String, Codable, Sendable, CaseIterable {
    case portrait
    /// Home indicator on the left.
    case landscapeLeft
    /// Home indicator on the right: Android's natural landscape on a phone.
    case landscapeRight

    public var interfaceOrientations: UIInterfaceOrientationMask {
        switch self {
        case .portrait: .portrait
        case .landscapeLeft: .landscapeLeft
        case .landscapeRight: .landscapeRight
        }
    }
}

/// Android's `PhonePlaybackOrientationPreference`: device presentation only;
/// changing it never launches or prepares a player. The player writes it from
/// its lock control (`withLock`), and settings choose it directly.
public struct PlayerOrientationPreference: Codable, Sendable, Equatable {
    public var locked: Bool
    public var orientation: PlayerOrientation

    public init(locked: Bool = true, orientation: PlayerOrientation = .landscapeRight) {
        self.locked = locked
        self.orientation = orientation
    }

    private enum CodingKeys: String, CodingKey {
        case locked, orientation
    }

    /// An unknown saved orientation reads as landscape and keeps the lock, as
    /// Android's store does.
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        locked = (try? container.decode(Bool.self, forKey: .locked)) ?? true
        orientation = (try? container.decode(PlayerOrientation.self, forKey: .orientation)) ?? .landscapeRight
    }

    /// The player's lock control: locking keeps the orientation the player is
    /// in now; unlocking remembers the last locked one.
    public func withLock(_ locked: Bool, current: PlayerOrientation) -> PlayerOrientationPreference {
        PlayerOrientationPreference(locked: locked, orientation: locked ? current : orientation)
    }

    /// What the player's scene supports while this preference applies.
    public var supportedInterfaceOrientations: UIInterfaceOrientationMask {
        locked ? orientation.interfaceOrientations : .allButUpsideDown
    }

    /// The settings choice this preference shows as.
    public var choice: PlayerOrientationChoice {
        guard locked else { return .followDevice }
        return orientation == .portrait ? .portrait : .landscape
    }

    /// The preference after choosing `choice` in settings. Landscape keeps the
    /// side the player last locked to.
    public func choosing(_ choice: PlayerOrientationChoice) -> PlayerOrientationPreference {
        switch choice {
        case .followDevice:
            PlayerOrientationPreference(locked: false, orientation: orientation)
        case .portrait:
            PlayerOrientationPreference(locked: true, orientation: .portrait)
        case .landscape:
            PlayerOrientationPreference(locked: true, orientation: orientation == .portrait ? .landscapeRight : orientation)
        }
    }
}

/// The player orientation choices settings offer.
public enum PlayerOrientationChoice: CaseIterable, Sendable {
    case landscape
    case portrait
    case followDevice

    public var title: String {
        switch self {
        case .landscape: "Landscape"
        case .portrait: "Portrait"
        case .followDevice: "Follow device"
        }
    }

    var symbol: String {
        switch self {
        case .landscape: "rectangle"
        case .portrait: "rectangle.portrait"
        case .followDevice: "arrow.triangle.2.circlepath"
        }
    }
}
