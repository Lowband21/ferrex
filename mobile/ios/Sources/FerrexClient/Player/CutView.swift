import FerrexDesign
import SwiftUI

extension Animation {
    /// A picture on its way between its place on the page and the whole screen.
    static let cut = Animation.timingCurve(0.2, 0.72, 0.24, 1, duration: 0.34)
}

/// The pause between what has played and what comes. Each side is one button, the picture with the words below it.
///
/// The picture of an episode that waits is the player's own surface. `PlayerScreen` moves it to `display.slot`, behind
/// this page, so that the very same picture fills the screen again.
struct CutView: View {
    let cut: PlayerCut
    /// The page stays as it is while it fades.
    let stage: PlayerCut.Stage
    let display: PlayerDisplay
    let done: @MainActor () -> Void

    @State private var touches = 0
    @ScaledMetric(relativeTo: .subheadline) private var words = 56.0
    @AccessibilityFocusState private var onPrimary: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.accessibilitySwitchControlEnabled) private var switchControl

    var body: some View {
        GeometryReader { proxy in
            let edges = proxy.safeAreaInsets
            let insets = CutLayout.Insets(top: edges.top, leading: edges.leading, bottom: edges.bottom, trailing: edges.trailing)
            let size = CGSize(width: proxy.size.width + edges.leading + edges.trailing,
                              height: proxy.size.height + edges.top + edges.bottom)
            ZStack(alignment: .topLeading) {
                page(size, insets)
                    .opacity(display.asleep ? 0 : 1)
                    .allowsHitTesting(!display.asleep)
                    // Its keys and its voice belong to a replay that covers it.
                    .disabled(cut.excerpt != nil)
                    .accessibilityHidden(cut.excerpt != nil)
                if display.asleep {
                    // The first touch only wakes the page. It cannot press what nobody sees.
                    Color.clear.contentShape(Rectangle()).onTapGesture(perform: touched).accessibilityHidden(true)
                }
                if let excerpt = cut.excerpt, let moment = cut.moment {
                    CutReplay(excerpt: excerpt, still: cut.picture(of: moment), insets: insets, back: cut.endExcerpt)
                        .transition(FromPicture(slot: slot(of: moment, size, insets), aspect: moment.aspect, size: size,
                                                still: reduceMotion))
                        .zIndex(1)
                }
            }
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .offset(x: -edges.leading, y: -edges.top)
            .animation(reduceMotion ? nil : .cut, value: cut.excerpt != nil)
        }
        .foregroundStyle(.ferrex(.text))
        // Time runs from left to right.
        .environment(\.layoutDirection, .leftToRight)
        .sensoryFeedback(.selection, trigger: cut.selection)
        .accessibilityAction(.escape) { if cut.excerpt != nil { cut.endExcerpt() } else { done() } }
        .accessibilityAction(.magicTap, primaryAction)
        .onChange(of: stage, initial: true) { _, _ in
            display.asleep = false
            announce()
        }
        .onChange(of: cut.notice) { _, notice in
            if let notice { AccessibilityNotification.Announcement(notice).post() }
        }
        .onDisappear { display.asleep = false }
        .task(id: Rest(stage: stage, touches: touches, awake: staysAwake)) {
            guard let time = sleepsAfter else { return }
            do { try await Task.sleep(for: time) } catch { return }
            withAnimation(reduceMotion ? nil : .easeIn(duration: 1.6)) { display.asleep = true }
        }
    }

    // MARK: Going dark again

    private struct Rest: Hashable {
        let stage: String
        let touches: Int
        let awake: Bool

        init(stage: PlayerCut.Stage, touches: Int, awake: Bool) {
            self.stage = String(describing: stage)
            self.touches = touches
            self.awake = awake
        }
    }

    /// Somebody looks around, or needs the page to stay.
    private var staysAwake: Bool { voiceOver || switchControl || cut.turnedBack || cut.excerpt != nil }

    private var sleepsAfter: Duration? {
        guard !staysAwake else { return nil }
        return switch stage {
        case .between: cut.pace.page
        case .rest: cut.pace.rest
        default: nil
        }
    }

    private func touched() {
        touches &+= 1
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.32)) { display.asleep = false }
    }

    /// A key cannot press what nobody sees either.
    private func act(_ action: @MainActor () -> Void) {
        let seen = !display.asleep
        touched()
        if seen { action() }
    }

    // MARK: Pages

    @ViewBuilder
    private func page(_ size: CGSize, _ insets: CutLayout.Insets) -> some View {
        switch stage {
        case .dark, .opening:
            Color.black.contentShape(Rectangle())
                .onTapGesture { touched(); cut.wake() }
                .accessibilityElement()
                .accessibilityLabel(stage == .opening ? "Stay here" : "Show what’s next")
                .accessibilityValue(stage == .opening ? "Opening \(onwardName)" : "")
                .accessibilityAddTraits(.isButton)
        case .between, .waiting:
            if let moment = cut.moment {
                pair(moment, size, insets).modifier(arrival(0.36))
            } else {
                plain(size).modifier(arrival(0.43))
            }
        case .rest: rest(insets).modifier(arrival(1.15))
        case .print: if let moment = cut.moment { print(moment, size, insets).modifier(arrival(0.2)) }
        case .unknown(let checking): unknown(checking, size).modifier(arrival(0.43))
        }
    }

    /// Out of the dark. Who has touched it already does not have to wait.
    private func arrival(_ time: Double) -> Arrival { Arrival(time: touches == 0 ? time : 0.16) }

    private func pair(_ moment: WatchedMoment, _ size: CGSize, _ insets: CutLayout.Insets) -> some View {
        let layout = CutLayout(size: size, insets: insets, aspect: moment.aspect, words: words)
        // On a tall screen small pictures still leave the words a whole line.
        let width = layout.isTall ? max(layout.past.width, min(size.width, 352)) : layout.past.width
        let leading = layout.isTall ? 44.0 : 12
        return ZStack(alignment: .topLeading) {
            Color.clear.contentShape(Rectangle()).onTapGesture(perform: touched).accessibilityHidden(true)
            Button { act(cut.replay) } label: {
                side(layout.past, width) {
                    CutPicture(image: cut.picture(of: moment))
                        .id(moment.id)
                        .transition(.opacity)
                        .overlay(alignment: .bottom) { line(cut.turnedBack) }
                } words: {
                    let verb = cut.showsEnding ? "Replay ending" : "Replay moment"
                    CutWords(icon: "arrow.counterclockwise", verb: verb, extra: "\(moment.lengthMS / 1_000) s",
                             details: past(moment), chosen: cut.turnedBack)
                        .padding(.leading, leading)
                        .padding(.trailing, layout.isTall ? 44 : 0)
                }
            }
            .buttonStyle(FerrexPressableButtonStyle())
            .disabled(!cut.canReplay)
            .accessibilityLabel("Replay \(moment.lengthMS / 1_000) seconds from \(clock(moment.positionMS))")
            .accessibilityValue(cut.notice ?? (cut.showsEnding ? "Ending" : ""))
            .accessibilityAdjustableAction { step($0 == .increment ? 1 : -1) }
            .accessibilityIdentifier("cut-replay")
            .highPriorityGesture(DragGesture(minimumDistance: 16).onEnded { drag in
                let across = drag.translation.width
                if abs(across) > 40, abs(across) > abs(drag.translation.height) { step(across > 0 ? -1 : 1) }
            })
            .offset(x: layout.past.midX - width / 2, y: layout.past.minY)

            onward(layout, width, leading)
            steps(layout, width)
            bar(insets)
        }
        .onChange(of: layout.onward, initial: true) { _, slot in display.slot = slot }
    }

    @ViewBuilder
    private func onward(_ layout: CutLayout, _ width: CGFloat, _ leading: CGFloat) -> some View {
        let waiting = stage == .waiting
        let page = side(layout.onward, width) {
            onwardPicture.overlay(alignment: .bottom) { line(!cut.turnedBack && !waiting) }
        } words: {
            CutWords(icon: waiting ? nil : "play.fill", verb: onwardVerb, extra: nil, details: [onwardDetail],
                     chosen: !cut.turnedBack)
                .padding(.leading, leading)
        }
        Group {
            if waiting {
                page.accessibilityElement(children: .ignore).accessibilityLabel(onwardVerb)
            } else {
                Button { act(cut.goOn) } label: { page }
                    .buttonStyle(FerrexPressableButtonStyle())
                    .keyboardShortcut(.defaultAction)
                    .accessibilityLabel(onwardLabel)
                    .accessibilityFocused($onPrimary)
                    .accessibilityIdentifier("cut-onward")
            }
        }
        .offset(x: layout.onward.midX - width / 2, y: layout.onward.minY)
    }

    private func side(_ slot: CGRect, _ width: CGFloat, @ViewBuilder picture: () -> some View,
                      @ViewBuilder words: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            picture().frame(width: slot.width, height: slot.height).clipped()
                .frame(width: width)
            words().padding(.top, 9).frame(width: width, height: self.words, alignment: .topLeading)
        }
        .contentShape(Rectangle())
    }

    /// What comes shows no more of itself than its number, until it has been on the screen.
    @ViewBuilder
    private var onwardPicture: some View {
        if cut.showsHeld {
            Color.clear
        } else if let still = cut.onward?.still, cut.onward?.legible == true {
            CutPicture(image: still)
        } else {
            CutLine(parts: cut.onward?.episode.card(after: cut.ending?.episode) ?? [])
                .font(.title.weight(.medium))
                .minimumScaleFactor(0.5)
                .multilineTextAlignment(.center)
                .padding(12)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(.ferrex(.card))
        }
    }

    private func line(_ shown: Bool) -> some View {
        Rectangle().fill(.ferrex(.playAction)).frame(height: 3).opacity(shown ? 1 : 0)
    }

    @ViewBuilder
    private func steps(_ layout: CutLayout, _ width: CGFloat) -> some View {
        let row = layout.past.maxY + words / 2 - 22
        if let earlier = cut.earlier {
            Button { step(-1) } label: {
                if let before = layout.before {
                    CutPicture(image: cut.picture(of: earlier), fills: true)
                        .overlay(Color.black.opacity(0.56))
                        .overlay { Image(systemName: "chevron.left").font(.title3.weight(.semibold)) }
                        .frame(width: before.width, height: before.height).clipped()
                } else {
                    chevron("chevron.left")
                }
            }
            .buttonStyle(FerrexPressableButtonStyle())
            .keyboardShortcut(.leftArrow, modifiers: [])
            .accessibilityLabel("Earlier moment")
            .accessibilityIdentifier("cut-earlier")
            .offset(x: layout.before?.minX ?? layout.past.midX - width / 2, y: layout.before?.minY ?? row)
        }
        if !cut.showsEnding {
            Button { step(1) } label: {
                chevron("chevron.right").background(.black.opacity(layout.isTall ? 0 : 0.72), in: Circle())
            }
            .buttonStyle(FerrexPressableButtonStyle())
            .keyboardShortcut(.rightArrow, modifiers: [])
            .accessibilityLabel("Later moment")
            .accessibilityIdentifier("cut-later")
            .offset(x: layout.isTall ? layout.past.midX + width / 2 - 44 : layout.past.maxX - 54,
                    y: layout.isTall ? row : layout.past.midY - 22)
        }
    }

    private func chevron(_ name: String) -> some View {
        Image(systemName: name).font(.body.weight(.semibold)).frame(width: 44, height: 44).contentShape(Rectangle())
    }

    private func bar(_ insets: CutLayout.Insets) -> some View {
        HStack(spacing: 10) {
            if stage == .waiting {
                CutButton("Stay here", icon: "pause.fill", accented: true) { act(cut.stay) }
                    .accessibilityFocused($onPrimary)
                    .accessibilityIdentifier("cut-stay")
            }
            doneButton
        }
        .padding(.top, insets.top + 4)
        .padding(.trailing, max(14, insets.trailing + 6))
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private var doneButton: some View {
        CutButton("Done", icon: "xmark") { act(done) }
            .keyboardShortcut(.cancelAction)
            .accessibilityIdentifier("cut-done")
    }

    /// Without a picture to trust the title and the choice are enough.
    private func plain(_ size: CGSize) -> some View {
        wordsOnly(size) {
            if stage == .waiting {
                HStack(spacing: 10) {
                    ProgressView().tint(.white)
                    Text(verbatim: onwardVerb).font(.subheadline)
                }
                CutButton("Stay here", icon: "pause.fill", accented: true) { act(cut.stay) }
                    .accessibilityFocused($onPrimary)
                    .accessibilityIdentifier("cut-stay")
            } else {
                if cut.trouble != nil { Text(Self.tryAgain).font(.subheadline).foregroundStyle(.ferrex(.muted)) }
                CutButton(plainVerb, icon: "play.fill", primary: true) { act(cut.goOn) }
                    .keyboardShortcut(.defaultAction)
                    .accessibilityFocused($onPrimary)
                    .accessibilityIdentifier("cut-onward")
            }
        }
    }

    private func unknown(_ checking: Bool, _ size: CGSize) -> some View {
        wordsOnly(size) {
            if checking {
                HStack(spacing: 10) {
                    ProgressView().tint(.white)
                    Text("Checking for the next episode…").font(.subheadline)
                }
            } else {
                Text("Couldn’t load the next episode").font(.subheadline).foregroundStyle(.ferrex(.muted))
                CutButton("Retry", icon: "arrow.clockwise", primary: true) { act(cut.retry) }
                    .accessibilityFocused($onPrimary)
                    .accessibilityIdentifier("cut-retry")
            }
        }
    }

    /// Side by side on a wide screen, if they have room there.
    private func wordsOnly(_ size: CGSize, @ViewBuilder actions: () -> some View) -> some View {
        let tall = size.height > size.width
        let heading = VStack(alignment: .leading, spacing: 8) {
            if !context.isEmpty { CutLine(parts: context).font(.subheadline).foregroundStyle(.ferrex(.muted)) }
            Text(verbatim: title).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
        }
        let actions = actions()
        return ViewThatFits(in: .horizontal) {
            if !tall {
                HStack(spacing: 12) {
                    heading
                    Spacer(minLength: 24)
                    actions
                    doneButton
                }
            }
            VStack(alignment: .leading, spacing: 12) {
                heading.padding(.bottom, 12)
                actions
                doneButton
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 28)
        .frame(maxWidth: tall ? 480 : size.width * 0.82)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// The silence after a film keeps the screen. The words can go as they came.
    private func rest(_ insets: CutLayout.Insets) -> some View {
        VStack(spacing: 14) {
            Spacer(minLength: 0)
            if !context.isEmpty { CutLine(parts: context).font(.footnote).foregroundStyle(.ferrex(.muted)) }
            Text(verbatim: title).font(.title3).accessibilityAddTraits(.isHeader)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { restActions }
                VStack(spacing: 8) { restActions }
            }
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .padding(.bottom, insets.bottom + 34)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .contentShape(Rectangle())
        .onTapGesture(perform: touched)
    }

    @ViewBuilder
    private var restActions: some View {
        if !cut.moments.isEmpty {
            CutButton("Look back", icon: "arrow.counterclockwise", accented: true, plain: true) { act(cut.lookBack) }
                .keyboardShortcut(.leftArrow, modifiers: [])
                .accessibilityIdentifier("cut-look-back")
        }
        CutButton("Done", icon: "checkmark", accented: true) { act(done) }
            .keyboardShortcut(.defaultAction)
            .accessibilityFocused($onPrimary)
            .accessibilityIdentifier("cut-done")
        CutButton("Play again", icon: "play.fill", accented: true, plain: true) { act(cut.playAgain) }
            .accessibilityIdentifier("cut-again")
    }

    private func print(_ moment: WatchedMoment, _ size: CGSize, _ insets: CutLayout.Insets) -> some View {
        let tall = size.height > size.width
        let height = tall ? words * 2.4 : words + 14
        let slot = CutLayout.single(size: size, insets: insets, aspect: moment.aspect, words: height)
        let room = size.width - 2 * max(insets.leading, insets.trailing)
        let width = max(slot.width, min(room, 352))
        return ZStack(alignment: .topLeading) {
            Button { act(cut.replay) } label: {
                CutPicture(image: cut.picture(of: moment)).id(moment.id).transition(.opacity)
                    .frame(width: slot.width, height: slot.height).clipped().contentShape(Rectangle())
            }
            .buttonStyle(FerrexPressableButtonStyle())
            .disabled(!cut.canReplay)
            .accessibilityHidden(true)
            .highPriorityGesture(DragGesture(minimumDistance: 16).onEnded { drag in
                if abs(drag.translation.width) > 40 { step(drag.translation.width > 0 ? -1 : 1) }
            })
            .offset(x: slot.minX, y: slot.minY)
            printWords(moment, tall: tall, room: room - 28)
                .padding(.horizontal, 14)
                .frame(width: width, height: height)
                .offset(x: slot.midX - width / 2, y: slot.maxY)
        }
    }

    /// On one line below the picture if they can be, wider than it or not. A long title has a line of its own.
    @ViewBuilder
    private func printWords(_ moment: WatchedMoment, tall: Bool, room: CGFloat) -> some View {
        let name = Text(verbatim: cut.notice ?? title).font(.title3).lineLimit(1).minimumScaleFactor(0.7)
        let leave = CutButton("Done", icon: "checkmark", primary: true, action: done)
            .keyboardShortcut(.cancelAction)
            .accessibilityIdentifier("cut-done")
        let line = HStack(spacing: 14) {
            name.frame(maxWidth: .infinity, alignment: .leading)
            stepper(moment)
            leave
        }
        let lines = VStack(alignment: .leading, spacing: tall ? 12 : 2) {
            name
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { stepper(moment); Spacer(minLength: 0); leave }
                VStack(alignment: .leading, spacing: 8) { stepper(moment); leave }
            }
        }
        if tall { lines } else {
            ViewThatFits(in: .horizontal) {
                line
                ViewThatFits(in: .horizontal) {
                    line.fixedSize(horizontal: true, vertical: false)
                    lines
                }
                .frame(width: room)
            }
        }
    }

    private func stepper(_ moment: WatchedMoment) -> some View {
        HStack(spacing: 0) {
            Button { step(-1) } label: { chevron("chevron.left") }
                .disabled(cut.earlier == nil)
                .keyboardShortcut(.leftArrow, modifiers: [])
                .accessibilityLabel("Earlier moment")
            Button { act(cut.replay) } label: {
                HStack(spacing: 7) {
                    Image(systemName: "arrow.counterclockwise").foregroundStyle(.ferrex(.playAction))
                    Text("Replay").fontWeight(.semibold)
                    Text(verbatim: clock(moment.positionMS)).monospacedDigit().foregroundStyle(.ferrex(.muted))
                }
                .font(.subheadline).lineLimit(1).fixedSize()
                .padding(.horizontal, 6).frame(minHeight: 44).contentShape(Rectangle())
            }
            .disabled(!cut.canReplay)
            .keyboardShortcut(.defaultAction)
            .accessibilityLabel("Replay \(moment.lengthMS / 1_000) seconds from \(clock(moment.positionMS))")
            .accessibilityFocused($onPrimary)
            .accessibilityIdentifier("cut-replay")
            Button { step(1) } label: { chevron("chevron.right") }
                .disabled(cut.showsEnding)
                .keyboardShortcut(.rightArrow, modifiers: [])
                .accessibilityLabel("Later moment")
        }
        .buttonStyle(FerrexPressableButtonStyle())
        .background { RoundedRectangle(cornerRadius: 12).stroke(.ferrex(.line)) }
    }

    /// Where the picture of `moment` is on the page, for an excerpt that grows out of it.
    private func slot(of moment: WatchedMoment, _ size: CGSize, _ insets: CutLayout.Insets) -> CGRect {
        if stage == .print {
            return CutLayout.single(size: size, insets: insets, aspect: moment.aspect,
                                    words: size.height > size.width ? words * 2.4 : words + 14)
        }
        return CutLayout(size: size, insets: insets, aspect: moment.aspect, words: words).past
    }

    // MARK: Words

    private func step(_ by: Int) {
        act { withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) { cut.step(by) } }
    }

    private func primaryAction() {
        if let excerpt = cut.excerpt { return excerpt.toggle() }
        switch stage {
        case .between: cut.goOn()
        case .waiting, .opening: cut.stay()
        case .rest: done()
        case .print: cut.replay()
        case .unknown(checking: false): cut.retry()
        default: cut.wake()
        }
    }

    private var title: String { cut.ending?.request.title ?? "" }

    private var context: [String] {
        guard let ending = cut.ending, let episode = ending.episode else { return [] }
        let place = [ending.series, episode.short].filter { !$0.isEmpty }
        // Only what is known. An order that could not be read says neither, nor does a special.
        let last = ending.standing.map { $0 == .finale ? "Series finale" : "Caught up" }
        return place + [last].compactMap { $0 }
    }

    private func past(_ moment: WatchedMoment) -> [String] {
        if let notice = cut.notice { return [notice] }
        let number = cut.ending?.episode.map { $0.season == 0 ? $0.short : "E\($0.number)" }
        let time = clock(moment.positionMS)
        return [[number, title, time].compactMap { $0 }.joined(separator: " · "),
                [number, time].compactMap { $0 }.joined(separator: " · ")]
    }

    private var onwardName: String { cut.onward?.episode.name(beside: cut.ending?.episode) ?? "the next episode" }

    private var onwardVerb: String {
        if stage == .waiting { return "Opening \(onwardName)…" }
        return cut.onward?.positionMS == nil ? "Play next episode" : "Resume \(onwardName)"
    }

    private var plainVerb: String {
        guard let position = cut.onward?.positionMS else { return "Play \(onwardName)" }
        return "Resume \(onwardName) · \(clock(position))"
    }

    private static let tryAgain = "It couldn’t open. Try again."

    private var onwardDetail: String {
        if stage == .waiting { return "" }
        if cut.trouble != nil { return Self.tryAgain }
        if let position = cut.onward?.positionMS { return "Paused at \(clock(position))" }
        if let next = cut.onward?.episode, let last = cut.ending?.episode, next.season != last.season { return "Next season" }
        return cut.ending?.series ?? ""
    }

    private var onwardLabel: String {
        let fresh = cut.onward?.positionMS == nil
        let verb = fresh ? "Play next episode, \(onwardName)" : onwardVerb
        return fresh && cut.trouble == nil ? verb : "\(verb). \(onwardDetail)"
    }

    private func clock(_ milliseconds: UInt64) -> String { PlayerClock.label(Double(milliseconds) / 1_000) }

    /// The news. What can be done about it VoiceOver reads from the button that it moves to.
    private func announce() {
        let words: String? = switch stage {
        case .dark, .opening: "\(title) finished."
        case .waiting: onwardVerb
        case .unknown(checking: true): "Checking for the next episode."
        case .unknown(checking: false): "Couldn’t load the next episode."
        case .between, .rest, .print: nil
        }
        if let words { AccessibilityNotification.Announcement(words).post() }
        if stage != .dark, stage != .opening { onPrimary = true }
    }
}

