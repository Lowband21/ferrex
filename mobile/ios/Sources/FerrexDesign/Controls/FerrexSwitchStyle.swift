import SwiftUI

/// A switch in the color of how much and how far. A sheet sets the style itself: it
/// does not get the one of the page below it.
public struct FerrexSwitchStyle: ToggleStyle {
    public func makeBody(configuration: Configuration) -> some View {
        Toggle(configuration).tint(.ferrex(.progress))
    }
}

extension ToggleStyle where Self == FerrexSwitchStyle {
    public static var ferrex: FerrexSwitchStyle { FerrexSwitchStyle() }
}
