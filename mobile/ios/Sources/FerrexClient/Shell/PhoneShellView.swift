import SwiftUI
import FerrexDesign
import FerrexPresentationCore

/// The shell's colors, by FerrexDesign role.
enum ShellPalette {
    static var canvas: Color { FerrexColorRole.canvas.color }
    static var bar: Color { FerrexColorRole.drawer.color }
    static var text: Color { FerrexColorRole.text.color }
    static var muted: Color { FerrexColorRole.muted.color }
    static var line: Color { FerrexColorRole.slateLine.color }
    static var accent: Color { FerrexColorRole.accent.color }
    static var progress: Color { FerrexColorRole.progress.color }
}

/// The phone shell: a header over the current destination's frame stack, with
/// the Now Playing bar and the icon destination bar below. VoiceOver's escape
/// gesture is system Back, like the leading-edge swipe.
struct PhoneShellView: View {
    let model: PhoneShellModel
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(AccountSettingsModel.self) private var account: AccountSettingsModel?

    var body: some View {
        VStack(spacing: 0) {
            ShellHeader(model: model)
            ShellFrameStack(model: model)
        }
        .ferrexFeedback(model.view.restore == .failed
            ? FerrexFeedback("Could not return to where you were", kind: .warningToast,
                             action: FerrexStatusAction("Retry") { model.retryRestore() })
            : nil)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                ShellNowPlayingBar(model: model)
                DestinationBar(selected: model.view.destination, serverCalls: account?.server?.calls ?? 0) { model.select($0) }
            }
        }
        .background { FerrexGround(pictured: !ShellRoute(model.view).bringsArtwork) }
        .foregroundStyle(ShellPalette.text)
        .accessibilityAction(.escape) { _ = model.escapeBack() }
        .background {
            if let features = store?.features {
                @Bindable var binding = features
                Color.clear.sheet(item: $binding.saveTarget) { target in
                    CollectionSaveSheet(target: target, features: features)
                }
            }
        }
    }
}

/// One slice entry view per route.
struct ShellContent: View {
    let route: ShellRoute

    var body: some View {
        switch route {
        case .browse(let destination): BrowseRoot(destination: destination)
        case .account: AccountRoot()
        case .collections(let collection): CollectionsRoot(collection: collection)
        case .channels: ChannelsRoot()
        case .detail(let item): DetailPage(item: item)
        case .unavailable(let destination): UnavailableSurface(destination)
        }
    }
}

/// The six destinations as icons; VoiceOver reads each name and selection.
struct DestinationBar: View {
    let selected: NavDestination
    /// How many things on the server need its administrator. Account leads there.
    var serverCalls = 0
    let select: @MainActor (NavDestination) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 0) {
            ForEach(NavDestination.phoneOrder, id: \.self) { destination in
                let isSelected = destination == selected
                let calls = destination == .account ? serverCalls : 0
                Button {
                    select(destination)
                } label: {
                    Image(systemName: destination.shellSymbol)
                        .font(.title3.weight(isSelected ? .semibold : .regular))
                        // All six symbols must still fit across a narrow screen.
                        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
                        .foregroundStyle(isSelected ? ShellPalette.accent : ShellPalette.muted)
                        .frame(maxWidth: .infinity, minHeight: 48)
                        .overlay(alignment: .top) {
                            Rectangle()
                                .fill(ShellPalette.accent)
                                .frame(height: 2)
                                .opacity(isSelected ? 1 : 0)
                        }
                        .overlay(alignment: .top) {
                            ServerSign(calls: calls)
                                .dynamicTypeSize(...DynamicTypeSize.xxLarge)
                                .offset(x: 14, y: 5)
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(destination.shellTitle)
                .accessibilityValue(calls > 0 ? "\(ServerWords.needsYou(calls)) on the server" : "")
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .background { ShellPalette.bar.ignoresSafeArea(edges: .bottom) }
        .overlay(alignment: .top) {
            Rectangle().fill(ShellPalette.line).frame(height: 1)
        }
        .animation(reduceMotion ? nil : Animation.easeOut(duration: 0.15), value: selected)
        // One container VoiceOver announces as the tab bar, so each item reads
        // with its position ("tab, 2 of 6") as a system tab bar's do.
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Destinations")
        .modifier(ShellTabBarTrait())
    }
}

/// The tab-bar trait for the destination bar.
private struct ShellTabBarTrait: ViewModifier {
    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content.accessibilityAddTraits(.isTabBar)
        } else {
            content
        }
    }
}

/// The explicit state for a destination or surface whose slice has not landed.
/// It says so plainly; it is never presented as a finished screen.
struct UnavailableSurface: View {
    let title: String
    let symbol: String

    init(title: String, symbol: String) {
        self.title = title
        self.symbol = symbol
    }

    init(_ destination: NavDestination) {
        self.init(title: destination.shellTitle, symbol: destination.shellSymbol)
    }

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.largeTitle)
                .foregroundStyle(ShellPalette.muted)
                .accessibilityHidden(true)
            Text(title)
                .font(.headline)
            Text("Not available in this build")
                .font(.subheadline)
                .foregroundStyle(ShellPalette.muted)
        }
        .multilineTextAlignment(.center)
        .padding()
        .accessibilityElement(children: .combine)
    }
}
