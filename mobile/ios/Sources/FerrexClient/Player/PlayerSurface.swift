import AVFoundation
import AVKit
import Observation
import SwiftUI
import UIKit
import FerrexFoundation

/// Only the window presenting a player participates in its rotation lock.
@MainActor
public final class FerrexClientDelegate: NSObject, UIApplicationDelegate {
    fileprivate static let players = NSMapTable<UIWindow, PlayerSurfaceView>.weakToWeakObjects()

    public func application(_ application: UIApplication,
                            supportedInterfaceOrientationsFor window: UIWindow?) -> UIInterfaceOrientationMask {
        guard let window, let preference = Self.players.object(forKey: window)?.orientation else {
            return .allButUpsideDown
        }
        return preference.supportedInterfaceOrientations
    }
}

enum PlayerSizing: String, CaseIterable {
    case fit = "Fit"
    case zoom = "Zoom"
    case stretch = "Stretch"

    var gravity: AVLayerVideoGravity {
        switch self {
        case .fit: .resizeAspect
        case .zoom: .resizeAspectFill
        case .stretch: .resize
        }
    }
}

@MainActor
@Observable
final class PlayerDisplay {
    var sizing: PlayerSizing = .fit
    var pictureInPicturePossible = false
    var message: String?
    /// Where the picture of an episode that waits belongs, while the page between two episodes is open.
    var slot: CGRect?
    /// That page has gone dark again, and the picture with it.
    var asleep = false
    @ObservationIgnored weak var surface: PlayerSurfaceView?

    func lock(_ store: any FerrexPreferenceStore) {
        guard let current = surface?.currentOrientation else { return }
        let prior = store.value(SettingsPreferenceKeys.playerOrientation)
        store.set(prior.withLock(!prior.locked, current: current), for: SettingsPreferenceKeys.playerOrientation)
    }
}

struct PlayerSurface: UIViewRepresentable {
    let controller: PlayerController
    let display: PlayerDisplay

    func makeUIView(context: Context) -> PlayerSurfaceView { PlayerSurfaceView() }

    func updateUIView(_ view: PlayerSurfaceView, context: Context) {
        view.update(controller, display: display)
    }

    static func dismantleUIView(_ view: PlayerSurfaceView, coordinator: ()) { view.retire() }
}

