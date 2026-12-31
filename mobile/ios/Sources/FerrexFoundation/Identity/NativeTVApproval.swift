import Foundation
import Observation

@MainActor
protocol TVPhoneSession: AnyObject {
    var deviceGrant: NativeDeviceGrant? { get }
    func sendDeviceRequest(_ request: NativeRequest, for grant: NativeDeviceGrant,
                           authenticated: Bool) async throws -> NativeResponse
    func deviceAccountName(for grant: NativeDeviceGrant) async throws -> String
}

#if os(iOS)
extension NativeAuthorityOwner: TVPhoneSession {
    public func tvApproval(link: NativeTVLink?) throws -> NativeTVApproval {
        guard let grant = deviceGrant else { throw NativeRequestError.notReady }
        return try NativeTVApproval(session: self, grant: grant, link: link)
    }
}
#endif

public enum NativeTVFailure: Error, Equatable, Sendable {
    case invalidCode, wrongServer, unsupported, invalidResponse, invalidClock, unavailable
    case denied, conflict, notFound, passwordRequired, rateLimited(Int), invalidRequest

    var refused: Bool {
        switch self {
        case .denied, .notFound, .conflict, .invalidRequest, .passwordRequired, .rateLimited: true
        default: false
        }
    }

    static func from(_ reply: NativeResponse) -> Self {
        struct ErrorBody: Decodable { let error: String }
        let code = try? reply.decodeJSON(ErrorBody.self).error
        switch (reply.status, code) {
        case (401, _): return .passwordRequired
        case (403, "authorization_denied"): return .denied
        case (404, "authorization_not_found"): return .notFound
        case (409, "authorization_conflict"): return .conflict
        case (400, "invalid_request"): return .invalidRequest
        case (429, "rate_limited"):
            let delay = reply.header("Retry-After").flatMap(Int.init) ?? 5
            return .rateLimited(min(max(1, delay), 86_400))
        default: return .unavailable
        }
    }
}

/// Phone-side approval. A link is a prefill only. One user action requests
/// review and a separate action issues one decision for the exact review.
/// Nothing here writes credentials or logs response bodies.
@MainActor @Observable
public final class NativeTVApproval: Identifiable {
    public enum Step: Equatable {
        case input, loading, review, submitting, unknown, checking
        case approved, denied, expired, unconfirmed, ended, closed
    }
    public struct Details: Equatable, Sendable, CustomStringConvertible {
        public let account: String
        public let code: NativeTVCode
        public let device: String
        public let platform: String
        public let remembered: Bool
        public var description: String { "TVApprovalDetails(redacted)" }
    }
    public nonisolated let id = UUID()
    public let grant: NativeDeviceGrant
    public private(set) var suggestedCode: NativeTVCode?
    public private(set) var step: Step = .input
    public private(set) var failure: NativeTVFailure?
    public private(set) var details: Details?
    public private(set) var remainingSeconds = 0
    public private(set) var retrySeconds = 0

    private static let base = "api/v1/auth/tv"
    private let session: any TVPhoneSession
    private let time: @MainActor () -> ContinuousClock.Instant
    private let wall: @MainActor () -> Date
    @ObservationIgnored public var diagnostics: NativeDiagnostics?
    @ObservationIgnored private var work: Task<Void, Never>?
    @ObservationIgnored private var review: TVReviewWire?
    @ObservationIgnored private var receipt: (status: TVStatusWire, approve: Bool)?
    @ObservationIgnored private var expiry: ContinuousClock.Instant?
    @ObservationIgnored private var retry: ContinuousClock.Instant?

    init(session: any TVPhoneSession, grant: NativeDeviceGrant, link: NativeTVLink?,
         time: @escaping @MainActor () -> ContinuousClock.Instant = { .now },
         wall: @escaping @MainActor () -> Date = { Date() }) throws {
        guard session.deviceGrant == grant else { throw NativeRequestError.stale }
        if let link, link.serverID != grant.serverID { throw NativeTVFailure.wrongServer }
        self.session = session
        self.grant = grant
        self.time = time
        self.wall = wall
        self.suggestedCode = link?.code
    }

    public func cancel() { finish(.closed) }

    public func requestReview(_ input: String) {
        tick()
        guard step == .input, retrySeconds == 0 else { return }
        guard let code = NativeTVCode(input) else { failure = .invalidCode; return }
        failure = nil
        suggestedCode = nil
        step = .loading
        diagnostics?.record(.tvReview)
        work = Task { [weak self] in await self?.load(code) }
    }

    private func load(_ code: NativeTVCode) async {
        do {
            try require(.loading)
            let capabilities = try await read(TVCapabilitiesWire.self, request: .init(path: Self.base + "/capabilities"),
                                              during: .loading, authenticated: false)
            try capabilities.validate(grant)
            let name = try await session.deviceAccountName(for: grant)
            try require(.loading)
            let request = try NativeRequest.json(.post, path: Self.base + "/review", body: ["code": code.value])
            let started = time()
            let value = try await read(TVReviewWire.self, request: request, during: .loading)
            let expiresAt = try value.validate(grant)
            let ttl = capabilities.challenge_ttl_seconds
            let remaining = min(Double(ttl), max(0, expiresAt.timeIntervalSince(wall())))
            expiry = min(started.advanced(by: .seconds(ttl)), time().advanced(by: .seconds(remaining)))
            review = value
            details = Details(account: name, code: code, device: value.device.device_name,
                              platform: value.device.platform, remembered: value.device.remember_device)
            step = .review
            tick()
        } catch {
            guard valid(.loading) else { return }
            failure = error as? NativeTVFailure ?? .unavailable
            step = .input
            scheduleRetry(defaultSeconds: 0)
        }
    }

