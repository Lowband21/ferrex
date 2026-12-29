import SwiftUI
import FerrexDesign

/// The app's version and license, and the notices of the open-source
/// components this build includes.
struct SettingsAboutView: View {
    let model: AccountSettingsModel

    var body: some View {
        List {
            VStack(alignment: .leading, spacing: 4) {
                Text(model.build.displayName)
                    .font(.title2.weight(.semibold))
                    .foregroundStyle(SettingsPalette.text)
                Text(model.build.versionText)
                    .font(.subheadline)
                    .foregroundStyle(SettingsPalette.muted)
                    .textSelection(.enabled)
            }
            .padding(.vertical, 8)
            .accessibilityElement(children: .combine)
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            Section {
                noticeLink(.ferrex, title: "License")
            }
            Section {
                VStack(alignment: .leading, spacing: 12) {
                    Image("TMDB")
                        .renderingMode(.original)
                        .resizable()
                        .scaledToFit()
                        .frame(maxWidth: 124)
                        .padding(10)
                        .background(Color.black, in: RoundedRectangle(cornerRadius: 6))
                        .accessibilityLabel("The Movie Database")
                    Text("This product uses the TMDB API but is not endorsed or certified by TMDB.")
                        .font(.subheadline)
                        .foregroundStyle(SettingsPalette.text)
                }
                .padding(.vertical, 6)
            } header: {
                SettingsSectionHeader("Metadata credits")
            }
            Section {
                ForEach(model.notices) { notice in
                    noticeLink(notice, title: notice.name)
                }
            } header: {
                SettingsSectionHeader("Third-party notices")
            }
        }
        .settingsList()
        .settingsPage(SettingsRoute.about.settingsTitle)
    }

    private func noticeLink(_ notice: ThirdPartyNotice, title: String) -> some View {
        NavigationLink(value: SettingsRoute.notice(notice.id)) {
            SettingsRowLabel(title: title, detail: notice.license, symbol: "doc.text")
        }
        .settingsRow()
    }
}

/// One component's notice: what it is, its license, links to its source and
/// license, and the full license text where the license asks for it.
struct SettingsNoticeView: View {
    let notice: ThirdPartyNotice

    var body: some View {
        PageScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                Text(notice.name)
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(SettingsPalette.text)
                    .accessibilityAddTraits(.isHeader)
                Text(notice.license)
                    .font(.subheadline.monospaced())
                    .foregroundStyle(SettingsPalette.accent)
                Text(notice.summary)
                    .font(.body)
                    .foregroundStyle(SettingsPalette.text)
                Text(notice.notice)
                    .font(.footnote)
                    .foregroundStyle(SettingsPalette.text)
                    .textSelection(.enabled)
                ForEach(notice.links, id: \.url) { reference in
                    Link(destination: reference.url) {
                        Label(reference.title, systemImage: "arrow.up.right")
                            .font(.subheadline)
                    }
                    .tint(SettingsPalette.accent)
                }
                if let text = notice.licenseText {
                    Rectangle()
                        .fill(SettingsPalette.line)
                        .frame(height: 1)
                        .accessibilityHidden(true)
                    ForEach(Array(text.components(separatedBy: "\n\n").enumerated()), id: \.offset) { paragraph in
                        Text(paragraph.element)
                            .font(.caption.monospaced())
                            .foregroundStyle(SettingsPalette.muted)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background { FerrexGround() }
        .settingsPage(notice.name)
    }
}
