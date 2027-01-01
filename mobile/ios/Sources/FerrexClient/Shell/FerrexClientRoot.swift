import SwiftUI
import UIKit
import FerrexDesign

/// The product client's root view; the app target presents only this.
///
/// It presents the process's composed app (`ClientAppModel.launched`): the
/// session gate over the phone shell, with every slice's model in the
/// environment. While FerrexApp hosts tests the composition is inert (no
/// network, Keychain, audio session or Rust connection starts); a debug build
/// launched with `-FerrexDevelopmentComposition` runs on the development
/// library instead of a server.
public struct FerrexClientRoot: View {
    @State private var app: ClientAppModel
    @Environment(\.scenePhase) private var scenePhase

    public init() {
        self.init(app: .launched)
    }

    init(app: ClientAppModel) {
        _app = State(initialValue: app)
    }

    public var body: some View {
        @Bindable var integrations = app.integrations
        let glance = ServerGlance(inFront: scenePhase == .active, watch: app.account.server.map { ObjectIdentifier($0) })
        // A look at the Control Center does not stop a picture that is still loading.
        let look = LookGlance(inFront: scenePhase != .background, visit: app.look?.visit)
        SessionGateView(model: app.session) {
            PhoneShellView(model: app.shell)
                .restartNotice()
                .environment(app.player)
                .environment(app.player?.party)
                .watchPartySheet(app.player?.party, player: false)
        }
        .environment(\.sessionGateHooks, app.hooks)
        .environment(app.shell)
        .environment(app.account)
        .environment(app.browse)
        .environment(\.ferrexDetail, app.detail)
        .modifier(IncomingLinkFeedback(links: app.links))
        .background { LinkPresentationAnchor(links: app.links) }
        .background { WindowTint(color: .ferrex(.accent)) }
        .onOpenURL { url in app.links.receive(url.absoluteString) }
        .onChange(of: app.shell.view.restore) { _, _ in app.links.resume() }
        .onChange(of: app.session.isBusy) { _, busy in if !busy { app.links.resume() } }
        .sheet(item: $integrations.panel) { panel in
            NavigationStack {
                switch panel {
                case .pin(let model): PINSetupView(model: model)
                case .tv(let approval): TVApprovalView(approval: approval, setup: integrations.openPINSetup)
                case .setup(let setup): TVSetupView(model: setup)
                case .diagnostics:
                    SettingsDiagnosticsView(model: app.account)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button("Close") { integrations.panel = nil }
                            }
                        }
                }
            }
        }
        // The player covers everything while it is presented; dismissing it closes playback.
        .fullScreenCover(isPresented: Binding(get: { app.player?.presented ?? false },
                                              set: { presented in if !presented { app.player?.close() } }),
                         onDismiss: {
                             app.player?.party?.playerDismissed()
                             app.links.resume()
                         }) {
            if let player = app.player {
                PlayerScreen(controller: player).restartNotice().environment(player.party)
            }
        }
        // The design system's appearance: dark, accent tint, primary text.
        .tint(.ferrex(.accent))
        .foregroundStyle(.ferrex(.text))
        .preferredColorScheme(.dark)
        .task(id: glance) {
            if glance.inFront { await app.account.server?.glance() }
        }
        .task(id: look) {
            if look.inFront { await app.look?.watch() }
        }
        .onChange(of: scenePhase) { _, phase in
            // Android saves at onSaveInstanceState; iOS can end a suspended app
            // without notice, so the app saves whenever the scene leaves the foreground.
            if phase == .active { app.diagnostics?.log.record(.foreground) }
            if phase == .background {
                app.diagnostics?.log.record(.background)
                integrations.background()
                app.links.clear()
            }
            if phase != .active { app.saveState() }
        }
    }
}

/// The sign on Account is asked for when the app comes to the front or another login is ready.
private struct ServerGlance: Hashable {
    let inFront: Bool
    let watch: ObjectIdentifier?
}

/// The look is asked for when the app comes to the front or an account is ready.
private struct LookGlance: Hashable {
    let inFront: Bool
    let visit: LookWatch.Visit?
}

/// Alerts and other parts of the system over the app take their color from the window.
private struct WindowTint: UIViewRepresentable {
    let color: Color

    final class Anchor: UIView {
        var color: UIColor? {
            didSet { window?.tintColor = color }
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            window?.tintColor = color
        }
    }

    func makeUIView(context: Context) -> Anchor {
        let anchor = Anchor(frame: .zero)
        anchor.isUserInteractionEnabled = false
        anchor.accessibilityElementsHidden = true
        return anchor
    }

    func updateUIView(_ anchor: Anchor, context: Context) {
        anchor.color = UIColor(color)
    }
}

/// A page can present its own sheet or confirmation without changing the
/// shell caller. Observe only the receiving window. A full-screen presentation
/// can temporarily detach the presenting view from that window.
private struct LinkPresentationAnchor: UIViewRepresentable {
    let links: IncomingLinks

    final class Anchor: UIView {
        weak var host: UIWindow?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if let window { host = window }
        }
    }

    func makeUIView(context: Context) -> Anchor {
        let anchor = Anchor(frame: .zero)
        anchor.isUserInteractionEnabled = false
        anchor.accessibilityElementsHidden = true
        return anchor
    }

    func updateUIView(_ anchor: Anchor, context: Context) {
        links.presentingLocalSheet = { [weak anchor] in
            anchor?.host?.rootViewController?.presentedViewController != nil
        }
    }
}
