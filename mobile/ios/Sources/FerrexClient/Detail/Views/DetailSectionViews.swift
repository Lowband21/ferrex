import SwiftUI
import FerrexPresentationCore

/// A section title, read as a header.
struct DetailSectionTitle: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.title3.weight(.semibold))
            .accessibilityAddTraits(.isHeader)
    }
}

/// The synopsis, collapsed to a few lines with a More/Less control.
struct DetailSynopsis: View {
    let text: String
    @State private var expanded = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// Short synopses show whole; there is nothing to expand.
    private var collapsible: Bool { text.count > 220 }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(text)
                .font(.body)
                .foregroundStyle(DetailPalette.text.opacity(0.92))
                .lineLimit(expanded || !collapsible ? nil : 4)
                .fixedSize(horizontal: false, vertical: true)
            if collapsible {
                Button {
                    withAnimation(reduceMotion ? nil : .easeOut(duration: 0.2)) { expanded.toggle() }
                } label: {
                    HStack(spacing: 4) {
                        Text(expanded ? "Less" : "More")
                        Image(systemName: expanded ? "chevron.up" : "chevron.down")
                            .imageScale(.small)
                    }
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DetailPalette.accent)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(expanded ? "Show less of the synopsis" : "Show the full synopsis")
            }
        }
    }
}

/// An episode's or season's parent controls (DET-08), with Rust's labels.
struct DetailParentLinks: View {
    let links: [DetailParentLink]
    let open: (DetailParentLink) -> Void

    var body: some View {
        HStack(spacing: 20) {
            ForEach(links) { link in
                Button { open(link) } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.up.left")
                            .imageScale(.small)
                        Text(link.label)
                            .lineLimit(1)
                    }
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(DetailPalette.accent)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(link.label)
            }
        }
    }
}

/// Keep the selected season's options beside the tabs when the tabs scroll.
struct DetailSeasonPicker: View {
    let selector: DetailSeasonSelector
    let actions: DetailShownActions
    let select: (MediaKey) -> Void
    let activate: (DetailAction, DetailShownActions) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 8) {
            if selector.seasons.count <= 1 {
                DetailSectionTitle(text: selector.selectedLabel)
                Spacer(minLength: 0)
            } else {
                ScrollViewReader { proxy in
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 20) {
                            ForEach(selector.seasons) { chip in tab(chip).id(chip.id) }
                        }
                    }
                    .onChange(of: selector.selected, initial: true) { _, selected in
                        proxy.scrollTo(selected, anchor: .center)
                    }
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.15), value: selector.selected)
                }
            }
            if !actions.layout.overflow.isEmpty {
                DetailOverflowMenu(actions: actions.layout.overflow, season: selector.selectedLabel) {
                    activate($0, actions)
                }
                .id(selector.selected)
            }
        }
    }

    private func tab(_ chip: DetailSeasonChip) -> some View {
        Button { select(chip.id) } label: {
            VStack(spacing: 6) {
                Text(chip.label)
                    .font(.subheadline.weight(chip.selected ? .semibold : .regular))
                    .foregroundStyle(chip.selected ? DetailPalette.text : DetailPalette.muted)
                if let badge = chip.badge {
                    Text(badge)
                        .font(.caption2)
                        .foregroundStyle(DetailPalette.muted)
                }
                Rectangle()
                    .fill(DetailPalette.accent)
                    .frame(height: 2)
                    .opacity(chip.selected ? 1 : 0)
            }
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(chip.label)
        .accessibilityValue(chip.badge ?? "")
        .accessibilityAddTraits(chip.selected ? .isSelected : [])
    }
}

/// A season's episodes as rows: the card opens the episode (when Rust's
/// section activation allows), the trailing control plays it.
struct DetailEpisodeList: View {
    let rail: DetailRail
    let images: (any DetailImageSource)?
    let canLaunch: Bool
    /// Why Play cannot start, in Rust's launch-gate copy.
    var launchBlocked: String? = nil
    let open: (DetailRailItem) -> Void
    let play: (DetailRailItem) -> Void
    @Environment(\.dynamicTypeSize) private var typeSize
    /// Fixed, as Android's: at accessibility sizes the still goes above the text instead.
    let stillWidth: CGFloat = 124

