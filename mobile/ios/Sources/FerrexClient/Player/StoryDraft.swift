import Foundation

/// A short-lived reference to the personal replay. No dialogue or media
/// is retained, and copying its scenes still requires server approval.
struct StoryLastReplay: Equatable {
    let id: UUID
    let durationMS: UInt64
    let clips: Int
    let expires: ContinuousClock.Instant
    private let source: StorySource

    init(_ reel: StoryReel, source: StorySource, at now: ContinuousClock.Instant = .now) {
        id = reel.id
        durationMS = reel.duration_ms
        clips = Int(reel.clips)
        expires = now.advanced(by: .seconds(600))
        self.source = source
    }

    func usable(for current: StorySource?, at now: ContinuousClock.Instant = .now) -> Bool {
        now < expires && source.enabled && source.can_manage == true && source == current
    }
}

/// Kept only while this playback attempt and its exact source revision live.
struct StoryDraft {
    var name = ""
    var scenes = [StoryManifest.Scene]()
    var marking: UInt64?
    // Source zero is always the video under the panel. Other bindings are
    // allocated in first-use order and survive only with their scenes.
    private(set) var additional = [StoryBinding]()
    var includesCurrentFile: Bool { scenes.contains { $0.source == 0 } }

    init(name: String = "") { self.name = name }

    var title: String? {
        let value = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (1...120).contains(value.utf8.count),
              !value.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains) else { return nil }
        return value
    }

    mutating func append(endingAt end: UInt64) -> Bool {
        let start = marking ?? (end > 12_000 ? end - 12_000 : 0)
        guard end > start, end - start >= 500, end <= 604_800_000, scenes.count < 512 else { return false }
        scenes.append(.init(source: 0, start_ms: start, end_ms: end))
        marking = nil
        return true
    }

    /// Add all referenced scenes or none. Repeated scenes keep their order.
    /// A conflicting revision must never silently switch an earlier binding.
    mutating func append(_ cut: StoryLocalCut, to source: StorySource, durationMS: UInt64) -> Bool {
        let list = cut.instructions
        guard marking == nil, source.enabled, source.can_manage == true,
              let order = list.order, !order.isEmpty, order.count + scenes.count <= 512,
              (1...512).contains(list.scenes.count), (list.links ?? []).isEmpty,
              (1...64).contains(cut.sources.count), cut.sources.allSatisfy(\.valid),
              Set(cut.sources.map(\.file_id)).count == cut.sources.count else { return false }
        var bindings = [StoryBinding(file_id: source.file_id, revision: source.revision)] + additional
        var copied = [StoryManifest.Scene]()
        var duration: UInt64 = 0
        for index in order {
            guard list.scenes.indices.contains(Int(index)) else { return false }
            let scene = list.scenes[Int(index)]
            guard scene.end_ms > scene.start_ms, scene.end_ms - scene.start_ms >= 500,
                  scene.end_ms <= 604_800_000, cut.sources.indices.contains(Int(scene.source)) else { return false }
            let source = cut.sources[Int(scene.source)]
            let destination: Int
            if let previous = bindings.firstIndex(where: { $0.file_id == source.file_id }) {
                guard bindings[previous] == source else { return false }
                destination = previous
            } else {
                guard bindings.count < 64 else { return false }
                destination = bindings.count
                bindings.append(source)
            }
            copied.append(.init(source: UInt16(destination), start_ms: scene.start_ms, end_ms: scene.end_ms))
            duration += scene.end_ms - scene.start_ms
        }
        guard duration == durationMS, duration <= 43_200_000 else { return false }
        additional = Array(bindings.dropFirst())
        scenes.append(contentsOf: copied)
        return true
    }

    mutating func undo() {
        _ = scenes.popLast()
        additional = Array(additional.prefix(Int(scenes.map(\.source).max() ?? 0)))
    }

    func instructions(callback: Bool) -> StoryManifest.Instructions? {
        guard includesCurrentFile, scenes.count <= 512, marking == nil else { return nil }
        let order = scenes.indices.map { UInt16($0) }
        if !callback {
            guard scenes.reduce(0, { $0 + ($1.end_ms - $1.start_ms) }) <= 43_200_000 else { return nil }
            return .init(scenes: scenes, order: order, links: [])
        }
        let earlier = scenes.dropLast()
        guard let trigger = scenes.last, trigger.source == 0, let index = order.last, (1...12).contains(earlier.count),
              earlier.allSatisfy({ $0.source != 0 || $0.end_ms <= trigger.start_ms }),
              earlier.reduce(0, { $0 + ($1.end_ms - $1.start_ms) }) <= 90_000 else { return nil }
        return .init(scenes: scenes, order: [], links: [
            .init(trigger: index, requires: [], replay: Array(order.dropLast())),
        ])
    }
}