/// A page that comes out of the dark, in its own time.
private struct Arrival: ViewModifier {
    let time: Double
    @State private var here = false

    func body(content: Content) -> some View {
        content.opacity(here ? 1 : 0)
            .onAppear { withAnimation(.easeOut(duration: time)) { here = true } }
    }
}

/// The whole of a picture, or as much as fits a place that only hints at it.
private struct CutPicture: View {
    let image: UIImage?
    var fills = false

    var body: some View {
        ZStack {
            Color.black
            if let image {
                Image(uiImage: image).resizable().aspectRatio(contentMode: fills ? .fill : .fit)
            }
        }
        .accessibilityHidden(true)
    }
}

/// Several things about one title, on a line together or each on its own.
private struct CutLine: View {
    let parts: [String]

    var body: some View {
        ViewThatFits(in: .horizontal) {
            Text(verbatim: parts.joined(separator: " · ")).lineLimit(1)
            Text(verbatim: parts.joined(separator: "\n"))
        }
    }
}

/// What a side does, and to what.
private struct CutWords: View {
    @ScaledMetric(relativeTo: .subheadline) private var side = 18.0
    /// Nil while something is on its way.
    let icon: String?
    let verb: String
    let extra: String?
    /// The first of these that has room.
    let details: [String]
    let chosen: Bool

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if let icon {
                Image(systemName: icon).foregroundStyle(.ferrex(chosen ? .playAction : .muted)).frame(width: side)
            } else {
                // A spinner has no baseline of its own. It turns beside the middle of the letters.
                let middle = side * 0.28
                ProgressView().controlSize(.small).tint(.white).frame(width: side)
                    .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + middle }
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: verb).fontWeight(.semibold).foregroundStyle(.ferrex(chosen ? .text : .muted))
                    if let extra { Text(verbatim: extra).font(.footnote).foregroundStyle(.ferrex(.muted)) }
                }
                ViewThatFits(in: .horizontal) {
                    ForEach(details, id: \.self) { Text(verbatim: $0) }
                }
                .font(.caption.monospacedDigit()).foregroundStyle(.ferrex(.muted))
            }
        }
        .font(.subheadline)
        .lineLimit(1)
        .minimumScaleFactor(0.75)
    }
}