    var body: some View {
        let rowLayout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            : AnyLayout(HStackLayout(alignment: .top, spacing: 12))
        LazyVStack(alignment: .leading, spacing: 4) {
            ForEach(rail.items) { item in
                HStack(alignment: .center, spacing: 12) {
                    Button { open(item) } label: {
                        rowLayout {
                            DetailArtwork(ref: item.art, label: nil, placeholder: "tv", images: images)
                                .frame(width: stillWidth, height: stillWidth * 9 / 16)
                                .overlay(alignment: .bottom) { DetailProgressLine(progress: item.progress) }
                                .clipShape(RoundedRectangle(cornerRadius: 3))
                            VStack(alignment: .leading, spacing: 3) {
                                Text(item.title)
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(item.selected ? DetailPalette.accent : DetailPalette.text)
                                    .lineLimit(2)
                                if let subtitle = item.subtitle {
                                    Text(subtitle)
                                        .font(.footnote)
                                        .foregroundStyle(DetailPalette.muted)
                                        .lineLimit(2)
                                }
                                if let badge = item.badge {
                                    Text(badge)
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(DetailPalette.accent)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(rail.activation != .openDetail)
                    .accessibilityElement(children: .combine)
                    .accessibilityValue(DetailProgressLine.spoken(item.progress))
                    .accessibilityAddTraits(item.selected ? .isSelected : [])
                    if item.play != nil {
                        Button { play(item) } label: {
                            Image(systemName: "play.circle")
                                .font(.title2)
                                .foregroundStyle(canLaunch ? DetailPalette.play : DetailPalette.muted)
                                .frame(minWidth: 44, minHeight: 44)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(!canLaunch)
                        .accessibilityLabel(item.playLabel ?? "Play \(item.title)")
                        .accessibilityHint(canLaunch ? "" : launchBlocked ?? "")
                    }
                }
                .padding(.vertical, 6)
                .id(item.id)
            }
        }
    }
}

private struct DetailPortraitBounds: PreferenceKey {
    static var defaultValue: Anchor<CGRect>? { nil }

    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) {
        value = value ?? nextValue()
    }
}

/// A horizontal rail: sibling episodes (stills), credits (profiles) or
/// related titles (text cards, DET-05). Bounded by the planner (DET-04).
struct DetailRailView: View {
    static let creditGap: CGFloat = 16
    let rail: DetailRail
    let images: (any DetailImageSource)?
    let canLaunch: Bool
    /// Why Play cannot start, in Rust's launch-gate copy.
    var launchBlocked: String? = nil
    let open: (DetailRailItem) -> Void
    let play: (DetailRailItem) -> Void
    var creditSource: DetailCreditSource? = nil
    var attached = false
    @ScaledMetric(relativeTo: .body) private var profileSize: CGFloat = 64
    @ScaledMetric(relativeTo: .caption) private var twoNameLines: CGFloat = 32
    @ScaledMetric(relativeTo: .body) private var cardWidth: CGFloat = 148
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if rail.card == .profile {
                HStack(spacing: 12) {
                    DetailSectionTitle(text: rail.title).layoutPriority(1)
                    LinearGradient(colors: [DetailPalette.muted.opacity(0.38), .clear],
                                   startPoint: .leading, endPoint: .trailing)
                        .frame(height: 1).accessibilityHidden(true)
                }
            } else {
                DetailSectionTitle(text: rail.title)
            }
            ScrollViewReader { proxy in
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 14) {
                        ForEach(rail.items) { item in
                            card(item)
                                .id(item.id)
                        }
                    }
                    .scrollTargetLayout(isEnabled: rail.card == .profile)
                }
                .fixedSize(horizontal: false, vertical: rail.card == .profile)
                .scrollTargetBehavior(.viewAligned)
                // The selected episode is scrolled into view (Rust's
                // SeriesSelection.episode: "highlighted and scrolled into view").
                .onAppear { reveal(selectedID, proxy, animated: false) }
                .onChange(of: selectedID) { _, id in reveal(id, proxy, animated: true) }
            }
        }
        .overlayPreferenceValue(DetailPortraitBounds.self) { bounds in
            if attached, let bounds { connector(bounds) }
        }
    }

