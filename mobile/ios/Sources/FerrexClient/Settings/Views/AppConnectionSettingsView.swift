import SwiftUI
import FerrexDesign
import UIKit
import FerrexConnectFfi
import FerrexPresentationCore

/// Android's "App & connection" page: account-backed subtitles, this
/// device's settings and version, the connection's recovery actions,
/// downloaded library data and Diagnostics.
struct AppConnectionSettingsView: View {
    let model: AccountSettingsModel
    @State private var story: StoryPreference?
    @Environment(\.openURL) private var openURL
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        List {
            if model.isSignedIn { subtitlesSection }
            if let story { StorySettingsSection(preference: story, preferences: model.preferences) }
            if model.playerOrientationEnabled {
                playbackSection
                mobileDataSection
            }
            deviceSection
            connectionSection
            librarySection
            Section {
                NavigationLink(value: SettingsRoute.diagnostics) {
                    SettingsRowLabel(title: SettingsRoute.diagnostics.settingsTitle,
                                     detail: SettingsRoute.diagnostics.settingsDetail,
                                     symbol: SettingsRoute.diagnostics.settingsSymbol)
                }
                .settingsRow()
            }
        }
        .settingsList()
        .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: model.subtitles)
        .ferrexFeedback(model.subtitles.message.map { message in
            FerrexFeedback("Subtitle preference", message,
                           action: FerrexStatusAction("Refresh subtitle preference") {
                               if !model.subtitles.pending { Task { await model.loadSubtitleMode() } }
                           })
        })
        .task(id: model.accountScope) { await model.loadSubtitleMode() }
        .task(id: model.storyLogin) {
            let next = StoryPreference(model: model)
            story = next
            await next?.load()
        }
        .refreshable {
            await model.loadSubtitleMode()
            await story?.load()
        }
        .settingsPage(SettingsRoute.appAndConnection.settingsTitle)
    }

    // MARK: Subtitles

    private var subtitlesSection: some View {
        Section {
            if model.subtitles.unavailable {
                SettingsNote("Subtitle preferences are not available in this build.").settingsRow()
            } else {
                SettingsNote("Auto keeps subtitles off when audio in the library language is available, "
                             + "and turns on matching subtitles when it isn't.")
                    .settingsRow()
                ForEach(AccountSubtitleMode.allCases, id: \.self) { mode in
                    SettingsChoiceRow(title: mode.title, selected: model.subtitles.mode == mode,
                                      enabled: !model.subtitles.pending && model.subtitles.mode != nil) {
                        Task { await model.selectSubtitleMode(mode) }
                    }
                    .settingsRow()
                }
            }
        } header: {
            HStack {
                SettingsSectionHeader("Subtitles")
                if model.subtitles.pending {
                    ProgressView().accessibilityLabel("Updating subtitle preference")
                }
            }
        }
    }

    // MARK: Playback on this device

    private var playbackSection: some View {
        Section {
            Toggle(isOn: Binding(get: { model.autoplaysNextEpisode }, set: { model.autoplayNextEpisode($0) })) {
                SettingsRowLabel(title: "Autoplay next episode",
                                 detail: "It starts by itself. You can always go back to the ending.",
                                 symbol: "forward.end")
            }
            .toggleStyle(.ferrex)
            .settingsRow()
            SettingsNote("Player orientation. The player's lock control changes it too.").settingsRow()
            // Shown only once the player reads this preference (`playerOrientationEnabled`).
            ForEach(PlayerOrientationChoice.allCases, id: \.self) { choice in
                SettingsChoiceRow(title: choice.title, symbol: choice.symbol,
                                  selected: model.playerOrientation.choice == choice) {
                    model.choosePlayerOrientation(choice)
                }
                .settingsRow()
            }
        } header: {
            SettingsSectionHeader("Playback on this iPhone")
        }
    }

    private var mobileDataSection: some View {
        Section {
            SettingsNote("Videos play in their original quality. With a limit, your server makes those smaller that would take more.")
                .settingsRow()
            mobileDataRow("No limit", nil)
            ForEach(filmDataLimits(), id: \.bitsPerSecond) { limit in
                let gigabytes = (Double(limit.bitsPerSecond) * 3_600 / 8e9).formatted(.number.precision(.fractionLength(1)))
                mobileDataRow("Up to \(gigabytes) GB an hour, for \(limit.lines)p", limit.bitsPerSecond)
            }
        } header: {
            SettingsSectionHeader("Mobile data")
        }
    }

    private func mobileDataRow(_ title: String, _ limit: UInt64?) -> some View {
        SettingsChoiceRow(title: title, selected: model.mobileDataLimit == limit) { model.chooseMobileDataLimit(limit) }
            .settingsRow()
    }

    // MARK: This device

    private var deviceSection: some View {
        Section {
            NavigationLink(value: SettingsRoute.about) {
                SettingsRowLabel(title: model.build.displayName, detail: model.build.versionText, symbol: "info.circle")
            }
            .settingsRow()
            SettingsNote("Text size and motion follow your iOS display and accessibility settings.").settingsRow()
            Button {
                if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
            } label: {
                SettingsRowLabel(title: "Ferrex in iOS Settings", detail: "Local Network access",
                                 symbol: "arrow.up.forward.app")
            }
            .settingsRow()
        } header: {
            SettingsSectionHeader("On this iPhone")
        }
    }

    // MARK: Connection

    private var connectionSection: some View {
        Section {
            if model.session == nil {
                SettingsNote(DiagnosticsSummaryPresenter.notConnected + ".").settingsRow()
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    Text(model.serverLabel ?? "No server chosen")
                        .font(.body)
                        .foregroundStyle(SettingsPalette.text)
                    Text(model.connectionStatus ?? (model.isSignedIn ? "Connected" : "Not connected"))
                        .font(.footnote)
                        .foregroundStyle(SettingsPalette.muted)
                }
                .padding(.vertical, 4)
                .accessibilityElement(children: .combine)
                .settingsRow()
                ForEach(model.connectionActions, id: \.kind) { action in
                    SettingsActionRow(action: action, symbol: action.kind.settingsSymbol,
                                      destructive: action.kind == .resetConnection) {
                        model.request(action.kind)
                    }
                }
            }
        } header: {
            SettingsSectionHeader("Connection")
        }
    }

    // MARK: Library data

    @ViewBuilder
    private var librarySection: some View {
        if model.isSignedIn || model.library != nil {
            Section {
                if let status = model.libraryStatus {
                    SettingsNote(status.summary).settingsRow()
                    if status.showsProgress {
                        ProgressView()
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityLabel("Downloading library information")
                            .settingsRow()
                    }
                    Button { model.refreshLibrary() } label: {
                        SettingsRowLabel(title: "Refresh library", detail: "Download current library information",
                                         symbol: "arrow.clockwise")
                    }
                    .settingsRow()
                    if model.library?.canClearSelected == true {
                        Button { model.requestClearLibraryData() } label: {
                            SettingsRowLabel(title: "Clear downloaded library data",
                                             detail: "Remove this library’s downloaded information from this iPhone",
                                             symbol: "trash")
                        }
                        .settingsRow()
                    }
                } else {
                    SettingsNote("Downloaded library information is not available in this build.").settingsRow()
                }
            } header: {
                SettingsSectionHeader("Library data")
            }
        }
    }
}