struct CutButton: View {
    let title: String
    let icon: String
    var accented = false
    var primary = false
    var plain = false
    let action: @MainActor () -> Void

    init(_ title: String, icon: String, accented: Bool = false, primary: Bool = false, plain: Bool = false,
         action: @escaping @MainActor () -> Void) {
        self.title = title
        self.icon = icon
        self.accented = accented
        self.primary = primary
        self.plain = plain
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: icon).imageScale(.small)
                    .foregroundStyle(.ferrex(primary ? .canvas : accented ? .playAction : .text))
                Text(verbatim: title).foregroundStyle(.ferrex(primary ? .canvas : plain ? .muted : .text))
            }
            .font(.subheadline.weight(.medium))
            .lineLimit(1)
            .padding(.horizontal, 14)
            .frame(minHeight: 44)
            .background(.ferrex(primary ? .text : .card).opacity(plain ? 0 : 1), in: RoundedRectangle(cornerRadius: 11))
            .contentShape(Rectangle())
        }
        .buttonStyle(FerrexPressableButtonStyle())
    }
}

/// What stands below the header of the player, on the left and on the right. Nothing covers anything else.
struct PlayerCorners: Layout {
    struct OnTheRight: LayoutValueKey { static let defaultValue = false }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil }
        let ends = places(width, subviews).reduce(CGRect.zero) { $0.union($1) }
        return CGSize(width: width ?? ends.maxX, height: ends.maxY)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (view, place) in zip(subviews, places(bounds.width, subviews)) {
            view.place(at: CGPoint(x: bounds.minX + place.minX, y: bounds.minY + place.minY),
                       proposal: ProposedViewSize(width: bounds.width, height: nil))
        }
    }

    private func places(_ width: CGFloat?, _ subviews: Subviews) -> [CGRect] {
        let sizes = subviews.map { $0.sizeThatFits(ProposedViewSize(width: width, height: nil)) }
        let right = subviews.firstIndex { $0[OnTheRight.self] }
        let left = sizes.indices.filter { $0 != right }
        let corners = CutLayout.corners(width: width ?? sizes.map(\.width).reduce(0, +), left: left.map { sizes[$0] },
                                        right: right.map { sizes[$0] } ?? .zero)
        var places = [CGRect](repeating: corners.right, count: sizes.count)
        for (index, place) in zip(left, corners.left) { places[index] = place }
        return places
    }
}

