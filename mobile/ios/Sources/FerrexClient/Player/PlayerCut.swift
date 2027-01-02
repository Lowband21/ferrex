import FerrexFoundation
import FerrexPresentationCore
import Foundation
import Observation
import UIKit

/// A few seconds once more, as the player shows them. The live one is `NativeExcerpt`.
@MainActor
protocol CutExcerpt: AnyObject, Observable, Sendable {
    var phase: NativeExcerpt.Phase { get }
    var elapsedMS: UInt64 { get }
    var lengthMS: UInt64 { get }
    var pictured: Bool { get }
    func pause()
    func resume()
    func stop()
}

extension CutExcerpt {
    func toggle() { if phase == .paused { resume() } else { pause() } }
}

extension NativeExcerpt: CutExcerpt {}

/// Where an episode stands in its series. Of one that nobody has seen yet, that is all this player says.
struct CutEpisode: Equatable, Sendable {
    let season: UInt32
    let number: UInt32

    var short: String { season == 0 ? "Special \(number)" : "S\(season) E\(number)" }

    /// In a sentence, beside `other`.
    func name(beside other: CutEpisode?) -> String {
        if season == 0 { return "special \(number)" }
        return other.map { $0.season == season } ?? true ? "episode \(number)" : short
    }

    /// In place of a picture, after `other`: the season only if it is a new one.
    func card(after other: CutEpisode?) -> [String] {
        if season == 0 { return ["Special \(number)"] }
        return other.map { $0.season == season } ?? true ? ["Episode \(number)"] : ["Season \(season)", "Episode \(number)"]
    }
}

/// The pause between what has played and what comes, also after that has begun.
///
/// It belongs to ordinary playback that only this phone controls. It never decides what plays: the next episode is the
/// player's own next episode, started the same way, and what is held is the player's own item, paused. An excerpt has a
/// player of its own (`NativeExcerpt`), which writes nothing.
@MainActor
@Observable
final class PlayerCut {
    struct Pace {
        /// How long it stays dark after the last credit, before the two pictures and before the words after a film.
        var episode = Duration.seconds(1)
        var film = Duration.milliseconds(2_600)
        /// How long the next episode may take to open before anything says so.
        var patience = Duration.seconds(1)
        var offer = Duration.milliseconds(4_500)
        /// How long the player may wait for its session to load an item again. It tries for 15 seconds itself.
        var reload = Duration.seconds(18)
        /// How long a page that nobody touches stays before it goes dark again.
        var page = Duration.seconds(14)
        var rest = Duration.milliseconds(8_500)
        var look = Duration.seconds(1)
    }

    enum Stage: Equatable {
        /// The last credit has gone.
        case dark
        /// The next episode opens by itself, still in the dark.
        case opening
        /// It takes a while, or the viewer asked for it.
        case waiting
        /// Both pictures and a choice.
        case between
        /// Nothing follows.
        case rest
        /// One of its pictures, for who asks.
        case print
        /// What follows is not known. That is not the end of a series.
        case unknown(checking: Bool)
    }

    /// What has played to its end.
    struct Ending {
        /// Only for the last episode of an order that is known.
        enum Standing { case caughtUp, finale }
        let request: DetailPlayRequest
        let film: NativePlayedFilm?
        let moments: [WatchedMoment]
        var episode: CutEpisode?
        var series = ""
        var standing: Standing?
    }

    /// What comes after it.
    struct Onward {
        enum Place: Equatable {
            case beginning
            /// Loaded, and paused there.
            case held(positionMS: UInt64)
            /// The player had to let go of it there.
            case left(positionMS: UInt64)
        }
        let queue: PlayerEpisodeQueue
        let index: Int
        let episode: CutEpisode
        var place = Place.beginning
        /// The picture it stopped at, for when the item itself is gone.
        var still: UIImage?
        /// Whether anything can be made out in that picture. Nil until somebody has looked.
        var legible: Bool?
        /// The shape of that picture.
        var aspect: Double?
        /// Names the pause that the picture belongs to. What is read for another one comes too late.
        var pause: UUID?

