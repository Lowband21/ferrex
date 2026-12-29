import Foundation

/// The server checks the provenance of every PIN session and applies
/// pin_session_policy.rs. Mirror its viewing routes before attaching a bearer.
/// A new feature or a different verb needs an explicit decision here.
enum NativeViewingPolicy {
    static func permits(_ request: NativeRequest) -> Bool {
        let path = request.path.hasPrefix("/") ? String(request.path.dropFirst()) : request.path
        guard path.hasPrefix("api/v1/") else { return false }
        let route = String(path.dropFirst("api/v1/".count))
        switch request.method {
        case .get: return matches(route, in: reads)
        case .post:
            guard matches(route, in: posts) else { return false }
            // A viewing session can use confirmed playback. Never send a
            // personal exception under a PIN bearer, even on a viewing route.
            if let body = request.body, ["story/context", "story/preview", "story/threads"].contains(route) {
                guard case .json(let data) = body,
                      let story = try? JSONDecoder().decode(StoryRequest.self, from: data),
                      story.include_earlier != true else { return false }
                switch route {
                case "story/context":
                    return story.mode == "callback" && story.query == nil && (story.offset ?? 0) == 0
                case "story/threads": return story.mode == "thread"
                default: return ["callback", "thread", "recap", "recent"].contains(story.mode)
                }
            }
            return true
        case .delete: return matches(route, in: deletes)
        case .put:
            guard route == "users/me/preferences", case .json(let bytes) = request.body,
                  let object = try? JSONDecoder().decode([String: String].self, from: bytes),
                  object.count == 1, let mode = object["subtitle_mode"] else { return false }
            return ["auto", "on", "off"].contains(mode)
        default: return false
        }
    }

    private struct StoryRequest: Decodable {
        let mode: String
        let include_earlier: Bool?
        let query: String?
        let offset: UInt32?
    }

    private static let reads = [
        "story/source/:id", "story/reels/:id",
        "users/me", "users/me/preferences", "users/me/permissions", "users/me/content-access",
        "users/me/look", "users/me/look/pictures/:token",
        "catalog/libraries", "catalog/:id/:id/artwork/:token/:number",
        "catalog/:id/:id/:id/:id/:id/:number/:number",
        "native-capabilities", "home", "libraries", "libraries/:id", "libraries/:id/media",
        "libraries/:id/discovery", "libraries/indices/capabilities", "libraries/:id/indices/sorted",
        "libraries/:id/movie-batches", "libraries/:id/movie-batches/:token",
        "libraries/:id/series-bundles", "libraries/:id/series-bundles/:token",
        "collections", "collections/:id", "collections/:id/items", "collections/authoring-capabilities",
        "collections/:id/authoring-members", "collections/:id/authoring", "shelves/placements",
        "watch/state", "watch/continue", "watch/series/:number", "watch/series/:number/season/:number",
        "watch/series/:number/next", "watch/series/:id", "media/:id/progress", "media/:id/is-completed",
        "images/iid/:token", "images/blob/:token", "images/events", "stream/:id/ticket",
    ]
    private static let watched = [
        "watch/movies/:id/watched", "watch/episodes/:id/watched", "watch/series/:number/watched",
    ]
    private static let posts = watched + [
        "story/context", "story/preview", "story/coverage", "story/together", "story/threads",
        "catalog/page", "catalog/changes", "catalog/children", "catalog/detail", "catalog/open", "catalog/position",
        "users/me/content-access/verify", "home/rows:read", "libraries/indices/all", "libraries/:id/indices/filter",
        "libraries/:id/movie-batches:sync", "libraries/:id/movie-batches:fetch",
        "libraries/:id/series-bundles:sync", "libraries/:id/series-bundles:fetch",
        "media/cards:resolve", "media/references:resolve", "media/query", "search", "discovery/connections", "images/manifest",
        "watch/progress", "media/:id/complete", "stream/:token/:id/progress", "stream/:id/playback",
        "auth/logout",
    ]
    private static let deletes = watched + ["watch/progress/:id", "stream/:id/playback/:id"]

    private static func matches(_ path: String, in routes: [String]) -> Bool {
        let parts = path.split(separator: "/", omittingEmptySubsequences: false)
        return routes.contains { route in
            let template = route.split(separator: "/")
            return template.count == parts.count && zip(template, parts).allSatisfy { key, part in
                guard !part.isEmpty else { return false }
                switch key {
                case ":id": return UUID(uuidString: String(part)) != nil
                case ":number": return part.utf8.allSatisfy { (48...57).contains($0) }
                case ":token":
                    return part.utf8.allSatisfy {
                        (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 45 || $0 == 95
                    }
                default: return key == part
                }
            }
        }
    }
}