/// Keep a single decoder surface across rotations, control transitions and
/// resizes. Neither output receives gestures meant for the transport.
final class PlayerSurfaceView: UIView, AVPictureInPictureControllerDelegate {
    private let playerLayer = AVPlayerLayer()
    private weak var hosted: UIView?
    private weak var owner: (any PlaybackOwnerPort)?
    private weak var display: PlayerDisplay?
    private var displayObservation: NSKeyValueObservation?
    private var binding = UUID()
    private var picture: AVPictureInPictureController?
    private var availability: NSKeyValueObservation?
    private var sizing: PlayerSizing = .fit
    private var localSize: CGSize = .zero
    private var generation: Int?
    private weak var playerWindow: UIWindow?
    private var originalOrientation: PlayerOrientation?
    private var previousIdleSetting: Bool?
    /// The newest geometry request; an older one's failure is stale.
    private var rotationRequest = 0
    fileprivate private(set) var orientation: PlayerOrientationPreference?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        clipsToBounds = true
        layer.addSublayer(playerLayer)
    }

    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        playerLayer.frame = bounds
        CATransaction.commit()
        guard let hosted else { return }
        hosted.bounds = CGRect(origin: .zero, size: bounds.size)
        hosted.center = CGPoint(x: bounds.midX, y: bounds.midY)
        // The local sample-buffer display already preserves aspect. Scale
        // that same surface, including its subtitles, without copying frames.
        guard sizing != .fit, localSize.width > 0, localSize.height > 0, !bounds.isEmpty else {
            hosted.transform = .identity
            return
        }
        let fit = AVMakeRect(aspectRatio: localSize, insideRect: bounds)
        guard fit.width > 0, fit.height > 0 else { return }
        let x = bounds.width / fit.width
        let y = bounds.height / fit.height
        hosted.transform = sizing == .zoom
            ? CGAffineTransform(scaleX: max(x, y), y: max(x, y))
            : CGAffineTransform(scaleX: x, y: y)
    }

    func update(_ controller: PlayerController, display: PlayerDisplay) {
        self.display = display
        display.surface = self
        let preference = controller.preferences?.value(SettingsPreferenceKeys.playerOrientation)
        if orientation != preference {
            orientation = preference
            updateRotation()
        }
        let replay = controller.cut.excerpt?.phase
        let awake = controller.status == .playing || controller.status == .buffering || controller.awaitsServer
            || replay == .opening || replay == .playing
        keepAwake(awake)
        let owner = controller.owner
        let engine = controller.engine
        if generation != controller.playbackGeneration || self.owner !== owner ||
            (engine == .primary) != (playerLayer.player != nil) || (engine == .local) != (hosted != nil) {
            detach()
            generation = controller.playbackGeneration
            self.owner = owner
            if engine == .local {
                let local = owner.localSurface
                local.removeFromSuperview()
                local.autoresizingMask = []
                addSubview(local)
                hosted = local
            } else if engine == .primary {
                attach(owner.player)
            }
            setNeedsLayout()
        }
        if sizing != display.sizing {
            sizing = display.sizing
            playerLayer.videoGravity = sizing.gravity
            setNeedsLayout()
        }
        if hosted != nil, sizing != .fit, localSize == .zero {
            localSize = owner.localVideoSize
            setNeedsLayout()
        }
        updatePictureInPicture(enabled: engine == .primary && controller.canChangePlayback)
    }

    private func attach(_ player: AVPlayer) {
        playerLayer.player = player
        let active = binding
        displayObservation = playerLayer.observe(\.isReadyForDisplay, options: [.initial, .new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self, self.binding == active, self.playerLayer.isReadyForDisplay,
                      let owner = self.owner, self.playerLayer.player === owner.player,
                      let item = owner.player.currentItem else { return }
                owner.primaryDisplayReady(item)
            }
        }
    }

    private func detach() {
        binding = UUID()
        updatePictureInPicture(enabled: false)
        displayObservation?.invalidate()
        displayObservation = nil
        playerLayer.player = nil
        owner = nil
        if let hosted, hosted.superview === self {
            hosted.transform = .identity
            hosted.removeFromSuperview()
        }
        hosted = nil
        localSize = .zero
    }

    func retire() {
        detach()
        keepAwake(false)
        releaseWindow()
        display?.surface = nil
        display = nil
    }

    private func keepAwake(_ awake: Bool) {
        if awake && previousIdleSetting == nil {
            previousIdleSetting = UIApplication.shared.isIdleTimerDisabled
            UIApplication.shared.isIdleTimerDisabled = true
        } else if !awake, let previousIdleSetting {
            UIApplication.shared.isIdleTimerDisabled = previousIdleSetting
            self.previousIdleSetting = nil
        }
    }

    // MARK: Picture in Picture

    private func updatePictureInPicture(enabled: Bool) {
        guard enabled else {
            guard let picture else { return }
            availability?.invalidate()
            availability = nil
            picture.delegate = nil
            picture.stopPictureInPicture()
            self.picture = nil
            Task { @MainActor [weak self] in
                guard let self, self.picture == nil else { return }
                self.display?.pictureInPicturePossible = false
            }
            return
        }
        guard picture == nil, AVPictureInPictureController.isPictureInPictureSupported(),
              let picture = AVPictureInPictureController(playerLayer: playerLayer) else { return }
        self.picture = picture
        picture.delegate = self
        availability = picture.observe(\.isPictureInPicturePossible, options: [.initial, .new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self, let picture = self.picture else { return }
                self.display?.pictureInPicturePossible = picture.isPictureInPicturePossible
            }
        }
    }

    func startPictureInPicture() {
        guard let picture, picture.isPictureInPicturePossible else { return }
        picture.startPictureInPicture()
    }

    nonisolated func pictureInPictureController(_ controller: AVPictureInPictureController,
                                                failedToStartPictureInPictureWithError error: any Error) {
        let identifier = ObjectIdentifier(controller)
        Task { @MainActor [weak self] in
            guard let self, let picture = self.picture, ObjectIdentifier(picture) == identifier else { return }
            self.display?.message = "Picture in Picture is unavailable right now."
        }
    }

    // MARK: Window geometry

    var currentOrientation: PlayerOrientation? {
        switch window?.windowScene?.interfaceOrientation {
        case .portrait: .portrait
        case .landscapeLeft: .landscapeLeft
        case .landscapeRight: .landscapeRight
        default: nil
        }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window !== playerWindow else { return }
        releaseWindow()
        guard let window else { return }
        playerWindow = window
        originalOrientation = currentOrientation
        FerrexClientDelegate.players.setObject(self, forKey: window)
        updateRotation()
    }

    private func updateRotation() {
        guard let playerWindow, let orientation else { return }
        rotate(playerWindow, to: orientation.supportedInterfaceOrientations)
    }

    private func releaseWindow() {
        guard let playerWindow, FerrexClientDelegate.players.object(forKey: playerWindow) === self else { return }
        FerrexClientDelegate.players.removeObject(forKey: playerWindow)
        if orientation?.locked == true {
            rotate(playerWindow, to: originalOrientation?.interfaceOrientations ?? .allButUpsideDown)
        }
        self.playerWindow = nil
    }

    /// A geometry request made while the player's full-screen cover is still
    /// presenting (or while another rotation runs) can fail even though the
    /// scene then takes the locked orientation, which it does whatever the
    /// device's rotation lock says. So a failure waits for the transition to
    /// settle and asks once more; only a lock still unmet after that says so.
    private func rotate(_ window: UIWindow, to mask: UIInterfaceOrientationMask, retrying: Bool = false) {
        rotationRequest &+= 1
        let request = rotationRequest
        var top = window.rootViewController
        while let presented = top?.presentedViewController { top = presented }
        top?.setNeedsUpdateOfSupportedInterfaceOrientations()
        window.windowScene?.requestGeometryUpdate(.iOS(interfaceOrientations: mask)) { [weak self] _ in
            Task { @MainActor [weak self] in
                try? await Task.sleep(for: .milliseconds(700))
                guard let self, self.rotationRequest == request, let playerWindow = self.playerWindow,
                      let orientation = self.orientation, orientation.locked,
                      orientation.orientation != self.currentOrientation else { return }
                if retrying {
                    self.display?.message = "This orientation is unavailable right now."
                } else {
                    self.rotate(playerWindow, to: orientation.supportedInterfaceOrientations, retrying: true)
                }
            }
        }
    }
}