        var positionMS: UInt64? {
            switch place {
            case .beginning: nil
            case .held(let position), .left(let position): position
            }
        }
    }

    private(set) var stage: Stage?
    private(set) var ending: Ending?
    private(set) var onward: Onward?
    private(set) var selection = 0
    /// The side that the viewer turned to last.
    private(set) var turnedBack = false
    private(set) var excerpt: (any CutExcerpt)?
    private(set) var notice: String?
    /// Why the next episode did not open.
    private(set) var trouble: String?
    /// The way back shows by itself, for a moment.
    private(set) var offering = false
    /// The episode after which autoplay stops, once. It stays while that one goes on, also after an error.
    private var stopMedia: MediaKey?
    var stopsHere: Bool { stopMedia != nil && stopMedia == player?.media }

    var pace = Pace()
    /// Another app, or the lock screen, is in front.
    var hidden = false {
        didSet {
            guard oldValue != hidden else { return }
            if hidden {
                // Nobody would see how it begins, and coming back is no choice.
                seenThrough = false
                if opensByItself { stay() }
            }
            follow()
        }
    }

    @ObservationIgnored weak var player: PlayerController?
    @ObservationIgnored private(set) var watch: MomentWatch?
    @ObservationIgnored private var plays = false
    @ObservationIgnored private var opensByItself = false
    @ObservationIgnored private var reachedEnd = true
    /// The viewer has been there since the last credit.
    @ObservationIgnored private var seenThrough = true
    @ObservationIgnored private var afterDark: Stage?
    @ObservationIgnored private var darkSince = ContinuousClock.now
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var lookup: Task<Void, Never>?
    @ObservationIgnored private var pictures: [UInt64: UIImage] = [:]

    // MARK: What there is

    var moments: [WatchedMoment] { ending?.moments ?? [] }
    var moment: WatchedMoment? { moments.indices.contains(selection) ? moments[selection] : nil }
    var earlier: WatchedMoment? { moments.indices.contains(selection - 1) ? moments[selection - 1] : nil }
    var showsEnding: Bool { selection == moments.count - 1 }
    var canReplay: Bool { ending?.film != nil && moment != nil }

    /// The episode after `ending` plays, and that one is a step away.
    var canGoBack: Bool { stage == nil && ending != nil && onward != nil && player?.holdsItem == true }
    /// The page has a place for a picture of the next episode.
    var showsBoth: Bool { (stage == .between || stage == .waiting) && moment != nil }
    /// That picture is the one it stopped at, on its own surface.
    var showsHeld: Bool {
        guard stage == .between, showsBoth, case .held = onward?.place, onward?.legible != false else { return false }
        return player?.holdsItem == true
    }

    /// Autoplay would go on from here, unless the viewer says otherwise.
    var canStopHere: Bool {
        guard stage == nil, let player, player.solo, case .known(let queue) = player.order else { return false }
        return player.autoplays && queue.next != nil && !queue.stopsHere
    }

    func picture(of moment: WatchedMoment) -> UIImage? {
        if let known = pictures[moment.id] { return known }
        let picture = UIImage(data: moment.picture)
        pictures[moment.id] = picture
        return picture
    }

    // MARK: While a film plays

    /// The player's item changed, or whether it plays. Nil: nothing here is worth remembering.
    func follow(_ file: UUID?, plays: Bool) {
        self.plays = plays
        if let file, let owner = player?.owner {
            if watch?.file != file {
                watch?.pause()
                watch = MomentWatch(file: file, owner: owner, interval: pace.look)
            }
            if !owner.watchesPictures { owner.watchesPictures = true }
        } else {
            stopWatching()
        }
        follow()
    }

    /// The player lets go of its item. What was seen of it stays, for when the same one is tried again.
    func rests() {
        plays = false
        follow()
    }

