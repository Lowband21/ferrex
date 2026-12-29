import SwiftUI
import FerrexDesign

extension View {
    @MainActor
    func storyEraseConfirmation(_ showing: Binding<Bool>, perform: @escaping @MainActor () -> Void) -> some View {
        confirmationDialog("Turn off Story?", isPresented: showing, titleVisibility: .visible) {
            Button("Turn off and delete", role: .destructive) { perform() }
            Button("Keep Story on", role: .cancel) {}
        } message: {
            Text("Turning off Story erases played ranges, saved Story edits and edit progress for this account on all devices. Ordinary watch history is unchanged.")
        }
    }
}

struct StorySettingsSection: View {
    let preference: StoryPreference
    let preferences: any FerrexPreferenceStore

    var body: some View {
        let state = preference.state
        if state != .hidden {
            Section {
                switch state {
                case .choice(let choice):
                    Toggle(isOn: Binding(
                        get: { !preferences.value(SettingsPreferenceKeys.hideStoryOnPause) },
                        set: { preferences.set(!$0, for: SettingsPreferenceKeys.hideStoryOnPause) }
                    )) {
                        SettingsRowLabel(title: "Show Story on pause",
                                         detail: "This device only. Hiding keeps your Story history and edits.",
                                         symbol: "pause.circle")
                    }
                    .toggleStyle(.ferrex)
                    .settingsRow()
                    StoryPreferenceRow(preference: preference, choice: choice).id(choice.id)
                case .saving:
                    ProgressView("Updating Story…").settingsRow()
                case .uncertain:
                    Button { Task { await preference.load() } } label: {
                        SettingsRowLabel(title: "Check Story status",
                                         detail: "Could not confirm the change. Tap to check this account.",
                                         symbol: "arrow.clockwise")
                    }
                    .settingsRow()
                case .hidden:
                    EmptyView()
                }
            } header: {
                SettingsSectionHeader("Story")
            }
        }
    }
}

private struct StoryPreferenceRow: View {
    let preference: StoryPreference
    let choice: StoryPreference.Choice
    @State private var confirmErase = false

    var body: some View {
        if choice.enabled {
            Button(role: .destructive) { confirmErase = true } label: {
                SettingsRowLabel(title: "Turn off Story…", detail: "On for this account across devices.",
                                 symbol: "clock.arrow.circlepath", tint: SettingsPalette.error,
                                 titleColor: SettingsPalette.error)
            }
            .settingsRow()
            .storyEraseConfirmation($confirmErase) {
                Task { await preference.setEnabled(false, from: choice) }
            }
        } else {
            Button { Task { await preference.setEnabled(true, from: choice) } } label: {
                SettingsRowLabel(title: "Turn on Story",
                                 detail: "Replay scenes you’ve watched by storing played time ranges on your server for this account. "
                                    + StoryPreference.subtitleNote, symbol: "clock.arrow.circlepath")
            }
            .settingsRow()
        }
    }
}
