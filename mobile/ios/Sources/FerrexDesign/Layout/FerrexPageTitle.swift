import SwiftUI

extension View {
    /// The title of a page in the color of its words. The system's own title is white in every
    /// look; it stays for VoiceOver and for the list of pages behind the arrow back.
    public func ferrexPageTitle(_ title: String) -> some View {
        modifier(FerrexPageTitle(title: title))
    }
}

private struct FerrexPageTitle: ViewModifier {
    let title: String

    func body(content: Content) -> some View {
        content
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Text(title)
                        .font(.headline)
                        .lineLimit(1)
                        .foregroundStyle(.ferrex(.text))
                        .accessibilityAddTraits(.isHeader)
                }
            }
    }
}