    public func decide(approve: Bool) {
        tick()
        guard step == .review, let review else { return }
        do {
            let body = try TVDecisionWire(review: review, approve: approve, date: wall())
            let request = try NativeRequest.json(.post, path: path(review.status), body: body)
            self.review = nil
            details = nil
            self.receipt = (review.status, approve)
            step = .submitting
            work = Task { [weak self] in await self?.settle(request, during: .submitting) }
        } catch {
            finish(.ended, failure: error as? NativeTVFailure ?? .invalidResponse)
        }
    }

    public func checkDecision() {
        tick()
        guard step == .unknown, retrySeconds == 0, let receipt else { return }
        let request = NativeRequest(path: path(receipt.status))
        step = .checking
        work = Task { [weak self] in await self?.settle(request, during: .checking) }
    }

    private func path(_ status: TVStatusWire) -> String {
        Self.base + "/requests/" + status.challenge_id + "/decision"
    }

    private func settle(_ request: NativeRequest, during phase: Step) async {
        do {
            tick()
            try require(phase)
            if phase == .submitting { diagnostics?.record(.tvDecisionSent) }
            let result = try await read(TVStatusWire.self, request: request, during: phase)
            tick()
            guard step == phase, let receipt else { return }
            _ = try result.validate(after: receipt.status)
            switch result.state {
            case .approved, .issued:
                guard receipt.approve else { throw NativeTVFailure.invalidResponse }
                finish(.approved)
            case .denied:
                guard !receipt.approve else { throw NativeTVFailure.invalidResponse }
                finish(.denied)
            case .expired: finish(.expired)
            case .cancelled, .unavailable, .abandoned: finish(.ended)
            case .pending:
                self.receipt = (result, receipt.approve)
                unknown(nil)
            }
        } catch {
            // A refusal can also arrive after suspension, before the UI timer
            // has had a chance to retire an expired decision.
            tick()
            guard valid(phase) else { return }
            let problem = error as? NativeTVFailure ?? .unavailable
            if phase == .submitting, problem.refused {
                finish(.ended, failure: problem)
            } else { unknown(problem) }
        }
    }

    private func unknown(_ problem: NativeTVFailure?) {
        failure = problem
        step = .unknown
        diagnostics?.record(.tvDecisionUnknown)
        scheduleRetry(defaultSeconds: max(5, receipt?.status.poll_interval_seconds ?? 0))
    }

    private func scheduleRetry(defaultSeconds: Int) {
        let delay: Int
        if case .rateLimited(let seconds) = failure { delay = seconds }
        else { delay = defaultSeconds }
        retry = time().advanced(by: .seconds(delay))
        tick()
    }

    private func read<T: Decodable>(_ type: T.Type, request: NativeRequest, during phase: Step,
                                    authenticated: Bool = true) async throws -> T {
        try require(phase)
        let reply = try await session.sendDeviceRequest(request, for: grant, authenticated: authenticated)
        try require(phase)
        guard reply.isSuccess else { throw NativeTVFailure.from(reply) }
        guard let value = try? reply.decodeJSON(NativeEnvelope<T>.self), value.status == "success" else {
            throw NativeTVFailure.invalidResponse
        }
        return value.data
    }

    private func require(_ phase: Step) throws {
        guard valid(phase) else { throw CancellationError() }
    }

    private func valid(_ phase: Step) -> Bool {
        guard step == phase else { return false }
        guard session.deviceGrant == grant, !Task.isCancelled else { cancel(); return false }
        return true
    }

    /// Suspend-inclusive deadlines. Every command ticks before touching a
    /// handle, even if the UI timer hasn't run since the app resumed.
    public func tick() {
        guard step != .closed else { return }
        guard session.deviceGrant == grant else { cancel(); return }
        let now = time()
        func seconds(_ end: ContinuousClock.Instant?) -> Int {
            guard let end, end > now else { return 0 }
            let duration = now.duration(to: end).components
            return Int(duration.seconds) + (duration.attoseconds > 0 ? 1 : 0)
        }
        retrySeconds = seconds(retry)
        remainingSeconds = seconds(expiry)
        if let expiry, now >= expiry {
            finish(receipt == nil ? .expired : .unconfirmed)
        }
    }

    private func finish(_ final: Step, failure: NativeTVFailure? = nil) {
        work?.cancel()
        work = nil
        step = final
        if final == .expired || final == .unconfirmed { diagnostics?.record(.tvExpired) }
        if failure?.refused == true { diagnostics?.record(.tvRejected) }
        self.failure = failure
        suggestedCode = nil
        details = nil
        review = nil
        receipt = nil
        expiry = nil
        retry = nil
        remainingSeconds = 0
        retrySeconds = 0
    }
}
