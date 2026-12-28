import SwiftUI

enum ConnectionStyle {
    static var wash: LinearGradient {
        LinearGradient(colors: [ShellPalette.accent.opacity(0.14), ShellPalette.bar],
                       startPoint: .topLeading, endPoint: .bottomTrailing)
    }

    static func number(_ index: Int) -> String { String(format: "%02d", index + 1) }

    static func initials(_ name: String) -> String {
        name.split(whereSeparator: \.isWhitespace).prefix(2).compactMap(\.first)
            .map { String($0).uppercased() }.joined()
    }
}

/// Presentation only. Never infer a destination from a title, or change the
/// request attached to an action. Unknown server wording stays intact.
enum ConnectionCopy {
    static let related = "Choose a connection to explore, or bring a second title."

    static func episodeCredits(_ c: MediaConnections.Coverage) -> String {
        let unit = c.episodes == 1 ? "episode" : "episodes"
        return "\(c.episodesWithCredits)/\(c.episodes) \(unit) · \(c.episodesWithGuests) with guest credits"
    }

    static func heading(_ group: MediaConnections.Group) -> (lead: String, title: String)? {
        if group.kind == "similarity", group.detail == "Shared subject" {
            return ("Same subject", group.title)
        }
        guard group.kind == "credits", group.detail == "Shared credit" else { return nil }
        let roles = [("Director", "Also directed by"), ("Cast", "Also in the cast"),
                     ("Writer", "Also written by"), ("Screenplay", "Screenplay by"),
                     ("Editor", "Also edited by"), ("Director of Photography", "Cinematography by")]
        if let facts = group.primary?.facts, !facts.isEmpty {
            guard facts.count == 1, let fact = facts.first else { return nil }
            return (roles.first { $0.0 == fact.label }?.1 ?? fact.label, fact.value)
        }
        for (role, lead) in roles {
            let suffix = " · " + role
            guard group.title.hasSuffix(suffix) else { continue }
            let name = String(group.title.dropLast(suffix.count))
            guard !name.isEmpty else { return nil }
            return (lead, name)
        }
        return nil
    }

    static func startsFrom(_ choice: MediaConnections.Action, _ card: MediaConnections.Card) -> Bool {
        guard let work = card.open?.mediaId, choice.label == "Explore" else { return false }
        let next = choice.request
        return next.source.work == work && next.other == nil && next.topic == nil &&
            (next.view == nil || next.view == "explore")
    }

    static func action(_ choice: MediaConnections.Action, card: MediaConnections.Card?) -> String {
        if let card, startsFrom(choice, card) {
            return card.title.isEmpty ? "Start from this title" : "Start from \(card.title)"
        }
        switch choice.label {
        case "Skip this reason" where choice.request.filters?.without != nil: return "Exclude this connection"
        case "Restore skipped reason": return "Restore excluded titles"
        default: return choice.label
        }
    }
}

/// The same light stays behind the source and its credits as the list scrolls.
struct ConnectionBackdrop: View {
    let scene: BrowseImageKey?
    let images: any BrowseImageSource
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        GeometryReader { bounds in
            ZStack(alignment: .top) {
                ShellPalette.canvas
                if !opaque && contrast == .standard {
                    artwork(width: bounds.size.width)
                        .frame(width: bounds.size.width, height: bounds.size.height * 0.72)
                        .clipped()
                }
            }
        }
        .ignoresSafeArea()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private func artwork(width: CGFloat) -> some View {
        ZStack {
            LinearGradient(colors: [ShellPalette.bar, ShellPalette.canvas],
                           startPoint: .top, endPoint: .bottom)
            if let scene {
                // A cover often has large lettering. Use its colours behind
                // the heading, keeping the actual poster and scene sharp.
                BrowseArtwork(key: scene, images: images, symbol: nil, width: max(1, width))
                    .blur(radius: scene.category == .poster ? 16 : 0)
                    .opacity(scene.category == .poster ? 0.16 : 0.54)
            }
            LinearGradient(colors: [ShellPalette.canvas.opacity(0.68), ShellPalette.canvas.opacity(0.48),
                                    ShellPalette.canvas],
                           startPoint: .top, endPoint: .bottom)
        }
    }
}