    // Resolve the actual layout after horizontal scrolling and text wrapping.
    // A person outside the visible row cannot point at someone else's films.
    private func connector(_ bounds: Anchor<CGRect>) -> some View {
        GeometryReader { proxy in
            let item = proxy[bounds]
            let end = proxy.size.height + Self.creditGap
            if item.midX >= 4 && item.midX <= proxy.size.width - 4 && end > item.maxY {
                Path { line in
                    line.move(to: CGPoint(x: item.midX, y: item.maxY + 3))
                    line.addLine(to: CGPoint(x: item.midX, y: end))
                }
                .stroke(DetailPalette.accent, lineWidth: 2)
                LinearGradient(colors: [.clear, DetailPalette.accent, .clear],
                               startPoint: .leading, endPoint: .trailing)
                    .frame(width: min(152, 2 * min(item.midX + 16, proxy.size.width + 16 - item.midX)), height: 2)
                    .position(x: item.midX, y: end)
                Circle().fill(DetailPalette.accent)
                    .overlay { Circle().strokeBorder(.white.opacity(0.7), lineWidth: 1) }
                    .frame(width: 7, height: 7)
                    .position(x: item.midX, y: end)
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private var selectedID: String? {
        if rail.card == .profile, creditSource?.section == rail.kind {
            return creditSource?.selectedItem
        }
        return rail.items.first(where: \.selected)?.id
    }

    private func reveal(_ id: String?, _ proxy: ScrollViewProxy, animated: Bool) {
        guard let id else { return }
        withAnimation(animated && !reduceMotion ? .easeOut(duration: 0.2) : nil) {
            proxy.scrollTo(id, anchor: rail.card == .profile ? nil : .center)
        }
    }

    @ViewBuilder
    private func card(_ item: DetailRailItem) -> some View {
        switch rail.card {
        case .profile:
            let selected = item.personID != nil && item.id == selectedID
            let diameter = profileSize
            let profile = VStack(spacing: 5) {
                DetailArtwork(ref: item.art, label: nil, placeholder: "person.fill", images: images,
                              initials: ConnectionStyle.initials(item.title))
                    .frame(width: profileSize, height: profileSize)
                    .clipShape(Circle())
                    .overlay { CreditPortraitRim(selected: selected) }
                Text(item.title)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(selected ? DetailPalette.accent : DetailPalette.text)
                    .lineLimit(2)
                    .multilineTextAlignment(.center)
                    .frame(minHeight: rail.items.count > 1 ? twoNameLines : nil)
                if let subtitle = item.subtitle {
                    Text(subtitle)
                        .font(.caption2)
                        .foregroundStyle(DetailPalette.muted)
                        .lineLimit(2)
                        .multilineTextAlignment(.center)
                }
            }
            // Fit whole portraits within the visible row at the current text size.
            .containerRelativeFrame(.horizontal, alignment: .top) { available, _ in
                let spacing: CGFloat = 14
                let count = max(1, floor((available + spacing) / (diameter + 12 + spacing)))
                return min(diameter + 36, (available + spacing) / count - spacing)
            }
            .contentShape(Rectangle())
            .accessibilityElement(children: .combine)
            if let source = creditSource, let id = item.personID, id > 0 {
                Button {
                    if selected {
                        source.choose(nil)
                    } else {
                        source.choose(id, in: rail.kind, portrait: item.id)
                    }
                } label: { profile }
                    .buttonStyle(.plain)
                    .anchorPreference(key: DetailPortraitBounds.self, value: .bounds) { selected ? $0 : nil }
                    .accessibilityAddTraits(selected ? .isSelected : [])
                    .accessibilityHint(selected ? "Clear selected credit" : "Show credits and details for this person")
            } else {
                profile
            }
        case .poster, .still:
            VStack(alignment: .leading, spacing: 6) {
                Button { open(item) } label: {
                    VStack(alignment: .leading, spacing: 6) {
                        DetailArtwork(ref: item.art, label: nil, placeholder: rail.card == .still ? "tv" : "film",
                                      images: images)
                            .frame(width: cardWidth, height: rail.card == .still ? cardWidth * 9 / 16 : cardWidth * 3 / 2)
                            .overlay(alignment: .bottom) { DetailProgressLine(progress: item.progress) }
                            .overlay {
                                if item.selected {
                                    Rectangle().stroke(DetailPalette.accent, lineWidth: 2)
                                }
                            }
                            .clipShape(RoundedRectangle(cornerRadius: 3))
                        Text(item.title)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(item.selected ? DetailPalette.accent : DetailPalette.text)
                            .lineLimit(2)
                        if let badge = item.badge {
                            Text(badge)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(DetailPalette.accent)
                        }
                    }
                    .frame(width: cardWidth, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(rail.activation != .openDetail)
                .accessibilityElement(children: .combine)
                .accessibilityValue(DetailProgressLine.spoken(item.progress))
                .accessibilityAddTraits(item.selected ? .isSelected : [])
                if item.play != nil {
                    Button { play(item) } label: {
                        Label(item.playLabel ?? "Play", systemImage: "play.fill")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(canLaunch ? DetailPalette.play : DetailPalette.muted)
                            .lineLimit(1)
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(!canLaunch)
                    .accessibilityLabel(item.playLabel ?? "Play \(item.title)")
                    .accessibilityHint(canLaunch ? "" : launchBlocked ?? "")
                }
            }
        }
    }
}

/// A thin watched-share line along the bottom of artwork.
struct DetailProgressLine: View {
    let progress: Double?

    /// The watched share as VoiceOver reads it on the card ("42% watched"); empty for none.
    static func spoken(_ progress: Double?) -> String {
        guard let progress, progress.isFinite, progress > 0 else { return "" }
        return "\(Int((min(progress, 1) * 100).rounded()))% watched"
    }

    var body: some View {
        if let progress, progress > 0 {
            GeometryReader { proxy in
                Rectangle()
                    .fill(DetailPalette.progress)
                    .frame(width: proxy.size.width * min(progress, 1), height: 3)
                    .frame(maxHeight: .infinity, alignment: .bottom)
            }
            .accessibilityHidden(true)
        }
    }
}

/// Facts, unavailable sections and recovery, collapsed under "Details" so
/// they stay reachable without dominating the page.
struct DetailDisclosure: View {
    let facts: [DetailFactItem]
    let quietRails: [DetailRail]
    let recovery: [DetailAction]
    let activate: (DetailAction) -> Void
    @State private var expanded = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button {
                withAnimation(reduceMotion ? nil : .easeOut(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 6) {
                    Text("Details")
                    Image(systemName: expanded ? "chevron.up" : "chevron.down")
                        .imageScale(.small)
                }
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(DetailPalette.muted)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(expanded ? "Hide details" : "Show details")
            if expanded {
                ForEach(facts, id: \.self) { fact in
                    HStack(alignment: .firstTextBaseline) {
                        Text(fact.label)
                            .foregroundStyle(DetailPalette.muted)
                        Spacer(minLength: 12)
                        Text(fact.value)
                            .multilineTextAlignment(.trailing)
                    }
                    .font(.footnote)
                    .accessibilityElement(children: .combine)
                }
                ForEach(quietRails) { rail in
                    HStack(alignment: .firstTextBaseline) {
                        Text(rail.title)
                            .foregroundStyle(DetailPalette.muted)
                        Spacer(minLength: 12)
                        Text(Self.message(rail.state))
                            .multilineTextAlignment(.trailing)
                    }
                    .font(.footnote)
                    .accessibilityElement(children: .combine)
                }
                ForEach(recovery.filter { $0.kind != .recovery(kind: .back) }, id: \.kind) { action in
                    Button(action.label.en) { activate(action) }
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(action.role == .destructive ? DetailPalette.danger : DetailPalette.accent)
                        .buttonStyle(.plain)
                        .frame(minHeight: 44)
                        .disabled(!action.isEnabled)
                        .accessibilityHint(action.disabledReason ?? "")
                }
            }
        }
    }

    private static func message(_ state: DetailRailState) -> String {
        switch state {
        case .available: ""
        case .empty(let message), .unavailable(let message): message
        }
    }
}
