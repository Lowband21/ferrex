import SwiftUI

/// A report from the current screen. The feature owns the operation and any
/// retry, so dismissing a report can never throw away a draft or replay a write.
public struct FerrexFeedback {
    public enum Kind: Hashable {
        case alert, toast, warningToast
    }

    struct Key: Hashable {
        let kind: Kind
        let subject: String
        let title: String
        let message: String
        let actionLabel: String?
    }

    let key: Key
    let action: FerrexStatusAction?
    let onDismiss: (@MainActor () -> Void)?
    var canReview: Bool { action != nil || key.kind == .warningToast }

    public init(_ title: String, _ message: String? = nil, kind: Kind = .alert,
                subject: String = "", action: FerrexStatusAction? = nil,
                onDismiss: (@MainActor () -> Void)? = nil) {
        key = Key(kind: kind, subject: subject, title: title, message: message ?? "", actionLabel: action?.label)
        self.action = action
        self.onDismiss = onDismiss
    }
}

/// Retain acknowledgements only while the underlying condition persists.
/// A later failure of a new request can have exactly the same explanation.
struct FeedbackHistory {
    typealias Key = FerrexFeedback.Key
    private(set) var acknowledged: Set<Key> = []
    private var reviewing: Key?

    mutating func reconcile(_ keys: [Key]) {
        acknowledged.formIntersection(keys)
        if let reviewing, !keys.contains(reviewing) { self.reviewing = nil }
    }

    mutating func dismiss(_ key: Key) {
        if reviewing == key { reviewing = nil }
        acknowledged.insert(key)
    }

    mutating func review(_ key: Key) {
        reviewing = key
    }

    func next(in reports: [FerrexFeedback]) -> FerrexFeedback? {
        if let reviewing, let item = reports.first(where: { $0.key == reviewing }) { return item }
        return reports.first { $0.key.kind == .alert && !acknowledged.contains($0.key) }
    }

    func recoverable(in reports: [FerrexFeedback]) -> [FerrexFeedback] {
        var seen = Set<Key>()
        return reports.filter { $0.canReview && acknowledged.contains($0.key) && seen.insert($0.key).inserted }
    }
}

public extension View {
    /// Attach to the screen or sheet that owns the reports, outside its list.
    /// Only one alert is presented at a time. Toasts never take keyboard focus.
    func ferrexFeedback(_ reports: [FerrexFeedback], toastEdge: VerticalEdge = .bottom) -> some View {
        modifier(FerrexFeedbackHost(reports: reports, toastEdge: toastEdge))
    }

    func ferrexFeedback(_ report: FerrexFeedback?) -> some View {
        ferrexFeedback(report.map { [$0] } ?? [])
    }
}

private struct FerrexFeedbackHost: ViewModifier {
    let reports: [FerrexFeedback]
    let toastEdge: VerticalEdge
    @State private var history = FeedbackHistory()
    @State private var presented: FerrexFeedback.Key?
    @State private var center = FerrexToastCenter()
    @State private var scheduled: [FerrexFeedback.Key: FerrexToast.ID] = [:]

    func body(content: Content) -> some View {
        let next = history.next(in: reports)
        let active = reports.first { $0.key == presented }
        let recoverable = history.recoverable(in: reports)
        let toast = center.current.flatMap { current in
            reports.first { scheduled[$0.key] == current.id }
        }
        let showing = Binding(get: { active != nil }, set: { shown in
            if !shown, let active, presented == active.key {
                history.dismiss(active.key)
                presented = nil
            }
        })
        content
            .overlay(alignment: toastEdge == .top ? .topTrailing : .bottomTrailing) {
                if !recoverable.isEmpty && center.current == nil {
                    if let only = recoverable.first, recoverable.count == 1 {
                        Button { history.review(only.key) } label: { reviewIcon(1) }
                            .accessibilityLabel("Review \(only.key.title)")
                            .accessibilityValue("1 issue")
                    } else {
                        Menu {
                            ForEach(recoverable, id: \.key) { item in
                                Button {
                                    history.review(item.key)
                                } label: {
                                    Text(item.key.title)
                                    if !item.key.message.isEmpty { Text(item.key.message) }
                                }
                            }
                        } label: { reviewIcon(recoverable.count) }
                        .accessibilityLabel("Review issues")
                        .accessibilityValue(recoverable.count.formatted())
                    }
                }
            }
            .modifier(FerrexToastHost(center: next == nil && toast != nil ? center : nil,
                                      report: toast, edge: toastEdge))
            .task(id: next?.key) {
                // SwiftUI needs a dismissal between consecutive presentations.
                if presented != next?.key {
                    presented = nil
                    await Task.yield()
                    if !Task.isCancelled { presented = next?.key }
                }
            }
            .alert(active?.key.title ?? "", isPresented: showing, presenting: active) { report in
                if let action = report.action {
                    Button(action.label) { action.perform() }
                }
                Button("Dismiss", role: .cancel) { report.onDismiss?() }
            } message: { report in
                if !report.key.message.isEmpty { Text(report.key.message) }
            }
            .onChange(of: reports.map(\.key), initial: true) { _, keys in
                history.reconcile(keys)
                for (key, id) in scheduled where !keys.contains(key) {
                    center.dismiss(id)
                    scheduled[key] = nil
                }
                for report in reports where report.key.kind != .alert && scheduled[report.key] == nil {
                    let key = report.key
                    let words = key.message.isEmpty ? key.title : "\(key.title) · \(key.message)"
                    let warning = key.kind == .warningToast
                    scheduled[key] = center.enqueue(words, tone: warning ? .retry : .secondary,
                                                    actionLabel: key.actionLabel,
                                                    duration: warning || report.action != nil ? .seconds(8) : .seconds(4))
                    if report.canReview { history.dismiss(key) }
                }
            }
    }

    private func reviewIcon(_ count: Int) -> some View {
        HStack(spacing: 3) {
            Image(systemName: "exclamationmark.triangle.fill")
            Text(count.formatted()).font(.caption.monospacedDigit())
        }
            .foregroundStyle(.ferrex(.accent))
            .padding(.horizontal, FerrexSpace.sm)
            .frame(minWidth: 44, minHeight: 44)
            .background(.regularMaterial, in: Capsule())
            .padding(FerrexSpace.md)
    }
}

/// A place for validation reserved from the first keystroke. Large text scales
/// the space and long explanations remain scrollable and readable by VoiceOver.
public struct FerrexFieldGuidance: View {
    private let message: String?
    @ScaledMetric(relativeTo: .callout) private var height: CGFloat = 46

    public init(_ message: String?) {
        self.message = message
    }

    public var body: some View {
        ScrollView {
            if let message {
                Text(message)
                    .font(.callout)
                    .foregroundStyle(FerrexStatusTone.error.colors.accent.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: height)
        .accessibilityHidden(message == nil)
        .onChange(of: message) { _, message in
            if let message { AccessibilityNotification.Announcement(message).post() }
        }
    }
}