/// Let the person and the job stay together at large text sizes. Spoken
/// labels use the same order, including the scope of a two-pick match.
struct ConnectionFacts: View {
    let block: MediaConnections.Evidence
    var primary = false
    var showScope = true

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            if showScope && !block.scope.isEmpty {
                Text(block.scope)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(ShellPalette.accent)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(block.facts.indices, id: \.self) { i in
                let fact = block.facts[i]
                let role = Text(fact.label)
                    .font(.subheadline)
                    .foregroundStyle(primary ? ShellPalette.accent : ShellPalette.muted)
                let value = Text(fact.value)
                    .font(primary ? .title2.bold() : .callout.weight(.semibold))
                    .foregroundStyle(ShellPalette.text)
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        role.frame(minWidth: 76, alignment: .leading)
                        value
                    }
                    .fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: 2) {
                        role
                        value
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

extension MediaConnections.Group {
    var primary: MediaConnections.Evidence? { shared?.first }
    var additional: [MediaConnections.Evidence] { Array((shared ?? []).dropFirst()) }

    var hasExplanation: Bool {
        !detail.isEmpty && !["Shared credit", "Shared subject", "Other titles with this connection",
                            "Shared genre and other details", "A theme suggested by keywords or the synopsis"].contains(detail)
    }
}

struct ConnectionHeading: View {
    let group: MediaConnections.Group
    let index: Int
    let count: Int
    let title: String

    private var kind: String {
        switch group.kind {
        case "shared": "IN COMMON"
        case "credits": "CREDITS"
        case "path": "CREDIT PATH"
        case "interest": "FOLLOWING"
        case "choice": "CHOICES"
        default: "SUGGESTIONS"
        }
    }

    var body: some View {
        let heading = ConnectionCopy.heading(group)
        VStack(alignment: .leading, spacing: 5) {
            if let primary = group.primary {
                VStack(alignment: .leading, spacing: 5) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        if count > 1 {
                            Text(ConnectionStyle.number(index)).monospacedDigit().foregroundStyle(ShellPalette.accent)
                                .accessibilityHidden(true)
                        }
                        Text(primary.scope).fixedSize(horizontal: false, vertical: true)
                    }
                    .font(.headline)
                    ConnectionFacts(block: primary, primary: true, showScope: false)
                }
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isHeader)
                ForEach(group.additional.indices, id: \.self) { i in
                    ConnectionFacts(block: group.additional[i])
                }
                if group.hasExplanation {
                    Text(group.detail).font(.subheadline).foregroundStyle(ShellPalette.muted)
                }
            } else {
                HStack(spacing: 10) {
                    if count > 1 { Text(ConnectionStyle.number(index)).monospacedDigit() }
                    Capsule().frame(width: 26, height: 2)
                    Text(heading?.lead.uppercased() ?? kind).tracking(1.3)
                }
                .accessibilityElement(children: .combine)
                .font(.caption.bold())
                .foregroundStyle(ShellPalette.accent)
                if title != group.title || count > 1 {
                    Text(heading?.title ?? group.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
                }
                if heading == nil && !group.detail.isEmpty {
                    Text(group.detail).font(.subheadline).foregroundStyle(ShellPalette.muted)
                }
            }
        }
    }
}

struct ConnectionActions: View {
    let choices: [MediaConnections.Action]
    let context: String
    var card: MediaConnections.Card? = nil
    let read: (MediaConnections.Query) -> Void
    @Environment(\.dynamicTypeSize) private var type

    private var columns: [GridItem] {
        if type.isAccessibilitySize || choices.count == 1 {
            return [GridItem(.flexible(), alignment: .leading)]
        }
        return [GridItem(.adaptive(minimum: 136), spacing: 8, alignment: .leading)]
    }

