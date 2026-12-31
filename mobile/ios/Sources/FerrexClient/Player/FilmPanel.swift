import SwiftUI
import FerrexConnectFfi
import FerrexDesign
import FerrexFoundation

/// What the player shows about a film on request.
enum FilmPanel {
    case quality
    case details
}

extension FilmSource {
    /// Below its name: the cut and what its picture is like, or why it cannot play now.
    var line: String {
        trouble ?? [cut, about].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// What the viewer agrees to when nothing else plays.
    var invitation: String { "Play from \(name == "This server" ? "this server" : name)" }
}

/// What the viewer can choose while a film plays: where it comes from, and its quality. A `low` screen has no room for
/// one above the other.
struct FilmChoices: View {
    let film: NativeFilmView
    let low: Bool
    let pick: (FilmSource) -> Void
    let choose: (FilmQuality) -> Void

    var body: some View {
        let layout = low ? AnyLayout(HStackLayout(alignment: .bottom, spacing: 16)) : AnyLayout(VStackLayout(spacing: 12))
        layout {
            if !film.sources.isEmpty {
                // Beside the line, wide enough for most of what there is to say about a file.
                FilmSources(sources: film.sources, choose: pick)
                    .frame(maxWidth: low && film.scale != nil ? 372 : 440)
                    .layoutPriority(1)
            }
            if let scale = film.scale {
                QualityScale(film: scale, choose: choose).frame(minWidth: low && !film.sources.isEmpty ? 334 : nil)
            }
        }
    }
}

/// Everything that can play the title, with a mark at what does. A source that does not answer can be chosen as well:
/// that tries it again. Where there is no room for all of them, it says how many there are and begins at the one that plays.
struct FilmSources: View {
    let sources: [FilmSource]
    let choose: (FilmSource) -> Void

    /// Over this much, what goes on below fades. The rows keep as much free at the end.
    private static let below: CGFloat = 16

    var body: some View {
        ViewThatFits(in: .vertical) {
            VStack(alignment: .leading, spacing: 0) {
                heading("Source")
                rows.padding(.bottom, 6)
            }
            VStack(alignment: .leading, spacing: 0) {
                heading("\(sources.count) sources").padding(.bottom, 8)
                // The rows go under it.
                Color.ferrex(.line).frame(height: 1)
                ScrollViewReader { proxy in
                    ScrollView { rows.padding(.bottom, Self.below) }
                        .scrollIndicatorsFlash(onAppear: true)
                        .mask {
                            VStack(spacing: 0) {
                                Color.black
                                LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: Self.below)
                            }
                        }
                        .onAppear {
                            if let playing = sources.first(where: \.plays) { proxy.scrollTo(playing.file, anchor: .top) }
                        }
                }
            }
        }
        .font(.subheadline)
        .foregroundStyle(.white)
        .background(Color.ferrex(.canvas))
    }

    private func heading(_ words: String) -> some View {
        Text(verbatim: words).font(.footnote).foregroundStyle(.ferrex(.muted)).accessibilityAddTraits(.isHeader)
            .padding(EdgeInsets(top: 12, leading: 18, bottom: 0, trailing: 18))
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(sources, id: \.file) { source in
                PlayerChoice(label: source.name, detail: source.line, selected: source.plays) { choose(source) }
            }
        }
        .padding(.horizontal, 18)
    }
}

/// The qualities of a film along a line, few bits a second at the left. The
/// accent goes as far as the connection does.
struct QualityScale: View {
    let film: FilmScale
    let choose: (FilmQuality) -> Void

