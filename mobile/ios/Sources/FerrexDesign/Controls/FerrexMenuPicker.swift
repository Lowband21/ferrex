import SwiftUI

extension View {
    /// For a picker that opens a menu. The system colors the chosen value once, when it makes the
    /// picker, so another accent needs another picker.
    public func ferrexMenuPicker() -> some View {
        modifier(FerrexMenuPicker())
    }
}

private struct FerrexMenuPicker: ViewModifier {
    func body(content: Content) -> some View {
        content.id(FerrexLook.current.palette[.accent])
    }
}
