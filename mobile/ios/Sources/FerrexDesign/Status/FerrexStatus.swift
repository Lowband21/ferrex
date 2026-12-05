import SwiftUI

/// Status and recovery tones shared by bands, toasts and actions (Android
/// `FerrexStatusTone`).
public enum FerrexStatusTone: CaseIterable, Sendable {
    case primary, secondary, retry, destructiveReset, cache, staleOffline, error

    /// The tone's colors, derived from the scheme exactly as Android's
    /// `FerrexStatusTone.colors()` derives them.
    public var colors: FerrexStatusColors {
        switch self {
        case .primary:
            FerrexStatusColors(container: FerrexSchemeRole.primaryContainer.argb.withOpacity(FerrexTokens.alphaStatusPrimaryContainer),
                               content: FerrexSchemeRole.onSurface.argb,
                               accent: FerrexSchemeRole.primary.argb,
                               border: FerrexSchemeRole.primary.argb.withOpacity(0.72))
        case .secondary:
            FerrexStatusColors(container: FerrexSchemeRole.surfaceVariant.argb.withOpacity(FerrexTokens.alphaStatusSecondaryContainer),
                               content: FerrexSchemeRole.onSurface.argb,
                               accent: FerrexSchemeRole.secondary.argb,
                               border: FerrexSchemeRole.outline.argb.withOpacity(0.65))
        case .retry:
            FerrexStatusColors(container: FerrexSchemeRole.primaryContainer.argb.withOpacity(0.24),
                               content: FerrexSchemeRole.onSurface.argb,
                               accent: FerrexSchemeRole.primary.argb,
                               border: FerrexSchemeRole.primary.argb)
        case .destructiveReset:
            FerrexStatusColors(container: FerrexSchemeRole.errorContainer.argb.withOpacity(0.48),
                               content: FerrexSchemeRole.onErrorContainer.argb,
                               accent: FerrexSchemeRole.error.argb,
                               border: FerrexSchemeRole.error.argb)
        case .cache:
            FerrexStatusColors(container: FerrexSchemeRole.primaryContainer.argb.withOpacity(0.34),
                               content: FerrexSchemeRole.onSurface.argb,
                               accent: FerrexSchemeRole.secondary.argb,
                               border: FerrexSchemeRole.secondary.argb.withOpacity(0.8))
        case .staleOffline:
            FerrexStatusColors(container: FerrexSchemeRole.surfaceVariant.argb.withOpacity(0.52),
                               content: FerrexSchemeRole.onSurfaceVariant.argb,
                               accent: FerrexColorRole.textMuted.argb,
                               border: FerrexSchemeRole.outline.argb.withOpacity(0.52))
        case .error:
            FerrexStatusColors(container: FerrexSchemeRole.errorContainer.argb.withOpacity(0.58),
                               content: FerrexSchemeRole.onErrorContainer.argb,
                               accent: FerrexSchemeRole.error.argb,
                               border: FerrexSchemeRole.error.argb)
        }
    }

    /// The icon a band or toast of this tone leads with.
    public var icon: FerrexIcon {
        switch self {
        case .primary, .secondary: .status
        case .retry: .refresh
        case .destructiveReset, .error: .error
        case .cache: .image
        case .staleOffline: .offline
        }
    }
}

/// A tone's container, content, accent and border colors.
public struct FerrexStatusColors: Equatable, Sendable {
    public let container: FerrexARGB
    public let content: FerrexARGB
    public let accent: FerrexARGB
    public let border: FerrexARGB
}

/// An inline status band (Android `FerrexStatusCard`): a flat, square,
/// tone-filled slab with a title, copy, an optional spinner and an optional
/// action. VoiceOver reads title and copy as one element.
public struct FerrexStatusBand: View {
    private let title: String
    private let message: String?
    private let tone: FerrexStatusTone
    private let isLoading: Bool
    private let action: FerrexStatusAction?

    public init(_ title: String, message: String? = nil, tone: FerrexStatusTone = .secondary,
                isLoading: Bool = false, action: FerrexStatusAction? = nil) {
        self.title = title
        self.message = message
        self.tone = tone
        self.isLoading = isLoading
        self.action = action
    }

    public var body: some View {
        let colors = tone.colors
        VStack(alignment: .leading, spacing: FerrexSpace.sm) {
            VStack(alignment: .leading, spacing: FerrexSpace.sm) {
                HStack(spacing: FerrexSpace.sm) {
                    if isLoading {
                        ProgressView()
                            .tint(colors.accent.color)
                    } else {
                        Image(ferrexIcon: tone.icon)
                            .foregroundStyle(colors.accent.color)
                    }
                    Text(title)
                        .ferrexFont(.titleSmall)
                        .foregroundStyle(colors.accent.color)
                }
                if let message {
                    Text(message)
                        .ferrexFont(.bodyMedium)
                        .foregroundStyle(colors.content.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .accessibilityElement(children: .combine)
            if let action {
                FerrexActionButton(action.label, icon: action.icon, role: action.role, action: action.perform)
            }
        }
        .padding(FerrexSpace.lg)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(colors.container.color)
    }
}

/// What a whole-area state view stands for.
public enum FerrexStateKind: Sendable {
    case loading, empty, error, offline

    var icon: FerrexIcon? {
        switch self {
        case .loading: nil
        case .empty: .empty
        case .error: .error
        case .offline: .offline
        }
    }

    var iconRole: FerrexColorRole {
        switch self {
        case .loading, .empty: .muted
        case .error: .error
        case .offline: .textMuted
        }
    }
}

/// A centered state for a whole surface or section: loading, empty, error or
/// offline, with copy and an optional recovery action.
public struct FerrexStateView: View {
    private let kind: FerrexStateKind
    private let title: String
    private let message: String?
    private let action: FerrexStatusAction?
    @ScaledMetric(relativeTo: .largeTitle) private var iconSize: CGFloat = 32

    public init(_ kind: FerrexStateKind, title: String, message: String? = nil, action: FerrexStatusAction? = nil) {
        self.kind = kind
        self.title = title
        self.message = message
        self.action = action
    }

    public var body: some View {
        VStack(spacing: FerrexSpace.md) {
            VStack(spacing: FerrexSpace.md) {
                if let icon = kind.icon {
                    Image(ferrexIcon: icon)
                        .font(.system(size: iconSize, weight: .light))
                        .foregroundStyle(.ferrex(kind.iconRole))
                } else {
                    ProgressView()
                        .controlSize(.large)
                        .tint(.ferrex(.accent))
                }
                Text(title)
                    .ferrexFont(.titleMedium)
                    .foregroundStyle(.ferrex(.text))
                if let message {
                    Text(message)
                        .ferrexFont(.bodyMedium)
                        .foregroundStyle(.ferrex(.muted))
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .multilineTextAlignment(.center)
            .accessibilityElement(children: .combine)
            if let action {
                FerrexActionButton(action.label, icon: action.icon, role: action.role, action: action.perform)
            }
        }
        .padding(FerrexSpace.xxl)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// A small inline spinner with a spoken label.
public struct FerrexLoadingIndicator: View {
    private let label: String

    public init(_ label: String = "Loading") {
        self.label = label
    }

    public var body: some View {
        ProgressView()
            .tint(.ferrex(.accent))
            .accessibilityLabel(label)
    }
}
