import Foundation
import Observation
import FerrexConnectFfi

/// Movie and series picks share one reviewed order, independent of the
/// search tabs. The route is the single source of each title's identity.
struct DraftPick: Hashable, Sendable {
    let route: BrowseDetailRoute
    let title: String
    let subtitle: String
    var poster: BrowseImageKey?
    var facts: [String] = []
    var interpretation: String?
}

struct CollectionDraft: Sendable {
    let query: String
    let picks: [DraftPick]
    let coverage: String
    var requirements: String?
    var notices: [String] = []
    var interpretation: String?
    var reviewID: UUID?
    var lastChange: String?
    var canRefine = true
}

enum DraftOutcome: Sendable {
    case ready(CollectionDraft)
    case failure(String)
}

/// Collection requests are separate from the library lookup service. The
/// session owner replaces this model on any authority change.
@MainActor
protocol CollectionBuilding: AnyObject, Sendable {
    var supportsDiscovery: Bool { get }
    var availabilityMessage: String? { get }
    var progress: BuilderProgress? { get }
    var missedStatus: Bool { get }
    func prepareDiscovery() async
    func discover(_ text: String) async -> DraftOutcome
    func followUp(_ text: String, review: UUID, instruction: String) async -> DraftOutcome
    func prepareSave(review: UUID, title: String, picks: [BuilderPick]) async throws -> CollectionWrite
}

@MainActor
@Observable
final class CollectionBuilderModel {
    private let service: any CollectionBuilding
    @ObservationIgnored private var run: Task<DraftOutcome, Never>?
    @ObservationIgnored private var generation = UUID()
    private(set) var checking = false
    private(set) var checked = false
    private(set) var building = false
    private(set) var preparingSave = false
    private(set) var submission: CollectionSubmission?
    private(set) var message: String?
    private(set) var page: CollectionDraft?
    private var reviewedProgress: BuilderProgress?
    var picks: [DraftPick] { page?.picks ?? [] }
    private(set) var excluded = Set<BrowseDetailRoute>()
    var presented = false
    var idea = ""
    var instruction = ""
    var title = ""
    var scrollTarget: String?
    private(set) var showSave = false

    init(service: any CollectionBuilding) {
        self.service = service
    }

    var saved: Bool {
        if case .committed = submission?.result { return true }
        return false
    }

    var pendingSave: Bool {
        submission?.result == .pending || submission?.result == .unresolved
    }

    var available: Bool { service.supportsDiscovery }
    var availabilityMessage: String {
        service.availabilityMessage ?? "This server or account doesn’t currently offer collection drafts."
    }
    var progress: BuilderProgress? { building ? service.progress : reviewedProgress }
    var missedStatus: Bool { service.missedStatus }
    var trimmed: String { idea.trimmingCharacters(in: .whitespacesAndNewlines) }
    var count: Int { picks.count - excluded.count }
    var busy: Bool { building || preparingSave || submission?.busy == true }
    var canBuild: Bool {
        available && !checking && !busy && page == nil && trimmed.count >= 2 && trimmed.utf8.count <= 2048
    }
    var canRefine: Bool {
        let change = instruction.trimmingCharacters(in: .whitespacesAndNewlines)
        return !busy && submission == nil && !showSave && page?.reviewID != nil && page?.canRefine == true
            && !change.isEmpty && change.utf8.count <= 512
    }
    var canReviewSave: Bool {
        !busy && count > 0 && excluded.count <= 256 && submission == nil && page?.reviewID != nil
    }
    var canSave: Bool {
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        return canReviewSave && showSave && !name.isEmpty && name.utf8.count <= 512
    }

    func prepare() async {
        guard !checking, !available else { return }
        checking = true
        await service.prepareDiscovery()
        checking = false
        checked = true
    }

    func build() async {
        guard canBuild else { return }
        let query = trimmed
        let service = self.service
        await execute(query, Task { await service.discover(query) })
    }

    func refine(_ review: UUID) async {
        guard canRefine, page?.reviewID == review, let query = page?.query else { return }
        let change = instruction.trimmingCharacters(in: .whitespacesAndNewlines)
        let service = self.service
        await execute(query, Task { await service.followUp(query, review: review, instruction: change) })
    }

    private func execute(_ query: String, _ task: Task<DraftOutcome, Never>) async {
        let token = UUID()
        generation = token
        run = task
        message = nil
        building = true
        scrollTarget = "top"
        let outcome = await task.value
        guard generation == token else { return }
        building = false
        run = nil
        guard case .ready(let next) = outcome else {
            if case .failure(let reason) = outcome { message = reason }
            return
        }
        let identities = Set(next.picks.map(\.route))
        guard next.query == query, identities.count == next.picks.count,
              identities.allSatisfy({ $0.kind == .movie || $0.kind == .series }) else {
            message = "Some titles couldn’t be verified. Try again."
            return
        }
        // A follow-up can reorder the same works. Keep their local removals.
        excluded.formIntersection(identities)
        reviewedProgress = service.progress
        page = next
        instruction = ""
    }

    func cancel() {
        guard building else { return }
        generation = UUID()
        run?.cancel()
        run = nil
        building = false
        message = page == nil ? "Draft stopped. Nothing was saved." : "Change stopped. Your previous picks are still here."
    }

    func toggle(_ item: DraftPick) {
        guard !busy, !showSave, submission == nil, picks.contains(item) else { return }
        if !excluded.insert(item.route).inserted { excluded.remove(item.route) }
    }

    func leave() {
        if case .committed = submission?.result { reset() }
        presented = false
    }

    func reset() {
        guard !busy else { return }
        generation = UUID()
        idea = ""
        title = ""
        instruction = ""
        message = nil
        page = nil
        reviewedProgress = nil
        excluded = []
        showSave = false
        submission = nil
        scrollTarget = "top"
    }

    func reviewSave() {
        guard canReviewSave else { return }
        showSave = true
        message = nil
        scrollTarget = "top"
    }

    func editPicks() {
        guard !busy, submission == nil else { return }
        showSave = false
        message = nil
    }

    func save(using features: LiveFeatureData, in session: FeatureSession) async {
        guard canSave, let review = page?.reviewID, features.builder === self else { return }
        preparingSave = true
        message = nil
        defer { preparingSave = false }
        do {
            // The journal accepts one unresolved collection operation at a
            // time. A previous save should leave this review fully editable.
            let pending = try await features.outstanding(in: session)
            guard pending.isEmpty else {
                message = "Check the pending save in Collections before saving this draft."
                return
            }
            let choices = try picks.map { item in
                BuilderPick(item: try ContentId(item.route.item), included: !excluded.contains(item.route))
            }
            let command = try await service.prepareSave(review: review, title: title, picks: choices)
            _ = try features.current(session)
            guard features.builder === self, page?.reviewID == review else { return }
            let save = CollectionSubmission(command, in: session)
            submission = save
            await save.update(using: features)
        } catch {
            message = "Couldn’t verify these picks. Check your connection and try again."
        }
    }
}
