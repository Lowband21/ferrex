import SwiftUI

/// A hint or error under a field.
public enum FerrexFieldMessage: Equatable, Sendable {
    case hint(String)
    case error(String)

    public var text: String {
        switch self {
        case .hint(let text), .error(let text): text
        }
    }

    public var isError: Bool {
        if case .error = self { return true }
        return false
    }
}

/// The colors of a field's chrome for its state: an error outranks focus.
public struct FerrexFieldChrome: Equatable, Sendable {
    public let label: FerrexColorRole
    public let underline: FerrexColorRole
    public let message: FerrexColorRole

    public init(isFocused: Bool, message: FerrexFieldMessage?, isEnabled: Bool = true) {
        if !isEnabled {
            label = .disabledMuted
            underline = .slateLine
        } else if message?.isError == true {
            label = .error
            underline = .error
        } else if isFocused {
            label = .accent
            underline = .accent
        } else {
            label = .muted
            underline = .slateLine
        }
        self.message = message?.isError == true ? .error : .muted
    }
}

/// Field chrome around any native text input: a label above, an optional
/// leading icon and trailing accessory, an underline (never a box) that turns
/// accent on focus and red on error, and the message below. The input itself
/// stays a native `TextField` or `SecureField`, so keyboard type, content
/// type, submit label and autocapitalization modifiers apply to it directly.
public struct FerrexField<Input: View, Trailing: View>: View {
    private let label: String
    private let icon: FerrexIcon?
    private let message: FerrexFieldMessage?
    private let isFocused: Bool
    private let input: Input
    private let trailing: Trailing
    @Environment(\.isEnabled) private var isEnabled

    /// - Parameter isFocused: the caller's focus state for `input`.
    public init(_ label: String, icon: FerrexIcon? = nil, message: FerrexFieldMessage? = nil, isFocused: Bool,
                @ViewBuilder input: () -> Input, @ViewBuilder trailing: () -> Trailing) {
        self.label = label
        self.icon = icon
        self.message = message
        self.isFocused = isFocused
        self.input = input()
        self.trailing = trailing()
    }

    public var body: some View {
        let chrome = FerrexFieldChrome(isFocused: isFocused, message: message, isEnabled: isEnabled)
        VStack(alignment: .leading, spacing: FerrexSpace.xs) {
            Text(label)
                .ferrexFont(.labelMedium)
                .foregroundStyle(.ferrex(chrome.label))
                .accessibilityHidden(true)
            HStack(spacing: FerrexSpace.sm) {
                if let icon {
                    Image(ferrexIcon: icon)
                        .foregroundStyle(.ferrex(.muted))
                        .accessibilityHidden(true)
                }
                input
                    .ferrexFont(.bodyLarge)
                    .foregroundStyle(.ferrex(isEnabled ? .text : .disabledMuted))
                    .tint(.ferrex(.accent))
                    // An error is part of what the field is, so VoiceOver reads it
                    // with the label even with hints off; a hint stays a hint.
                    .accessibilityLabel(errorText.map { "\(label), error: \($0)" } ?? label)
                    .accessibilityHint(message?.isError == true ? "" : message?.text ?? "")
                trailing
            }
            .frame(minHeight: FerrexMetrics.minimumTouchTarget)
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(.ferrex(chrome.underline))
                    .frame(height: isFocused || message?.isError == true ? FerrexMetrics.selectionRule : FerrexMetrics.hairline)
            }
            if let message {
                Text(message.text)
                    .ferrexFont(.bodySmall)
                    .foregroundStyle(.ferrex(chrome.message))
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityHidden(true)
            }
        }
        .onChange(of: errorText) { _, error in
            if let error { AccessibilityNotification.Announcement(error).post() }
        }
    }

    private var errorText: String? {
        guard let message, message.isError else { return nil }
        return message.text
    }
}

extension FerrexField where Trailing == EmptyView {
    public init(_ label: String, icon: FerrexIcon? = nil, message: FerrexFieldMessage? = nil, isFocused: Bool,
                @ViewBuilder input: () -> Input) {
        self.init(label, icon: icon, message: message, isFocused: isFocused, input: input) { EmptyView() }
    }
}

/// A ready-made labelled text field with a clear button, plain or secure.
/// Apply `.keyboardType`, `.textContentType`, `.textInputAutocapitalization`
/// and `.submitLabel` to it as to a `TextField`.
public struct FerrexTextField: View {
    private let label: String
    private let prompt: String?
    private let icon: FerrexIcon?
    private let isSecure: Bool
    private let message: FerrexFieldMessage?
    @Binding private var text: String
    @FocusState private var isFocused: Bool

    public init(_ label: String, text: Binding<String>, prompt: String? = nil, icon: FerrexIcon? = nil,
                isSecure: Bool = false, message: FerrexFieldMessage? = nil) {
        self.label = label
        _text = text
        self.prompt = prompt
        self.icon = icon
        self.isSecure = isSecure
        self.message = message
    }

    public var body: some View {
        FerrexField(label, icon: icon, message: message, isFocused: isFocused) {
            Group {
                if isSecure {
                    SecureField(label, text: $text, prompt: promptText)
                } else {
                    TextField(label, text: $text, prompt: promptText)
                }
            }
            .focused($isFocused)
        } trailing: {
            if isFocused && !text.isEmpty {
                FerrexIconButton(.clear, label: "Clear \(label)") { text = "" }
            }
        }
    }

    private var promptText: Text? {
        prompt.map { Text($0).foregroundStyle(.ferrex(.textMuted)) }
    }
}
