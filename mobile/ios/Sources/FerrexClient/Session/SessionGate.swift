import SwiftUI
import UIKit

/// What the root shows before and after sign-in; the shell is its content.
///
/// The gate owns the app's one `SessionModel` over the runtime
/// `SessionLaunchMode` allows: the product `LiveSessionRuntime` for a user
/// launch, an inert one while FerrexApp hosts tests (so nothing live starts
/// there). It puts the model into its content's environment
/// (`@Environment(SessionModel.self)`): the shell binds navigation to
/// `contentAuthority`, and data slices use its request seam. Code above the
/// gate hears every state and cache clear through `SessionGateHooks`.
///
/// The signed-in content stays mounted, keyed by server and account, through
/// its session's reconnects; Change server opens over it and Cancel returns to
/// it. Sign-in is device-bound (U3, in FerrexFoundation); a chosen device name,
/// PIN flows (U10) and TV authorization are typed seams (`SessionPendingFeature`).
struct SessionGate<Content: View>: View {
    @ViewBuilder let content: () -> Content
    @State private var holder = SessionModelHolder()

    var body: some View {
        SessionGateView(model: holder.model, content: content)
    }
}

/// Builds the gate's model on first use, so a gate SwiftUI re-creates never
/// builds a second runtime.
@MainActor
final class SessionModelHolder {
    private var built: SessionModel?

    var model: SessionModel {
        if let built { return built }
        let model = SessionModel(runtime: SessionLaunchMode.current.makeRuntime())
        built = model
        return model
    }
}

/// The gate for a given model: the content when a session is verified, the
/// session screen for the route above it otherwise.
struct SessionGateView<Content: View>: View {
    let model: SessionModel
    @ViewBuilder let content: () -> Content
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.sessionGateHooks) private var hooks
    @State private var shownStatus: String? = nil

    var body: some View {
        let covered = model.route != .content
        ZStack {
            SessionPalette.canvas.ignoresSafeArea()
            if let key = model.contentKey {
                content()
                    .id(key)
                    .accessibilityHidden(covered)
                    .overlay(alignment: .top) {
                        if let shownStatus, !covered {
                            SessionStatusStrip(text: shownStatus)
                                .padding(.top, SessionPalette.gapSmall)
                                .transition(.opacity)
                        }
                    }
            }
            if covered {
                SessionSurface(model: model)
                    .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: model.route)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: shownStatus)
        // A whole surface was swapped: VoiceOver moves to the new screen.
        .onChange(of: model.route) { _, _ in UIAccessibility.post(notification: .screenChanged, argument: nil) }
        .onChange(of: shownStatus) { _, status in
            if let status { UIAccessibility.post(notification: .announcement, argument: status) }
        }
        .environment(model)
        .task {
            model.attach(hooks)
            model.start()
        }
        .task(id: model.contentStatus) {
            // Show the line only when a reconnect or outage lasts; a quick
            // one ends before it would appear.
            shownStatus = nil
            guard let status = model.contentStatus else { return }
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { shownStatus = status }
        }
    }
}

/// The session screen for the current route.
struct SessionSurface: View {
    let model: SessionModel

    var body: some View {
        Group {
            switch model.route {
            case .loading:
                SessionLoadingView(server: model.currentServer)
            case .connect(let cancellable):
                SessionConnectView(model: model, cancellable: cancellable)
            case .signIn(let server):
                SessionSignInView(model: model, server: server)
            case .recovery(let failure):
                SessionRecoveryView(model: model, failure: failure)
            case .content:
                Color.clear
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background { SessionPalette.canvas.ignoresSafeArea() }
        .foregroundStyle(SessionPalette.text)
    }
}

/// A quiet line over the content while its session reconnects.
struct SessionStatusStrip: View {
    let text: String

    var body: some View {
        HStack(spacing: SessionPalette.gapSmall) {
            ProgressView()
                .controlSize(.small)
                .tint(SessionPalette.muted)
            Text(text)
                .font(.footnote.weight(.medium))
                .foregroundStyle(SessionPalette.text)
        }
        .padding(.horizontal, SessionPalette.gap)
        .padding(.vertical, SessionPalette.gapSmall)
        .background(.ultraThinMaterial, in: Capsule())
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.updatesFrequently)
    }
}
