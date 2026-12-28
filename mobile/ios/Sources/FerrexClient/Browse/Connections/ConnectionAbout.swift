import SwiftUI

/// Keep the extra read inside the sheet. Selecting a portrait only requests
/// local credits. A later selection or a new session invalidates the sheet.
struct ConnectionAbout: View {
    let name: String
    let profile: MediaConnections.Profile
    let features: LiveFeatureData
    let session: FeatureSession
    let current: @MainActor () -> Bool
    var credit: DetailRailItem? = nil
    var images: (any DetailImageSource)? = nil
    var work: String? = nil
    @Environment(\.dynamicTypeSize) private var type
    @State private var presented = false
    @State private var summary: String?

    private var active: Bool { features.session == session && current() }

    var body: some View {
        let layout = type.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 3))
            : AnyLayout(HStackLayout(alignment: .center, spacing: 12))
        layout {
            Text(summary ?? profile.summary)
                .font(.subheadline)
                .foregroundStyle(DetailPalette.muted)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button {
                if active { presented = true }
            } label: {
                HStack(spacing: 5) {
                    Text("About").font(.subheadline.weight(.semibold))
                    Image(systemName: "chevron.right").font(.caption.bold())
                }
                .fixedSize()
                .frame(minHeight: 44)
                .contentShape(Rectangle())
                .foregroundStyle(DetailPalette.accent)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("About \(name)")
        }
        .sheet(isPresented: $presented) {
            if active {
                ConnectionProfileSheet(name: name, profile: profile, features: features, session: session,
                                       current: { active }, credit: credit, images: images, work: work) {
                    summary = $0.summary
                }
            }
        }
        .onChange(of: active) { _, stillHere in
            if !stillHere {
                summary = nil
                presented = false
            }
        }
    }
}

struct ConnectionProfileSheet: View {
    let name: String
    let profile: MediaConnections.Profile
    let features: LiveFeatureData
    let session: FeatureSession
    let current: @MainActor () -> Bool
    let credit: DetailRailItem?
    let images: (any DetailImageSource)?
    let work: String?
    let update: @MainActor (MediaConnections.Profile) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var type
    @State private var page: MediaConnections.Page?
    @State private var retry = UUID()
    @State private var failed = false

    var body: some View {
        NavigationStack {
            PageScrollView {
                if current() {
                    VStack(alignment: .leading, spacing: 18) {
                        ConnectionProfileContent(name: name, profile: page?.profile ?? profile,
                                                 titles: page?.profileTitles ?? [], credit: credit,
                                                 images: images, work: work)
                        if failed {
                            Text("Couldn’t load the profile.").foregroundStyle(DetailPalette.muted)
                            Button("Try again") {
                                failed = false
                                retry = UUID()
                            }.frame(minHeight: 44)
                        } else if page == nil {
                            ProgressView("Loading profile…").controlSize(.small)
                        }
                    }
                    .padding(20)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .background(DetailPalette.raised)
            .foregroundStyle(DetailPalette.text)
            .navigationTitle("About")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .accessibilityAction(.escape) { dismiss() }
        }
        .presentationDetents(type.isAccessibilitySize ? [.large] : [.fraction(0.72), .large])
        .presentationDragIndicator(.visible)
        .preferredColorScheme(.dark)
        .tint(DetailPalette.accent)
        .task(id: retry) {
            guard current(), let query = profile.about else { return }
            do {
                let answer = try await features.connections(query, in: session)
                guard current(), !Task.isCancelled, let person = answer.profile else { return }
                page = answer
                update(person)
            } catch {
                if current() && !Task.isCancelled { failed = true }
            }
        }
    }
}

extension MediaConnections.Page {
    /// The same title can appear once per job. Identify it by the route.
    var profileTitles: [String] {
        var seen: Set<BrowseDetailRoute> = []
        var names: [String] = []
        for group in groups where group.kind == "credits" {
            for card in group.items {
                if let route = card.open?.route, seen.insert(route).inserted, !card.title.isEmpty {
                    names.append(card.title)
                }
            }
        }
        return names
    }
}

/// A compact identity followed by text that can grow with Dynamic Type.
struct ConnectionProfileContent: View {
    let name: String
    let profile: MediaConnections.Profile
    let titles: [String]
    var credit: DetailRailItem? = nil
    var images: (any DetailImageSource)? = nil
    var work: String? = nil
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            identity
            if let role = credit?.subtitle, !role.isEmpty {
                Text([role, work].compactMap { $0 }.joined(separator: " in "))
            }
            dates
            if let bio = profile.biography {
                Divider()
                VStack(alignment: .leading, spacing: 8) {
                    Text("Biography").font(.headline).accessibilityAddTraits(.isHeader)
                    Text(bio).lineSpacing(3).textSelection(.enabled)
                }
            } else if profile.about == nil {
                Text("No biography available.").foregroundStyle(DetailPalette.muted)
            }
            Divider()
            VStack(alignment: .leading, spacing: 7) {
                Text(profile.count).font(.headline).accessibilityAddTraits(.isHeader)
                if !titles.isEmpty {
                    Text(titles.prefix(6).joined(separator: " · ") + (profile.titleCount > min(titles.count, 6) ? " …" : ""))
                        .foregroundStyle(DetailPalette.muted)
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var identity: some View {
        let layout = type.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
            : AnyLayout(HStackLayout(alignment: .center, spacing: 14))
        return layout {
            DetailArtwork(ref: credit?.art, label: nil, placeholder: "person.fill", images: images,
                          initials: ConnectionStyle.initials(name))
                .frame(width: 64, height: 64)
                .clipShape(Circle())
            VStack(alignment: .leading, spacing: 3) {
                if let department = profile.department {
                    Text(department).font(.subheadline.weight(.semibold)).foregroundStyle(DetailPalette.accent)
                }
                Text(name).font(.title2.bold()).accessibilityAddTraits(.isHeader)
            }
        }
    }

    @ViewBuilder
    private var dates: some View {
        if profile.born != nil || profile.died != nil || profile.birthplace != nil {
            VStack(alignment: .leading, spacing: 8) {
                if let born = profile.born {
                    fact("Born", born, age: profile.died == nil ? profile.age : nil)
                }
                if let died = profile.died {
                    fact("Died", died, age: profile.age)
                }
                if let birthplace = profile.birthplace {
                    fact("Birthplace", birthplace)
                }
            }
        }
    }

    private func fact(_ key: String, _ value: String, age: Int? = nil) -> some View {
        let layout = type.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 3))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 12))
        return layout {
            Text(key)
                .foregroundStyle(DetailPalette.muted)
                .frame(minWidth: type.isAccessibilitySize ? 0 : 80, alignment: .leading)
            Text(value + (age.map { " (age \($0))" } ?? ""))
        }
        .font(.subheadline)
        .accessibilityElement(children: .combine)
    }
}
