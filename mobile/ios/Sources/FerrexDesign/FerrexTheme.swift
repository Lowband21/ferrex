import SwiftUI

/// The design system's entry point: wraps the client's root view, installs
/// the dependencies components read from the environment and applies the
/// app-wide appearance (dark, accent tint, primary text, Inter body text).
///
/// Its one dependency is the artwork source (`FerrexImageSource`), which the
/// client data layer supplies; until then `FerrexNoImageSource` is the seam.
/// Pass a `FerrexToastCenter` to show toasts over the root content. SwiftUI
/// presents sheets and full-screen covers above the root, where a root toast
/// would be hidden, so a sheet whose flow posts toasts also applies
/// `ferrexToastHost(_:)` to its own content.
public struct FerrexThemeRoot<Content: View>: View {
    private let imageSource: any FerrexImageSource
    private let toasts: FerrexToastCenter?
    private let content: Content

    public init(imageSource: any FerrexImageSource = FerrexNoImageSource(), toasts: FerrexToastCenter? = nil,
                @ViewBuilder content: () -> Content) {
        self.imageSource = imageSource
        self.toasts = toasts
        self.content = content()
    }

    public var body: some View {
        // One branch, so a toast centre that appears later keeps the content's identity and state.
        content.ferrexToastHost(toasts).ferrexTheme(imageSource: imageSource)
    }
}

extension View {
    /// The client appearance and environment, for roots that cannot wrap in
    /// `FerrexThemeRoot`.
    public func ferrexTheme(imageSource: any FerrexImageSource = FerrexNoImageSource()) -> some View {
        environment(\.ferrexImageSource, imageSource)
            .ferrexFont(.bodyLarge)
            .foregroundStyle(.ferrex(.text))
            .tint(.ferrex(.accent))
            .preferredColorScheme(.dark)
    }
}
