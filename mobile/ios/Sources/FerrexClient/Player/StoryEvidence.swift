import Foundation
import FerrexFoundation

/// A volatile clock for the current file. A pause freezes the last complete
/// run for the button. A seek or a resumed decoder starts a new run. This
/// clock is never uploaded as coverage, including when history is off.
struct StoryExchangeClock {
    private var start: UInt64?
    private var last: StoryEvidence.Point?
    private var interrupted = false
    private(set) var activePosition: UInt64?

    mutating func observe(_ observation: NativeMediaSession.Observation?) {
        activePosition = nil
        guard let value = observation, value.playing, (0.5...2).contains(value.rate),
              value.durationUS.map({ value.positionUS <= $0 }) ?? true else {
            interrupted = true
            return
        }
        sample(.init(positionUS: value.positionUS, clockUS: value.observedAtContinuousUS, rate: value.rate))
        if value.durationUS.map({ value.positionUS < $0 }) ?? true { activePosition = position }
    }

    mutating func sample(_ point: StoryEvidence.Point) {
        let previous = last
        if let previous, !interrupted, point.positionUS == previous.positionUS, point.rate == previous.rate,
           point.clockUS >= previous.clockUS, point.clockUS - previous.clockUS < 500_000 { return }
        if interrupted || previous.map({ point.follows($0) }) != true {
            start = point.positionUS / 1_000 + (point.positionUS.isMultiple(of: 1_000) ? 0 : 1)
        }
        interrupted = false
        last = point
    }

    var position: UInt64? { last.map { $0.positionUS / 1_000 } }
    var ready: Bool { position.flatMap { window(at: $0) } != nil }

    func window(at held: UInt64) -> Range<UInt64>? {
        // Pausing can publish one final, stationary sample. Never extend
        // the end of the window beyond the last moving sample.
        guard let start, let position, held >= position, held - position <= 750,
              position >= start + 1_000 else { return nil }
        return max(start, position - min(position, 30_000))..<position
    }
}

/// Two actual decoder positions bound each interval. Never infer the prefix
/// of a resumed item or count the destination of a seek as time played.
struct StoryEvidence {
    struct Point {
        let positionUS: UInt64
        let clockUS: UInt64
        let rate: Double

        func follows(_ previous: Self) -> Bool {
            guard clockUS > previous.clockUS, clockUS - previous.clockUS <= 2_000_000,
                  rate == previous.rate, positionUS > previous.positionUS else { return false }
            return Double(positionUS - previous.positionUS) <= Double(clockUS - previous.clockUS) * rate + 125_000
        }
    }

    private var first: Point?
    private var previous: Point?

    mutating func observe(_ value: NativeMediaSession.Observation?) -> StorySpan? {
        guard let value, value.playing, (0.5...2).contains(value.rate),
              value.durationUS.map({ value.positionUS <= $0 }) ?? true else { return interrupt() }
        return sample(Point(positionUS: value.positionUS, clockUS: value.observedAtContinuousUS, rate: value.rate))
    }

    mutating func sample(_ next: Point) -> StorySpan? {
        // Local playback polls at 10 Hz and may repeat a decoder timestamp
        // while the next picture is pending. Keep the original clock for the
        // speed check. A duplicate can never lengthen the played interval.
        if let previous, next.positionUS == previous.positionUS, next.rate == previous.rate,
           next.clockUS >= previous.clockUS {
            return next.clockUS - previous.clockUS < 500_000 ? nil : interrupt()
        }
        defer { previous = next }
        guard let previous, let first, next.follows(previous) else {
            let completed = interrupt()
            self.first = next
            return completed
        }
        if next.positionUS - first.positionUS >= 15_000_000 || next.clockUS - first.clockUS >= 15_000_000 {
            // Partition a continuous run at one shared millisecond. Rounding
            // both ends inward at every flush would create invented gaps.
            self.first = Point(positionUS: next.positionUS / 1_000 * 1_000, clockUS: next.clockUS, rate: next.rate)
            return span(from: first, to: next)
        }
        return nil
    }

    mutating func interrupt() -> StorySpan? {
        defer { first = nil; previous = nil }
        guard let first, let previous else { return nil }
        return span(from: first, to: previous)
    }

    private func span(from first: Point, to last: Point) -> StorySpan? {
        let start = first.positionUS / 1000 + (first.positionUS % 1000 == 0 ? 0 : 1)
        let end = last.positionUS / 1000
        guard end > start, (100...120_000).contains(end - start) else { return nil }
        return StorySpan(start_ms: start, end_ms: end)
    }
}

/// The in-flight request and one bounded batch are the only pending work.
/// An offline gap cannot create a new interval when the server comes back.
@MainActor
final class StoryReports {
    private let connection: StoryConnection
    private let source: StorySource
    private let withdrawn: @MainActor (StoryReports) -> Void
    private var task: Task<Void, Never>?
    private var pending = [StorySpan]()
    // A transport error must not turn into “you haven't watched this”.
    private(set) var failed = false

    init(connection: StoryConnection, source: StorySource, withdrawn: @escaping @MainActor (StoryReports) -> Void) {
        self.connection = connection
        self.source = source
        self.withdrawn = withdrawn
    }

    func enqueue(_ span: StorySpan?) {
        guard let span else { return }
        if pending.count == 32 { pending.removeFirst() }
        pending.append(span)
        guard task == nil else { return }
        task = Task { @MainActor in
            while !pending.isEmpty {
                let batch = pending
                pending.removeAll()
                do {
                    try await connection.report(batch, source: source)
                    failed = false
                } catch {
                    failed = true
                    let denied: Bool
                    switch error {
                    case NativeRequestError.stale, NativeRequestError.notReady: denied = true
                    case NativeRequestError.http(let status): denied = [401, 403, 404, 409, 410, 422].contains(status)
                    default: denied = false
                    }
                    if denied {
                        pending.removeAll()
                        withdrawn(self)
                        break
                    }
                }
            }
            task = nil
        }
    }

    func drain() async {
        await task?.value
    }
}
