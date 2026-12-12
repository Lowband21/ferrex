import Foundation
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi

// What the host knows about a page's watch state.
//
// A `DetailWatchSource` supplies progress, watch history and the reviewed
// target for durable actions. Rust uses these facts to project Resume,
// watched state, the next episode and action labels.

/// One item's saved progress, in host seconds.
struct DetailProgress: Hashable, Sendable {
    var positionSeconds: Double
    var durationSeconds: Double
    /// Recorded as watched.
    var completed: Bool = false
    /// A watched/unwatched write is in flight.
    var pendingMutation: Bool = false
    /// The server holds this progress, so Clear progress can remove it.
    var serverState: Bool = true

    /// The row in the shared unit; Rust rounds the seconds.
    var row: ProgressRow {
        progressRowFromSeconds(positionSeconds: positionSeconds, durationSeconds: durationSeconds,
                               completed: completed, pendingMutation: pendingMutation)
    }

    var fact: ProgressFact { .recorded(row: row) }
}

/// Watched and in-progress counts for a series or one season.
struct DetailWatchCounts: Hashable, Sendable {
    var watched: UInt32
    var total: UInt32
    var inProgress: UInt32 = 0
    /// The server counts every episode as watched.
    var completed: Bool = false
}

/// The server's next-up episode for a series.
struct DetailNextUp: Hashable, Sendable {
    var episode: MediaKey
    var seasonNumber: UInt32
    var episodeNumber: UInt32
    /// The server says it resumes (an open viewing).
    var resumes: Bool = false
}

/// A series' aggregate watch state.
struct DetailSeriesWatch: Hashable, Sendable {
    var counts: DetailWatchCounts
    /// By season number.
    var seasons: [UInt32: DetailWatchCounts] = [:]
    /// The server's per-episode states, by canonical episode key.
    var episodes: [MediaKey: EpisodeWatch] = [:]
    var nextUp: DetailNextUp? = nil
}

/// Whether the watch read has finished.
enum DetailWatchAvailability: Hashable, Sendable {
    case loading
    case ready
    /// The read failed; the host's explanation, when it has one.
    case unavailable(message: String?)
}

/// A review is tied to the uninterrupted catalog in which the page obtained it.
struct DetailWatchReview: Hashable, Sendable {
    let target: NativeWatchTarget
    let interval: UUID
}

/// Everything the host knows about one page's watch state.
struct DetailWatchSnapshot: Hashable, Sendable {
    var availability: DetailWatchAvailability = .loading
    /// Saved progress, by canonical media key. A ready snapshot without a row
    /// for an item means it has none.
    var progress: [MediaKey: DetailProgress] = [:]
    var series: DetailSeriesWatch? = nil
    /// The live user's reviewed global revision and ordinary progress.
    var reviewed: DetailWatchReview? = nil
    var writeNotice: String? = nil
    /// A watch write is in flight.
    var pending: Bool = false
    /// The last write failed and can be retried.
    var failedWrite: Bool = false
    /// The last write can be undone.
    var undo: Bool = false
    /// The server accepts Mark watched and Mark unwatched for an item.
    var manual: Bool = true
    /// The host can clear saved progress.
    var clear: Bool = true
    /// The server accepts series and season (bulk) watch writes.
    var bulk: Bool = false
}
