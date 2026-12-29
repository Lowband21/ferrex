import Observation
import SwiftUI

/// One transient notice (Android's snackbars, such as the collection save
/// notice): copy, a tone, an optional action and how long it stays.
public struct FerrexToast: Identifiable, Equatable, Sendable {
    public let id: UInt64
    public let message: String
    public let tone: FerrexStatusTone
    public let actionLabel: String?
    public let duration: Duration
}

/// The app's toast queue: one toast shows at a time, in arrival order; an
/// identical toast without an action already showing or waiting is not added
/// again. A toast with an action is always its own, so each caller's action
/// runs (Android shows one snackbar per notice). Expiry
/// sleeps through an injected clock, so tests never wait in real time.
@MainActor
@Observable
public final class FerrexToastCenter {
    nonisolated public static let defaultDuration: Duration = .seconds(4)

    /// The toast on screen, if any.
    public private(set) var current: FerrexToast?
    /// Toasts waiting their turn.
    public private(set) var waiting: [FerrexToast] = []
    @ObservationIgnored private var actions: [FerrexToast.ID: @MainActor () -> Void] = [:]
    @ObservationIgnored private var nextID: UInt64 = 1
    private let pause: @Sendable (Duration) async throws -> Void

    /// - Parameter sleep: waits out a toast's duration; tests pass one that
    ///   returns at once.
    public init(sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }) {
        pause = sleep
    }

    /// Queues a toast and returns its id (the existing id for a duplicate
    /// without an action).
    @discardableResult
    public func show(_ message: String, tone: FerrexStatusTone = .secondary, action: FerrexStatusAction? = nil,
                     duration: Duration = FerrexToastCenter.defaultDuration) -> FerrexToast.ID {
        if action == nil, let existing = ([current].compactMap { $0 } + waiting).first(where: {
            $0.message == message && $0.tone == tone && $0.actionLabel == nil
        }) {
            return existing.id
        }
        let id = enqueue(message, tone: tone, actionLabel: action?.label, duration: duration)
        if let action { actions[id] = action.perform }
        return id
    }

    /// Screen-owned reports provide the current action when tapped. Queue
    /// just their label, so the toast can't replay an old request.
    func enqueue(_ message: String, tone: FerrexStatusTone, actionLabel: String?,
                 duration: Duration) -> FerrexToast.ID {
        let toast = FerrexToast(id: nextID, message: message, tone: tone, actionLabel: actionLabel, duration: duration)
        nextID += 1
        if current == nil {
            current = toast
        } else {
            waiting.append(toast)
        }
        return toast.id
    }

    /// Removes a toast, showing the next one if it was on screen.
    public func dismiss(_ id: FerrexToast.ID) {
        actions[id] = nil
        if current?.id == id {
            current = waiting.isEmpty ? nil : waiting.removeFirst()
        } else {
            waiting.removeAll { $0.id == id }
        }
    }

    /// Runs a toast's action, then dismisses it.
    public func performAction(_ id: FerrexToast.ID) {
        let action = actions[id]
        dismiss(id)
        action?()
    }

    func respond(to id: FerrexToast.ID, report: FerrexFeedback?, perform: Bool) {
        guard current?.id == id else { return }
        if let report {
            dismiss(id)
            if perform { report.action?.perform() } else { report.onDismiss?() }
        } else if perform {
            performAction(id)
        } else {
            dismiss(id)
        }
    }

    /// Waits out a showing toast's duration, then dismisses it unless it has
    /// already gone or the wait was cancelled. The host calls this per toast.
    public func expire(_ id: FerrexToast.ID) async {
        guard let toast = current, toast.id == id else { return }
        do {
            try await pause(toast.duration)
        } catch {
            return
        }
        guard current?.id == id, !Task.isCancelled else { return }
        dismiss(id)
    }
}

extension View {
    /// Shows `center`'s toasts over the bottom of this view. Toasts announce
    /// themselves to VoiceOver; while VoiceOver runs, a toast with an action
    /// stays until it is acted on or closed.
    /// A nil centre shows nothing and keeps the view's identity.
    public func ferrexToastHost(_ center: FerrexToastCenter?, at edge: VerticalEdge = .bottom) -> some View {
        modifier(FerrexToastHost(center: center, edge: edge))
    }
}

struct FerrexToastHost: ViewModifier {
    let center: FerrexToastCenter?
    var report: FerrexFeedback? = nil
    var edge: VerticalEdge = .bottom
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOverEnabled

    func body(content: Content) -> some View {
        content
            .overlay(alignment: edge == .top ? .top : .bottom) {
                if let center, let toast = center.current {
                    FerrexToastView(toast: toast,
                                    onAction: { center.respond(to: toast.id, report: report, perform: true) },
                                    onClose: { center.respond(to: toast.id, report: report, perform: false) })
                        .padding(.horizontal, FerrexSpace.md)
                        .padding(edge == .top ? Edge.Set.top : Edge.Set.bottom, FerrexSpace.md)
                        .transition(FerrexMotion.transition(from: edge == .top ? .top : .bottom, reduceMotion: reduceMotion))
                        .id(toast.id)
                        .task(id: toast.id) {
                            if voiceOverEnabled && toast.actionLabel != nil { return }
                            await center.expire(toast.id)
                        }
                }
            }
            .animation(FerrexMotion.animation(.surface, reduceMotion: reduceMotion), value: center?.current?.id)
            .onChange(of: center?.current?.id) { _, _ in
                if let toast = center?.current {
                    AccessibilityNotification.Announcement(toast.message).post()
                }
            }
    }
}

/// A transient overlay. Keep actions reachable even with large text.
struct FerrexToastView: View {
    let toast: FerrexToast
    let onAction: @MainActor () -> Void
    let onClose: @MainActor () -> Void

    private var copy: some View {
        Text(verbatim: toast.message)
            .ferrexFont(.bodyMedium)
            .foregroundStyle(.ferrex(.text))
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, FerrexSpace.sm)
    }

    var body: some View {
        let colors = toast.tone.colors
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: FerrexSpace.sm) {
                Image(ferrexIcon: toast.tone.icon)
                    .foregroundStyle(colors.accent.color)
                    .frame(minHeight: 44)
                    .accessibilityHidden(true)
                ViewThatFits(in: .vertical) {
                    copy.fixedSize(horizontal: false, vertical: true)
                    ScrollView { copy }.scrollBounceBehavior(.basedOnSize)
                }
                .frame(minHeight: 44, maxHeight: 156, alignment: .center)
                .fixedSize(horizontal: false, vertical: true)
                FerrexIconButton(.close, label: "Dismiss", action: onClose)
            }
            if let actionLabel = toast.actionLabel {
                FerrexActionButton(actionLabel, role: .primary, action: onAction)
                    .padding(.bottom, FerrexSpace.sm)
            }
        }
        .padding(.leading, FerrexSpace.lg)
        .frame(maxWidth: 520)
        .background(.ferrex(.drawer))
        .overlay(alignment: .leading) {
            Rectangle().fill(colors.accent.color).frame(width: FerrexMetrics.selectionRule)
        }
        .accessibilityElement(children: .contain)
    }
}