/// The way back to the ending, in the first moments of the next episode and in its controls.
struct CutOffer: View {
    let cut: PlayerCut

    var body: some View {
        Button { cut.back() } label: {
            // Its words matter more than the picture.
            ViewThatFits(in: .horizontal) {
                label(cut.moments.last)
                label(nil)
            }
            .frame(minHeight: 50)
            .background(.black.opacity(0.78), in: RoundedRectangle(cornerRadius: 14))
            .overlay { RoundedRectangle(cornerRadius: 14).stroke(.white.opacity(0.18)) }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(.white)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("player-back-to-ending")
    }

    private func label(_ moment: WatchedMoment?) -> some View {
        let last = cut.ending?.episode, next = cut.onward?.episode
        return HStack(spacing: 10) {
            Image(systemName: "chevron.left").font(.subheadline.weight(.semibold)).foregroundStyle(.ferrex(.playAction))
            if let moment {
                Image(uiImage: cut.picture(of: moment) ?? UIImage()).resizable().scaledToFill()
                    .frame(width: 60, height: 34).clipShape(RoundedRectangle(cornerRadius: 5))
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: "Back to \(last?.name(beside: next) ?? "the last episode")’s ending")
                    .font(.footnote.weight(.semibold))
                Text(verbatim: "Pause \(next?.name(beside: last) ?? "this episode") here")
                    .font(.caption2).foregroundStyle(.white.opacity(0.8))
            }
            .lineLimit(1)
            .minimumScaleFactor(0.8)
        }
        .padding(.leading, 10).padding(.trailing, 14).padding(.vertical, 8)
    }
}
