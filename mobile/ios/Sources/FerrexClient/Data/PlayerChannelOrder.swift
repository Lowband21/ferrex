import Foundation
import FerrexConnectFfi
import FerrexFoundation

/// Numbered slots remain distinct when a film repeats or access is revoked.
/// This copy is for the player sheet only. It has no file or execution ticket.
struct PlayerChannelOrder {
    let cursor: Int
    let replaying: Bool
    let entries: [ChannelRow]
    let forecast: [ChannelRow]
    let deadline: ContinuousClock.Instant?
    let hasMore: Bool
    let hasPreview: Bool

    var current: ChannelRow { entries[cursor] }
    var earlier: [ChannelRow] { Array(entries.prefix(cursor)) }
    var upcoming: [ChannelRow] { Array(entries.dropFirst(cursor + 1)) }

    func preview(at now: ContinuousClock.Instant) -> [ChannelRow] {
        guard let deadline, now < deadline else { return [] }
        return forecast
    }

    init(order: ChannelPlaybackLineup, rows: [ChannelRow], deadline: ContinuousClock.Instant?,
         includeForecast: Bool = true) throws {
        let index = Int(order.cursor)
        let preview = includeForecast ? (order.forecast?.programme ?? []) : []
        let visible = order.entries.compactMap { $0 }
        guard order.entries.indices.contains(index), order.entries[index] != nil,
              rows.map(\.id) == (visible + preview).map(\.key) else { throw ChannelDeliveryError.changed }
        var authorized = rows.makeIterator()
        self.cursor = index
        self.replaying = order.replaying
        self.entries = order.entries.enumerated().map { slot, source in
            if source != nil, let row = authorized.next() { return row }
            return ChannelRow(id: "withheld-\(slot)", title: nil, route: nil, resumeMS: nil, durationMS: nil, locked: false)
        }
        self.forecast = Array(rows.suffix(preview.count))
        self.deadline = order.forecast?.stale == false ? deadline : nil
        self.hasMore = order.forecast?.more == true
        self.hasPreview = order.forecast?.programme.isEmpty == false
    }
}

extension LiveFeatureData {
    func playerOrder(_ order: ChannelPlaybackLineup, in session: FeatureSession,
                     deadline: ContinuousClock.Instant?) async throws -> PlayerChannelOrder {
        let fresh = order.forecast?.stale == false && (deadline.map { .now < $0 } ?? false)
        let items = order.entries.compactMap { $0 } + (fresh ? (order.forecast?.programme ?? []) : [])
        let rows = try await channelRows(items, in: session)
        _ = try current(session)
        return try PlayerChannelOrder(order: order, rows: rows, deadline: deadline, includeForecast: fresh)
    }
}