    var body: some View {
        LazyVGrid(columns: columns, alignment: .leading, spacing: 6) {
            ForEach(choices.indices, id: \.self) { index in
                let choice = choices[index]
                let label = ConnectionCopy.action(choice, card: card)
                let startsTitle = card.map { ConnectionCopy.startsFrom(choice, $0) } == true
                Button { read(choice.request) } label: {
                    HStack(spacing: 8) {
                        Image(systemName: symbol(choice.request.view)).foregroundStyle(ShellPalette.accent)
                        Text(label).multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(startsTitle ? ShellPalette.accent : ShellPalette.text)
                    .padding(.vertical, 5)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(startsTitle ? label : "\(label), \(context)")
            }
        }
    }

    private func symbol(_ view: String?) -> String {
        switch view {
        case "choose": "magnifyingglass"
        case "credits": "person.2"
        case "filters": "slider.horizontal.3"
        case "following": "bookmark"
        case "trace": "point.3.connected.trianglepath.dotted"
        default: "arrow.right"
        }
    }
}

struct ConnectionStep: View {
    let index: Int
    let count: Int

    var body: some View {
        Text(ConnectionStyle.number(index))
            .monospacedDigit()
            .font(.caption.bold())
            .padding(7)
            .background(ShellPalette.accent.opacity(0.13), in: Circle())
            .frame(maxHeight: .infinity, alignment: .top)
            .background {
                if index + 1 < count {
                    Rectangle().frame(width: 1.5).padding(.top, 32).padding(.bottom, -10)
                }
            }
            .foregroundStyle(ShellPalette.accent)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Step \(index + 1) of \(count)")
    }
}

extension MediaConnections.Card {
    /// Earlier servers sent just the flat lines. On newer pages all of
    /// those credits may already have been moved to the shared heading.
    func fallbackReasons(hasSharedFacts: Bool) -> [String] {
        !hasSharedFacts && (evidence?.isEmpty ?? true) ? reasons : []
    }

    /// A two-pick clue ends with the full label of an action for that
    /// connection. A title can itself contain a middle dot.
    func evidenceSource(_ reason: String) -> String? {
        for action in actions where action.request.topic != nil && action.request.other?.work != nil {
            let suffix = " · " + action.label
            if !action.label.isEmpty && reason.hasSuffix(suffix) && reason.count > suffix.count {
                return String(reason.dropLast(suffix.count))
            }
        }
        return nil
    }
}

private struct Evidence: View {
    let reason: String
    var card: MediaConnections.Card? = nil

    private var label: AttributedString {
        guard let source = card?.evidenceSource(reason) else { return AttributedString(reason) }
        var title = AttributedString(source)
        title.foregroundColor = ShellPalette.accent
        title.font = .callout.bold()
        title.append(AttributedString(String(reason.dropFirst(source.count))))
        return title
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Circle().fill(ShellPalette.accent)
                .frame(width: 6, height: 6)
                .alignmentGuide(.firstTextBaseline) { d in d.height + 2 }
            Text(label).font(.callout).fixedSize(horizontal: false, vertical: true)
        }
    }
}

struct ConnectionTitle: View {
    let card: MediaConnections.Card
    let images: any BrowseImageSource
    let canTurn: Bool
    let expanded: Bool
    let turn: () -> Void
    let details: () -> Void
    var hasSharedFacts = false
    @Environment(\.dynamicTypeSize) private var type
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @Environment(\.colorSchemeContrast) private var contrast
    @AccessibilityFocusState private var turnFocus: Bool

    var body: some View {
        let layout = type.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 10))
            : AnyLayout(HStackLayout(alignment: .center, spacing: 14))
        layout {
            artwork
            VStack(alignment: .leading, spacing: 5) {
                Text(card.title).font(.headline)
                if !card.subtitle.isEmpty {
                    Text(card.subtitle).font(.subheadline).foregroundStyle(ShellPalette.muted)
                }
                let captions = card.fallbackReasons(hasSharedFacts: hasSharedFacts)
                ForEach(captions.indices, id: \.self) { i in Evidence(reason: captions[i], card: card) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
        }
        if let blocks = card.evidence {
            ForEach(blocks.indices, id: \.self) { i in
                ConnectionFacts(block: blocks[i])
            }
        }
        if card.open?.route != nil {
            let buttons = type.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 5))
                : AnyLayout(HStackLayout(spacing: 10))
            buttons {
                Button(action: details) {
                    Text("Details").frame(maxWidth: .infinity, minHeight: 44)
                        .background(ShellPalette.accent.opacity(0.13), in: RoundedRectangle(cornerRadius: 9))
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Details for \(card.title)")
                if canTurn {
                    Button(action: turn) {
                        Label(expanded ? "Show poster" : "Turn over", systemImage: "arrow.triangle.2.circlepath")
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, 4)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel(expanded ? "Show poster, \(card.title)" : "Turn over, \(card.title)")
                    .accessibilityValue(expanded ? "Expanded" : "Collapsed")
                    .accessibilityFocused($turnFocus)
                    .onChange(of: expanded) { _, open in if !open { turnFocus = true } }
                }
            }
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(ShellPalette.accent)
            .buttonStyle(.plain)
        }
    }

