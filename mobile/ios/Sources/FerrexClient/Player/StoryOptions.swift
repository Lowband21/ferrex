import SwiftUI
import UIKit

struct StoryStatus: View {
    let message: String
    let waiting: Bool

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            if waiting { ProgressView().tint(.white).accessibilityHidden(true) }
            else { Image(systemName: "info.circle").accessibilityHidden(true) }
            Text(verbatim: message)
                .font(.subheadline.weight(.medium))
                .lineLimit(3)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(12)
        .background(.white.opacity(0.14), in: RoundedRectangle(cornerRadius: 12))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("story-status")
        .onChange(of: message) { _, next in
            if UIAccessibility.isVoiceOverRunning, !waiting {
                UIAccessibility.post(notification: .announcement, argument: next)
            }
        }
    }
}

struct StoryPauseToggle: View {
    let story: StoryController

    var body: some View {
        if story.source?.pause_context == true {
            Toggle(isOn: Binding(get: { !story.hidden }, set: { story.setHidden(!$0) })) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Show Story on pause").font(.callout)
                    Text("This device only. Hiding keeps your Story history and edits.").font(.footnote)
                }
            }
            .accessibilityIdentifier("story-on-pause")
        }
    }
}

struct StoryOptions: View {
    @Bindable var story: StoryController
    @Binding var confirmErase: Bool
    private var context: StoryContext? { story.context }
    private var limits: StoryContext? { story.reportFailed ? nil : story.context }

    var body: some View {
        if story.contextFailed || context?.canRetry == true {
            Button("Check again") { story.refresh() }
        }
        if let quote = context?.earlier ?? context?.line {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: context?.earlier == nil ? "Just said" : quote.moment.label)
                    .font(.caption.weight(.semibold))
                Text(verbatim: "“\(quote.text)”").textSelection(.disabled)
            }
        }
        let needsHistory = context?.recap == "no_coverage" || story.includeEarlier
        if needsHistory { scopeAction }
        if story.source?.pause_context == true {
            action(context?.replayTitle ?? "Replay last few seconds", reason: limits?.reason(.recent)) {
                story.preview(.recent)
            }
        }
        action(context?.suggestions == nil ? "Show me why" : "Choose an earlier mention",
               reason: limits?.reason(.callback)) { story.preview(.callback) }
        action("Catch me up", reason: limits?.reason(.recap), shown: limits?.reason(.callback)) {
            story.preview(.recap)
        }
        if !needsHistory { scopeAction }
        Divider()
        action("Browse story threads", reason: limits?.browseReason) { story.browseThreads() }
        threadSearch
        Divider()
        StoryPauseToggle(story: story)
        if story.canManage {
            Button("Saved edits") { story.listEdits() }
            Button("Turn off Story…", role: .destructive) { confirmErase = true }
        }
    }

    @ViewBuilder private var scopeAction: some View {
        if story.includeEarlier {
            Button("Use only what I watched here") { story.excludeEarlier() }
        } else if story.offerEarlier {
            Button("Include earlier episodes…") { story.ask(.earlier) }
                .accessibilityIdentifier("story-include-earlier")
        } else if story.offerMovie {
            Button("Recap the movie so far…") { story.ask(.movie) }
                .accessibilityIdentifier("story-movie-so-far")
        }
    }

    @ViewBuilder private var threadSearch: some View {
        let reason = story.query.utf8.count > 512
            ? "Try a shorter phrase." : limits?.reason(.thread, query: story.query)
        TextField("Character or phrase (optional)", text: $story.query)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .padding(12)
            .background(.white.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
            .disabled(limits?.searchReason != nil)
            .accessibilityHint(limits?.searchReason ?? "")
            .accessibilityIdentifier("story-query")
        action("Follow this thread", reason: reason, shown: limits?.browseReason) { story.preview(.thread) }
        if let offset = story.more {
            Button("More from this thread") { story.preview(.thread, offset: offset) }
        }
    }

    /// Touch users can read the next step without hovering or activating
    /// a disabled control. Keep the same reason available to VoiceOver.
    private func action(_ title: String, reason: String?, shown: String? = nil,
                        perform: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Button(title, action: perform)
                .disabled(reason != nil)
                .opacity(reason == nil ? 1 : 0.6)
                .accessibilityHint(reason ?? "")
            if let reason, reason != shown {
                Text(verbatim: reason)
                    .font(.footnote)
                    .foregroundStyle(.white.opacity(0.86))
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}
