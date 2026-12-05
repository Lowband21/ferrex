import Foundation
import FerrexPresentationCore
@testable import FerrexClient

extension BrowseFixture {
    static let continueRow = HomeFeedRow(
        key: "continue_watching", kind: .continueWatching, title: "Continue Watching", position: 0, state: .ready,
        items: [
            HomeFeedItem(id: "cw-1", media: BrowseMediaRef(kind: .series, media: id(31), library: shows.id),
                         title: "The Wire", subtitle: "S1 · E3",
                         backdrop: BrowseImageKey(iid: "backdrop-31", category: .backdrop),
                         watch: HomeWatch(state: .inProgress, progress: 0.42, positionSeconds: 3723, durationSeconds: 8000),
                         playback: HomePlayback(target: BrowseMediaRef(kind: .episode, media: id(32), series: id(31),
                                                                       library: shows.id), hint: .resume)),
            HomeFeedItem(id: "cw-2", media: BrowseMediaRef(kind: .movie, media: id(33), library: nil), title: "Heat",
                         watch: HomeWatch(state: .inProgress, progress: 0.1, positionSeconds: 600),
                         playback: HomePlayback(target: BrowseMediaRef(kind: .movie, media: id(33), library: nil),
                                                hint: .resume)),
        ])

    static let pickedRow = HomeFeedRow(
        key: "collection_abc", kind: .collection, title: "Because you watched Heat", position: 5, pinned: true,
        state: .ready,
        items: [
            HomeFeedItem(id: "alien", media: BrowseMediaRef(kind: .movie, media: id(34), library: movies.id), title: "Alien",
                         subtitle: "1979", poster: BrowseImageKey(iid: "poster-34", category: .poster),
                         playback: HomePlayback(target: BrowseMediaRef(kind: .movie, media: id(34), library: movies.id),
                                                hint: .play)),
            HomeFeedItem(id: "zodiac", media: BrowseMediaRef(kind: .movie, media: id(35), library: movies.id),
                         title: "Zodiac", subtitle: "2007"),
        ],
        reason: "Picked for you", collection: id(77))

    static let homeSnapshot = HomeSnapshot(rows: [
        continueRow,
        HomeFeedRow(key: "channels", kind: .channels, title: "Channels", position: 1, state: .ready),
        HomeFeedRow(key: "collection_hidden", kind: .collection, title: "Hidden", position: 1, hidden: true, state: .ready),
        HomeFeedRow(key: "collection_folded", kind: .collection, title: "Folded", position: 1, state: .hidden),
        HomeFeedRow(key: "collection_empty", kind: .collection, title: "Empty", position: 3, state: .empty,
                    collection: id(78)),
        HomeFeedRow(key: "collection_down", kind: .collection, title: "Down", position: 2, state: .unavailable,
                    unavailableReason: "Collection rules changed"),
        pickedRow,
    ])
}

/// A scripted `HomeFeed`; the outcome is read when the answer is returned.
@MainActor
final class BrowseFixtureHome: HomeFeed {
    var outcome = HomeFeedOutcome.ready(BrowseFixture.homeSnapshot)
    var holdNext = false
    private(set) var reads = 0
    private var held: [CheckedContinuation<Void, Never>] = []

    var heldCount: Int { held.count }

    func home() async -> HomeFeedOutcome {
        reads += 1
        if holdNext {
            holdNext = false
            await withCheckedContinuation { continuation in held.append(continuation) }
        }
        return outcome
    }

    func releaseHeld() {
        let pending = held
        held = []
        for continuation in pending { continuation.resume() }
    }
}

/// A player owner that records what Browse asked it to play.
@MainActor
final class BrowseFixturePlayer: BrowsePlaybackLauncher {
    private(set) var requests: [BrowsePlayRequest] = []

    func play(_ request: BrowsePlayRequest, caller: CallerToken) async {
        requests.append(request)
    }
}
