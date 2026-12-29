import SwiftUI
import FerrexDesign
import FerrexConnectFfi

/// The draft belongs to Collections. Leaving the page, opening a title, or
/// returning from another tab never submits or replaces a run.
struct CollectionBuilder: View {
    @Bindable var model: CollectionBuilderModel
    let features: LiveFeatureData
    let session: FeatureSession
    let images: any BrowseImageSource
    let navigator: PhoneShellBrowseNavigator
    @Environment(\.dynamicTypeSize) private var textSize
    @FocusState private var editing: Field?
    @State private var confirmReset = false
    private enum Field { case idea, instruction, title }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Button { model.leave() } label: {
                    Image(systemName: "chevron.backward")
                        .frame(minWidth: 44, minHeight: 44)
                }.accessibilityLabel("Back to collections")
                Text("Collection builder").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                if model.page != nil && (model.submission == nil || model.pendingSave || model.submission?.failed == true) {
                    Button("New draft") { confirmReset = true }
                        .font(.subheadline.weight(.medium))
                        .frame(minHeight: 44).disabled(model.busy)
                }
            }
            .padding(.trailing, 16)
            .confirmationDialog("Start a new draft?", isPresented: $confirmReset, titleVisibility: .visible) {
                Button("Discard draft", role: .destructive) { model.reset() }
            } message: {
                Text(model.pendingSave
                     ? "The previous save will stay in Pending saves in Collections. You can check it there."
                     : model.submission?.failed == true
                     ? "The save couldn’t be confirmed. Check Collections and Pending saves before saving another draft."
                     : "This will clear the current picks. Saved collections stay in your library.")
            }
            BrowseRule()
            PageScrollView {
                LazyVStack(alignment: .leading, spacing: 16) {
                    summary.padding(.top, 18).id("top")
                    if model.building {
                        activity
                    } else if let submission = model.submission {
                        CollectionResult(submission: submission, features: features)
                        if case .committed = submission.result {
                            Button("View collections") {
                                model.leave()
                            }
                            .buttonStyle(BrowsePrimaryAction())
                        } else if case .conflict = submission.result {
                            Button("Start again") { model.reset() }
                        }
                    } else if model.showSave {
                        saveFields
                    } else if let page = model.page {
                        review(page)
                    } else {
                        composer
                    }
                    if model.page != nil && model.submission == nil {
                        ForEach(model.picks, id: \.route) { item in
                            if !model.showSave || !model.excluded.contains(item.route) {
                                pick(item).id(item.route.kind.rawValue + item.route.media.value)
                            }
                        }
                    }
                }
                .scrollTargetLayout()
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.bottom, 18)
            }
            .frame(maxWidth: 680)
            .padding(.horizontal, 18)
            .scrollPosition(id: $model.scrollTarget)
            .scrollDismissesKeyboard(.interactively)
        }
        .background(BrowsePalette.canvas)
        .foregroundStyle(BrowsePalette.text)
        .tint(BrowsePalette.accent)
        .accessibilityAction(.escape) { model.leave() }
        .ferrexFeedback(model.submission?.saveProblem ?? model.message.map {
            FerrexFeedback("Collection builder", $0, kind: editing == nil ? .alert : .warningToast)
        })
        .task { await model.prepare() }
    }

    @ViewBuilder private var summary: some View {
        if model.building || model.page != nil {
            VStack(alignment: .leading, spacing: 6) {
                Text(model.submission != nil ? "Collection save" : model.showSave ? "Save collection"
                     : model.building ? (model.page == nil ? "Your idea" : "Updating picks") : "Review picks")
                    .font(.title2.bold()).accessibilityAddTraits(.isHeader)
                Text(model.page?.query ?? model.trimmed)
                    .font(.body).foregroundStyle(BrowsePalette.muted)
                if let last = model.page?.lastChange {
                    Label(last, systemImage: "arrow.turn.down.right").font(.callout)
                }
            }
        } else {
            VStack(alignment: .leading, spacing: 8) {
                Text("What belongs together?").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                Text("Describe a theme, mood or time period. Review the library picks, adjust the list and save it when you’re ready.")
                    .font(.callout).foregroundStyle(BrowsePalette.muted)
            }
        }
    }

    @ViewBuilder private var composer: some View {
        if model.available {
            field("Collection description", hint: "Try “Quiet mysteries by the sea”", text: $model.idea,
                  focus: .idea, lines: 3...8)
                .accessibilityIdentifier("collection-idea")
            if model.trimmed.utf8.count > 2048 {
                Text("This idea is too long. Try a shorter description.").foregroundStyle(BrowsePalette.warning)
            }
            Button {
                editing = nil
                Task { await model.build() }
            } label: {
                Label("Build draft", systemImage: "sparkles").frame(maxWidth: .infinity)
            }
            .buttonStyle(BrowsePrimaryAction())
            .disabled(!model.canBuild)
            Label("Uses available movies and series. Your watch history is excluded.", systemImage: "lock")
                .font(.footnote).foregroundStyle(BrowsePalette.muted)
            BrowseRule()
            Text("Try an idea").font(.headline)
            ForEach(["Witty heist films from the 1970s", "Short science fiction series about time travel",
                     "Animated adventures for a rainy day"], id: \.self) { example in
                Button { model.idea = example; editing = .idea } label: {
                    HStack {
                        Text(example).multilineTextAlignment(.leading)
                        Spacer()
                        Image(systemName: "arrow.up.left").foregroundStyle(BrowsePalette.accent)
                    }.frame(minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint("Fills the description for editing")
            }
        } else if model.checking || !model.checked {
            ProgressView("Checking availability…")
        } else {
            BrowseEmptyState(title: "Builder unavailable", message: model.availabilityMessage,
                             action: BrowseRecoveryAction(label: "Check again", symbol: "arrow.clockwise") {
                                 Task { await model.prepare() }
                             })
        }
    }

    private var activity: some View {
        VStack(alignment: .leading, spacing: 14) {
            actionLayout {
                HStack {
                    ProgressView()
                    Text(model.progress?.state ?? "Preparing your draft…").font(.headline)
                }.frame(maxWidth: .infinity, alignment: .leading)
                Button("Cancel") { model.cancel() }.frame(minHeight: 44)
            }
            if let progress = model.progress {
                BuilderMeasurements(progress: progress)
                if progress.cancelling { Text("Waiting for cancellation confirmation.") }
            } else {
                Text("Waiting for activity details.").foregroundStyle(BrowsePalette.muted)
            }
            if model.missedStatus { Text("Connection interrupted. Checking the last update…") }
            if model.page != nil {
                Text("Your current picks stay here while the draft updates.")
            } else {
                Text("You can leave this screen and check back in Collections.")
            }
        }
        .font(.callout)
        .padding(16)
        .background(BrowsePalette.drawer, in: RoundedRectangle(cornerRadius: 12))
    }

    @ViewBuilder private func review(_ notes: CollectionDraft) -> some View {
        Group {
            if let interpretation = notes.interpretation { Text(interpretation).font(.callout) }
            DisclosureGroup("How titles were chosen") {
                VStack(alignment: .leading, spacing: 8) {
                    Text(notes.coverage)
                    if let requirements = notes.requirements { Text(requirements) }
                    ForEach(Array(notes.notices.enumerated()), id: \.offset) { _, text in Text(text) }
                    if let progress = model.progress { BuilderMeasurements(progress: progress) }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(.top, 8)
            }.font(.callout).foregroundStyle(BrowsePalette.muted)
            if let review = notes.reviewID, notes.canRefine {
                actionLayout {
                    field("Change to the draft", hint: "What should change?", text: $model.instruction,
                          focus: .instruction, lines: 1...5)
                        .accessibilityIdentifier("collection-refinement")
                    Button("Refine") {
                        editing = nil
                        Task { await model.refine(review) }
                    }
                    .foregroundStyle(model.canRefine ? BrowsePalette.accent : BrowsePalette.muted)
                    .font(.callout.weight(.semibold))
                    .disabled(!model.canRefine).frame(minHeight: 44)
                }
                if model.instruction.utf8.count > 512 {
                    Text("Try a shorter change.").font(.caption).foregroundStyle(BrowsePalette.warning)
                }
            } else if notes.reviewID == nil {
                Text("This server supplied a preview only. Saving requires support for reviewed drafts.")
                    .font(.footnote).foregroundStyle(BrowsePalette.warning)
            }
        }
        BrowseRule()
        if model.picks.isEmpty {
            Text("No matching titles. Broaden the idea or try a new draft.").font(.callout)
        } else {
            ViewThatFits(in: .horizontal) {
                HStack { count; Spacer(); reviewButton }
                VStack(alignment: .leading, spacing: 8) { count; reviewButton }
            }
            if model.excluded.count > 256 {
                Text("You can exclude up to 256 titles. Restore some titles or narrow the idea.")
            }
        }
    }

    private var count: some View {
        Text("\(model.count) of \(model.picks.count) selected").font(.headline)
    }

    private var reviewButton: some View {
        Button("Review & save") { editing = nil; model.reviewSave() }
            .buttonStyle(BrowsePrimaryAction()).disabled(!model.canReviewSave)
    }

    @ViewBuilder private var saveFields: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Collection name").font(.subheadline.weight(.medium))
            field("Collection name", hint: "Name your collection", text: $model.title, focus: .title, lines: 1...3)
                .disabled(model.preparingSave)
        }
        if model.title.utf8.count > 512 {
            Text("Choose a shorter name.").font(.caption).foregroundStyle(BrowsePalette.warning)
        }
        Text("\(model.count) selected · Private · Automatic updates off")
            .font(.callout).foregroundStyle(BrowsePalette.muted)
        actionLayout {
            Button("Edit picks") { model.editPicks() }
                .frame(minHeight: 44).frame(maxWidth: .infinity, alignment: .leading).disabled(model.busy)
            Button(model.preparingSave ? "Checking…" : "Save collection") {
                editing = nil
                Task { await model.save(using: features, in: session) }
            }
            .buttonStyle(BrowsePrimaryAction()).disabled(!model.canSave)
        }
        BrowseRule()
    }

    private var actionLayout: AnyLayout {
        textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 6))
            : AnyLayout(HStackLayout(spacing: 10))
    }

    private func field(_ label: String, hint: String, text: Binding<String>,
                       focus: Field, lines: ClosedRange<Int>) -> some View {
        // TextField's system placeholder stays single-line at larger type.
        // Let the hint wrap without intercepting taps or VoiceOver.
        ZStack(alignment: .topLeading) {
            if text.wrappedValue.isEmpty {
                Text(hint).foregroundStyle(BrowsePalette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
            TextField(label, text: text, prompt: Text(""), axis: .vertical)
                .textFieldStyle(.plain)
                .lineLimit(lines)
                .focused($editing, equals: focus)
                .accessibilityLabel(label)
        }
        .padding(.vertical, 12).padding(.horizontal, 14)
        .background(BrowsePalette.drawer, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12)
            .stroke(editing == focus ? BrowsePalette.accent : BrowsePalette.line))
        .contentShape(Rectangle())
        .onTapGesture { editing = focus }
    }

    private func pick(_ item: DraftPick) -> some View {
        let included = !model.excluded.contains(item.route)
        let titleLayout = textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 10))
            : AnyLayout(HStackLayout(alignment: .top, spacing: 12))
        return HStack(alignment: .top, spacing: 10) {
            Button {
                guard features.session == session else { return }
                model.scrollTarget = item.route.kind.rawValue + item.route.media.value
                navigator.openDetail(item.route, title: item.title, caller: navigator.caller, leaving: nil)
            } label: {
                titleLayout {
                    BrowseArtwork(key: item.poster, images: images, width: 68)
                        .frame(width: 68, height: 102).clipShape(RoundedRectangle(cornerRadius: 7))
                    VStack(alignment: .leading, spacing: 6) {
                        Text(item.title).font(.headline).strikethrough(!included)
                        Text(item.subtitle).font(.caption).foregroundStyle(BrowsePalette.muted)
                        if let reason = item.interpretation {
                            Text(reason).font(.callout).accessibilityLabel("Reason for this pick. \(reason)")
                        }
                        if !item.facts.isEmpty {
                            Text(item.facts.joined(separator: " · ")).font(.caption).foregroundStyle(BrowsePalette.muted)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                .multilineTextAlignment(.leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens details")
            if !model.showSave {
                Button { model.toggle(item) } label: {
                    Image(systemName: included ? "checkmark.circle.fill" : "circle")
                        .font(.title2).foregroundStyle(included ? BrowsePalette.accent : BrowsePalette.muted)
                        .frame(minWidth: 44, minHeight: 44)
                }.disabled(model.busy)
                .accessibilityLabel(included ? "Remove \(item.title)" : "Restore \(item.title)")
            }
        }.padding(.vertical, 4)
    }
}

private struct BuilderMeasurements: View {
    let progress: BuilderProgress

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(progress.total).font(.subheadline.monospacedDigit()).foregroundStyle(BrowsePalette.muted)
            ForEach(progress.stages, id: \.title) { stage in
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Image(systemName: stage.finished ? "checkmark.circle.fill" : stage.active ? "circle.inset.filled" : "circle")
                        .foregroundStyle(stage.active || stage.finished ? BrowsePalette.accent : BrowsePalette.muted)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(stage.title).font(.subheadline.weight(.semibold))
                        Text(stage.status).monospacedDigit()
                        if let details = stage.details { Text(details) }
                    }
                }
                .font(.caption)
                .accessibilityElement(children: .combine)
            }
        }
    }
}