    /// What the line leaves for Auto in front of it.
    private static let automatic: CGFloat = 72
    private static let height: CGFloat = 74
    /// Of what the connection carries, in words.
    private static let label: CGFloat = 100
    /// No two steps are closer than this part of the line.
    private static let closest: CGFloat = 0.155
    /// What the connection does not carry.
    private static var beyond: Color { .ferrex(.unseen) }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            line(narrow: false).frame(minWidth: Self.automatic + Self.label / Self.closest)
            // Too close for what is known about the connection to stand among them.
            line(narrow: true)
        }
    }

    private func line(narrow: Bool) -> some View {
        GeometryReader { space in
            let length = space.size.width - Self.automatic
            let place = { (at: UInt32) in Self.automatic + length * CGFloat(at) / 1000 }
            let middle = Self.height / 2
            let reach = film.connection.map { place($0.at) - Self.automatic } ?? 0
            ZStack {
                Color.white.opacity(0.4).frame(width: length, height: 1)
                    .position(x: Self.automatic + length / 2, y: middle)
                Color.ferrex(.accent).frame(width: reach, height: 3)
                    .position(x: Self.automatic + reach / 2, y: middle)
                automatic.position(x: Self.automatic * 0.375, y: middle)
                ForEach(film.steps, id: \.quality) { step in
                    self.step(step, width: length * Self.closest).position(x: place(step.at), y: middle)
                }
                if let connection = film.connection {
                    let at = narrow ? place(connection.at) : connection.labelAt.map(place)
                    let ends = (Self.automatic + Self.label / 2, space.size.width - Self.label / 2)
                    HStack(spacing: 5) {
                        Image(systemName: "wifi").font(.system(size: 11, weight: .semibold))
                        if at != nil { Text("\(connection.rate) here").font(.system(size: 12)) }
                    }
                    .foregroundStyle(.ferrex(.accent))
                    .fixedSize()
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("The connection carries \(connection.rate)")
                    .position(x: at.map { min(max($0, ends.0), ends.1) } ?? space.size.width - 7, y: narrow ? 80 : 56)
                    .allowsHitTesting(false)
                }
            }
        }
        .frame(height: narrow && film.connection != nil ? Self.height + 16 : Self.height)
    }

    private var automatic: some View {
        let chosen = film.chosen == .auto
        return Button { choose(.auto) } label: {
            Text("Auto").font(.system(size: 14, weight: chosen ? .semibold : .regular))
                .foregroundStyle(chosen ? .ferrex(.accent) : .white)
                .frame(width: Self.automatic * 0.75, height: Self.height, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Automatic quality")
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }

    private func step(_ step: FilmStep, width: CGFloat) -> some View {
        let marked = step.plays || step.quality == film.chosen
        let beyond = film.connection.map { step.at > $0.at } ?? false
        let color: Color = marked ? .ferrex(.accent) : beyond ? Self.beyond : .white
        let name = [step.name, width >= 130 ? step.about : nil].compactMap { $0 }.joined(separator: " · ")
        let rate = step.rate.map { step.quality == .original ? "\($0) Mb/s" : $0 } ?? ""
        let spoken = [step.name, step.about, step.rate.map { "\($0) megabits a second" }, step.plays ? "plays now" : nil]
        return Button { choose(step.quality) } label: {
            ZStack {
                color.frame(width: step.plays ? 3 : 1, height: step.plays ? 15 : 11)
                VStack {
                    Text(verbatim: name).font(.system(size: 14, weight: marked ? .semibold : .regular)).foregroundStyle(color)
                    Spacer()
                    Text(verbatim: rate).font(.system(size: 12))
                        .foregroundStyle(beyond && !marked ? Self.beyond : .ferrex(.muted))
                }
                .fixedSize(horizontal: true, vertical: false)
                .padding(.top, 9)
                .padding(.bottom, 11)
            }
            .frame(width: width, height: Self.height)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: spoken.compactMap { $0 }.joined(separator: ", ")))
        .accessibilityAddTraits(step.quality == film.chosen ? .isSelected : [])
    }
}

/// A few words that say what the server makes of the film: when it begins or
/// goes on in another form, and with the controls.
struct FilmNote: View {
    let note: String?
    let controls: Bool
    @State private var last: String?
    @State private var fresh = false

    var body: some View {
        ZStack {
            if let note, fresh || controls {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.triangle.2.circlepath").accessibilityHidden(true)
                    Text(verbatim: note).lineLimit(1)
                }
                .font(.system(size: 14))
                .foregroundStyle(.white)
                .padding(EdgeInsets(top: 6, leading: 8, bottom: 6, trailing: 40))
                .background(LinearGradient(colors: [.ferrex(.canvas).opacity(0.72), .clear], startPoint: .leading, endPoint: .trailing))
                .accessibilityElement(children: .combine)
            }
        }
        .task(id: note) {
            // The film can go on as before after a moment without any.
            fresh = note != nil && note != last
            guard fresh else { return }
            last = note
            do { try await Task.sleep(for: .seconds(6)) } catch { return }
            fresh = false
        }
    }
}

/// One line for each thing there is to know about what plays.
struct FilmDetails: View {
    let details: [FilmDetail]
    let more: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 14, verticalSpacing: 7) {
                ForEach(details, id: \.self) { one in
                    GridRow {
                        Text(verbatim: one.label).foregroundStyle(.ferrex(.muted))
                        Text(verbatim: one.value).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            Button(action: more) {
                Text("Player and sound checks").foregroundStyle(.ferrex(.accent))
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .font(.footnote)
        .foregroundStyle(.white)
        .padding(EdgeInsets(top: 14, leading: 18, bottom: 2, trailing: 18))
        .frame(maxWidth: 440)
        .background(Color.ferrex(.canvas))
    }
}