    private func follow() {
        if plays, !hidden { watch?.play() } else { watch?.pause() }
    }

    private func stopWatching() {
        watch?.pause()
        watch = nil
        if player?.owner.watchesPictures == true { player?.owner.watchesPictures = false }
    }

    static let stopLabel = "Stop after this episode"
    func toggleStop() { stopMedia = stopsHere ? nil : player?.media }

    /// Another episode does not inherit it.
    func stops(only media: MediaKey) { if stopMedia != media { stopMedia = nil } }

    // MARK: The end

    /// Before the player lets go of what has ended, and with it of all that is known about it.
    func collect(_ request: DetailPlayRequest?, order: PlayerEpisodeOrder, film: NativePlayedFilm?) {
        watch?.finish()
        let moments = watch?.moments ?? []
        reachedEnd = watch?.reachedEnd ?? true
        stopWatching()
        clear()
        guard let request else { return }
        ending = Ending(request: request, film: film, moments: moments)
        seenThrough = !hidden
        selection = max(0, moments.count - 1)
        // Six pictures take a moment to decode, and it is dark for longer than that.
        Task { @MainActor [weak self] in
            for moment in moments {
                let picture = await UIImage(data: moment.picture)?.byPreparingForDisplay()
                guard let self, self.moments.contains(where: { $0.id == moment.id }) else { return }
                self.pictures[moment.id] = picture
            }
        }
    }

    /// Goes on from there. False when there is nothing to go on from.
    func begin(_ order: PlayerEpisodeOrder) -> Bool {
        guard let ending else { return false }
        if ending.request.subject.kind == .movie { darken(for: pace.film, before: .rest) }
        else { proceed(order, byItself: true) }
        return true
    }

    private func proceed(_ order: PlayerEpisodeOrder, byItself: Bool) {
        switch order {
        case .known(let queue): proceed(in: queue, byItself: byItself)
        case .apart(let episode, let series):
            ending?.episode = episode
            ending?.series = series
            darken(for: pace.film, before: .rest)
        case .pending, .unknown: lookUp(byItself: byItself)
        }
    }

    private func proceed(in queue: PlayerEpisodeQueue, byItself: Bool) {
        let last = queue.entries[queue.index]
        ending?.episode = CutEpisode(season: last.season, number: last.episode)
        ending?.series = queue.series
        let stopped = stopMedia != nil && stopMedia == ending?.request.subject.media
        stopMedia = nil
        guard let index = queue.nextIndex else {
            ending?.standing = queue.endsSeries ? .finale : .caughtUp
            return darken(for: pace.film, before: .rest)
        }
        let next = queue.entries[index]
        onward = Onward(queue: queue, index: index, episode: CutEpisode(season: next.season, number: next.episode))
        let goesOn = byItself && player?.autoplays == true && player?.solo == true && !stopped && seenThrough && !hidden
            && reachedEnd && !queue.stopsHere
        if goesOn { open(.fromBeginning, byItself: true) } else { darken(for: pace.episode, before: .between) }
    }

    /// `time` counts from the last credit, however often it becomes clearer what comes after it. A page that is there
    /// already does not go dark again.
    private func darken(for time: Duration, before next: Stage) {
        if stage == nil { darkSince = .now }
        guard stage == nil || stage == .dark else { return stage = next }
        stage = .dark
        afterDark = next
        after(max(.zero, time - darkSince.duration(to: .now))) { $0.leaveDark() }
    }

    private func leaveDark() {
        guard stage == .dark, let next = afterDark else { return }
        afterDark = nil
        stage = next
    }

    /// A tap on the dark.
    func wake() {
        switch stage {
        case .dark:
            timer?.cancel()
            leaveDark()
        case .opening: stay()
        default: break
        }
    }

    // MARK: What follows

    /// The library is read again. After the viewer asked for that, the answer waits for them.
    func retry() {
        guard stage == .unknown(checking: false) else { return }
        lookUp(byItself: false)
    }

