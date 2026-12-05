import SwiftUI

/// The body of a sheet: a header row (title as a VoiceOver heading, optional
/// subtitle, close button), a hairline, then scrolling content on the drawer
/// color. Present it with `.ferrexSheet`.
public struct FerrexSheet<Content: View>: View {
    private let title: String
    private let subtitle: String?
    private let onClose: (@MainActor () -> Void)?
    private let content: Content

    /// - Parameter onClose: dismisses the sheet; nil hides the close button
    ///   (the drag indicator still dismisses).
    public init(_ title: String, subtitle: String? = nil, onClose: (@MainActor () -> Void)? = nil,
                @ViewBuilder content: () -> Content) {
        self.title = title
        self.subtitle = subtitle
        self.onClose = onClose
        self.content = content()
    }

    public var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .center, spacing: FerrexSpace.sm) {
                VStack(alignment: .leading, spacing: FerrexSpace.xxs) {
                    Text(title)
                        .ferrexFont(.titleMedium)
                        .foregroundStyle(.ferrex(.text))
                        .accessibilityAddTraits(.isHeader)
                    if let subtitle {
                        Text(subtitle)
                            .ferrexFont(.bodySmall)
                            .foregroundStyle(.ferrex(.muted))
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if let onClose {
                    FerrexIconButton(.close, label: "Close", action: onClose)
                }
            }
            .padding(.leading, FerrexSpace.lg)
            .padding(.trailing, FerrexSpace.xs)
            .padding(.vertical, FerrexSpace.xs)
            FerrexDivider(.headerDivider)
            ScrollView {
                content
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(FerrexSpace.lg)
            }
        }
        .background(.ferrex(.drawer))
    }
}

extension View {
    /// Presents a sheet styled for the client: drawer background, dialog
    /// radius, visible drag indicator, the given detents.
    public func ferrexSheet<SheetContent: View>(isPresented: Binding<Bool>,
                                                detents: Set<PresentationDetent> = [.medium, .large],
                                                @ViewBuilder content: @escaping () -> SheetContent) -> some View {
        sheet(isPresented: isPresented) {
            content().ferrexSheetPresentation(detents: detents)
        }
    }

    /// Presents a sheet for an item, styled for the client.
    public func ferrexSheet<Item: Identifiable, SheetContent: View>(item: Binding<Item?>,
                                                                    detents: Set<PresentationDetent> = [.medium, .large],
                                                                    @ViewBuilder content: @escaping (Item) -> SheetContent) -> some View {
        sheet(item: item) { value in
            content(value).ferrexSheetPresentation(detents: detents)
        }
    }

    func ferrexSheetPresentation(detents: Set<PresentationDetent>) -> some View {
        presentationDetents(detents)
            .presentationDragIndicator(.visible)
            .presentationBackground(.ferrex(.drawer))
            .presentationCornerRadius(FerrexRadius.dialogPicker)
            .preferredColorScheme(.dark)
    }
}