    @ViewBuilder private var artwork: some View {
        if let link = card.open {
            let episode = link.route?.kind == .episode
            let width: CGFloat = episode ? 108 : 92
            let retain = link.poster != nil && !opaque && contrast == .standard
            PosterFaces(turned: expanded, retainArtwork: retain) {
                if let poster = link.poster {
                    BrowseArtwork(key: poster, images: images, width: width)
                } else {
                    Text(ConnectionStyle.initials(card.title)).font(.title2.bold())
                        .foregroundStyle(ShellPalette.muted)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(ConnectionStyle.wash)
                }
            } back: {
                Image(systemName: "point.3.connected.trianglepath.dotted")
                    .font(.system(size: 28))
                    .foregroundStyle(ShellPalette.accent)
                    .padding(.bottom, retain && !episode ? 10 : 0)
                    .frame(maxWidth: .infinity, maxHeight: .infinity,
                           alignment: retain && !episode ? .bottom : .center)
                    .background {
                        if retain {
                            LinearGradient(stops: [
                                .init(color: ShellPalette.canvas.opacity(episode ? 0.66 : 0.28), location: 0),
                                .init(color: ShellPalette.canvas.opacity(0.92), location: 0.7),
                                .init(color: ShellPalette.canvas, location: 1)
                            ], startPoint: .top, endPoint: .bottom)
                        } else {
                            ConnectionStyle.wash
                        }
                    }
            }
            .frame(width: width, height: episode ? width * 9 / 16 : width * 3 / 2)
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .contentShape(Rectangle())
            .onTapGesture { if canTurn { turn() } else { details() } }
            .accessibilityHidden(true)
        } else if card.actions.contains(where: { $0.request.other?.work != nil }) {
            Image(systemName: "film")
                .foregroundStyle(ShellPalette.accent)
                .frame(width: 44, height: 50)
                .background(ConnectionStyle.wash, in: RoundedRectangle(cornerRadius: 8))
                .accessibilityHidden(true)
        } else {
            Text(ConnectionStyle.initials(card.title))
                .font(.headline).foregroundStyle(ShellPalette.accent)
                .frame(width: 50, height: 50)
                .minimumScaleFactor(0.6).lineLimit(1)
                .background(ConnectionStyle.wash, in: Circle())
                .accessibilityHidden(true)
        }
    }
}

struct ConnectionReverse<Controls: View>: View {
    let card: MediaConnections.Card
    let origin: String
    let reason: String
    var selected: MediaConnections.Evidence? = nil
    @ViewBuilder let controls: () -> Controls
    @AccessibilityFocusState private var focus: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(spacing: 0) {
                Circle().frame(width: 7, height: 7)
                Rectangle().frame(width: 1.5, height: 12)
            }
            .padding(.leading, card.open?.route?.kind == .episode ? 50 : 42)
            .foregroundStyle(ShellPalette.accent)
            .accessibilityHidden(true)
            Rectangle().fill(ShellPalette.accent).frame(height: 1).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 8) {
                if let selected {
                    ConnectionFacts(block: selected)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityFocused($focus)
                } else {
                    if origin != reason {
                        Text(origin).font(.subheadline).foregroundStyle(ShellPalette.muted)
                    }
                    Evidence(reason: reason).foregroundStyle(ShellPalette.accent)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityFocused($focus)
                }
                if !card.actions.contains(where: { ConnectionCopy.startsFrom($0, card) }) {
                    Text(card.title).font(.title3.bold())
                }
                controls()
            }
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear { focus = true }
    }
}