    /// The server is back. For as long as a player waits for its server, what comes next is looked up again by itself.
    func restored() {
        guard let player, stage == .unknown(checking: false),
              darkSince.duration(to: .now) < player.patience.limit else { return }
        lookUp(byItself: true)
    }

    private func lookUp(byItself: Bool) {
        guard let player, let subject = ending?.request.subject else { return }
        if byItself { darken(for: pace.episode, before: .unknown(checking: true)) }
        else { stage = .unknown(checking: true) }
        lookup?.cancel()
        lookup = Task { @MainActor [weak self, weak player] in
            let order = await player?.lookUp(subject) ?? .unknown
            guard !Task.isCancelled, let self, self.stage == .dark || self.stage == .unknown(checking: true) else { return }
            if case .unknown = order { self.darken(for: self.pace.episode, before: .unknown(checking: false)) }
            else { self.proceed(order, byItself: byItself) }
        }
    }

    private func open(_ start: StartRequest, byItself: Bool, from source: String? = nil) {
        guard let player, let onward, let ending else { return }
        endExcerpt()
        notice = nil
        trouble = nil
        // A room is asked first, as by Play on any other page.
        guard player.solo else {
            return player.play(onward.queue.entries[onward.index].request(start, caller: ending.request.caller))
        }
        opens(byItself: byItself)
        player.openNext(onward.index, in: onward.queue, start: start, caller: ending.request.caller, from: source)
    }

    /// What opens by itself leaves it dark for a while. Who asked, or sees a page already, sees that something happens.
    private func opens(byItself: Bool) {
        opensByItself = byItself
        guard byItself, stage == nil || stage == .dark else { return stage = .waiting }
        stage = .opening
        after(pace.patience) { if $0.stage == .opening { $0.stage = .waiting } }
    }

    /// What was opened plays, or waits for the viewer because the sound did not start.
    func opened() {
        guard stage == .opening || stage == .waiting else { return }
        timer?.cancel()
        stage = nil
        onward?.place = .beginning
        guard opensByItself else { return }
        opensByItself = false
        offering = true
        after(pace.offer) { $0.offering = false }
    }

    /// Nothing opens by itself any more, and what was on its way does not come.
    func stay() {
        if comesBack() { player?.letGo() }
    }

    /// What was opened did not start. The ending is still there, and so is another try. False if this page did not
    /// open it, or it has played already.
    func failed(_ message: String) -> Bool {
        guard comesBack() else { return false }
        trouble = message
        return true
    }

    private func comesBack() -> Bool {
        guard stage == .opening || stage == .waiting else { return false }
        timer?.cancel()
        opensByItself = false
        if case .held(let position) = onward?.place { onward?.place = .left(positionMS: position) }
        stage = .between
        return true
    }

    // MARK: The way back

    /// Back to the ending. The episode after it waits where it is.
    func back() {
        guard canGoBack, let player else { return }
        timer?.cancel()
        offering = false
        notice = nil
        turnedBack = false
        selection = max(0, moments.count - 1)
        let frame = player.owner.displayedFrame()
        let position = frame?.positionMS ?? player.owner.placeMS ?? 0
        player.owner.pause()
        trouble = nil
        let pause = UUID()
        onward?.pause = pause
        onward?.place = .held(positionMS: position)
        onward?.still = nil
        // Half a screen of black looks broken. Its number stands in for a picture that nobody has or can make out.
        onward?.legible = frame == nil ? false : nil
        onward?.aspect = frame?.aspect
        stage = .between
        guard let frame else { return }
        Task { @MainActor [weak self] in
            let seen = await MomentWatch.read(frame, after: nil, picture: false)
            let still = await Task.detached(priority: .utility) { frame.picture(width: 960).flatMap(UIImage.init(data:)) }.value
            guard let self, self.onward?.pause == pause else { return }
            self.onward?.legible = seen.look.map { !$0.dark } ?? false
            self.onward?.still = still
        }
    }

    /// Plays the next episode, or goes on with it from the same picture.
    func goOn() {
        guard stage == .between, let player, let onward else { return }
        turnedBack = false
        trouble = nil
        self.onward?.pause = nil
        switch onward.place {
        case .beginning: open(.fromBeginning, byItself: false)
        case .left(let position): open(.at(seconds: Double(position) / 1_000), byItself: false)
        case .held:
            endExcerpt()
            notice = nil
            if player.holdsItem {
                stage = nil
            } else {
                // The item was withdrawn for a moment. The player loads it again at its place, once it may.
                opens(byItself: false)
                after(pace.reload) { $0.player?.gaveUpWaiting() }
            }
            player.owner.resume()
        }
    }

    /// The next episode did not open, and the viewer agrees to another source for it.
    func agree(to source: String) {
        guard stage == .between, trouble != nil, let onward else { return }
        turnedBack = false
        let start = onward.positionMS.map { StartRequest.at(seconds: Double($0) / 1_000) }
        open(start ?? .fromBeginning, byItself: false, from: source)
    }

    /// The held episode plays, whoever asked for that: a headset, the lock screen or this page.
    func resumed() {
        guard case .held = onward?.place, stage != nil else { return }
        endExcerpt()
        timer?.cancel()
        onward?.pause = nil
        stage = nil
    }

    /// The player lost the item that waited here. Its place stays.
    func released() -> Bool {
        guard stage == .between, case .held(let position) = onward?.place else { return false }
        onward?.pause = nil
        onward?.place = .left(positionMS: position)
        return true
    }

    // MARK: Looking back

    func lookBack() {
        guard stage == .rest, !moments.isEmpty else { return }
        selection = moments.count - 1
        stage = .print
    }

    func step(_ by: Int) {
        guard excerpt == nil, moments.indices.contains(selection + by) else { return }
        stay()
        notice = nil
        turnedBack = true
        selection += by
    }

    func replay() {
        guard excerpt == nil, let player, let film = ending?.film, let moment else { return }
        stay()
        guard stage == .between || stage == .print else { return }
        notice = nil
        turnedBack = true
        do {
            let next = try player.owner.openExcerpt(of: film, fromMS: moment.positionMS, lengthMS: moment.lengthMS)
            excerpt = next
            observe(next)
        } catch { notice = Self.unavailable }
    }

    static let unavailable = "This moment can’t be played right now."

    func endExcerpt() {
        let ending = excerpt
        excerpt = nil
        ending?.stop()
    }

    private func observe(_ current: any CutExcerpt) {
        withObservationTracking { _ = current.phase } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                guard let self, self.excerpt === current else { return }
                switch current.phase {
                case .ended: self.excerpt = nil
                case .failed:
                    self.excerpt = nil
                    self.notice = Self.unavailable
                case .opening, .playing, .paused: self.observe(current)
                }
            }
        }
    }

    func playAgain() {
        guard stage == .rest || stage == .print, let request = ending?.request else { return }
        player?.playAgain(request)
    }

    // MARK: Leaving

    /// Something else plays, or could not. What came before it is forgotten.
    func forget() { clear() }

    /// The player is closed.
    func close() {
        forget()
        stopMedia = nil
        stopWatching()
    }

    private func clear() {
        timer?.cancel()
        timer = nil
        lookup?.cancel()
        lookup = nil
        endExcerpt()
        stage = nil
        afterDark = nil
        ending = nil
        onward = nil
        notice = nil
        trouble = nil
        offering = false
        opensByItself = false
        turnedBack = false
        selection = 0
        pictures = [:]
    }

    private func after(_ time: Duration, _ act: @escaping @MainActor (PlayerCut) -> Void) {
        timer?.cancel()
        timer = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: time) } catch { return }
            if let self { act(self) }
        }
    }
}
