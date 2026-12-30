import Foundation
import FlatBuffers
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Library answers built with the generated builders of the shared schema
/// (mobile/shared/schemas), never decoded from captured bytes.
enum LibraryFixtures {
    static let server: ServerKey = "https://ferrex.example"

    /// A deterministic canonical UUID.
    static func id(_ number: Int) -> String {
        String(format: "00000000-0000-4000-8000-%012x", number)
    }

    static func uuid(_ text: String) -> ferrex_ids_Uuid {
        LibraryIdentity.flatBufferUuid(text)!
    }

    static func scope(account: AccountKey = "alice", server: ServerKey = server, epoch: UInt64 = 1, policy: Int64 = 1,
                      permitted: [String]) -> LibraryScope {
        LibraryScope(authority: Authority(account: account, server: server, epoch: epoch, corpusRevision: 1),
                     serverID: "server-1", policyRevision: policy, corpusRevision: 1, permitted: permitted)
    }

    static func identity(account: AccountKey = "alice", server: ServerKey = server, epoch: UInt64 = 1,
                         permitted: [String], verifiedAt: String = "2026-12-05T00:00:00Z") -> NativeSessionIdentity {
        NativeSessionIdentity(
            authority: Authority(account: account, server: server, epoch: epoch, corpusRevision: 1),
            access: AccessSnapshot(accountId: account, serverId: "server-1", policyRevision: 1, corpusRevision: 1,
                                   permittedLibraryIds: permitted, verifiedAt: verifiedAt,
                                   expiresAt: "2026-12-05T01:00:00Z"),
            deviceID: UUID(uuidString: "00000000-0000-4000-8000-0000000000d1")!,
            deviceSessionID: UUID(uuidString: "00000000-0000-4000-8000-0000000000d2")!)
    }

    struct Library {
        var id: String
        var name: String
        /// The schema's `LibraryType` byte: 0 Movies, 1 Series, anything else unknown.
        var type: Int8
    }

    struct Movie {
        var id: String
        var library: String
        var title: String
        var overview: String? = nil
        var genres: [String] = []
        var poster: String? = nil
        var cast: [String] = []
        var file: String? = nil
    }

    struct Season {
        var id: String
        var number: UInt16
        var name: String? = nil
        var library: String? = nil
    }

    struct Episode {
        var id: String
        var season: String
        var seasonNumber: UInt16
        var number: UInt16
        var name: String? = nil
        var series: String? = nil
        var video: (height: UInt32, bitrate: UInt64, bytes: UInt64)? = nil
    }

    struct Series {
        var id: String
        var library: String
        var title: String
        var seasons: [Season] = []
        var episodes: [Episode] = []
    }

    // MARK: Answers

    static func libraryList(_ libraries: [Library]) -> Data {
        var builder = FlatBufferBuilder(initialSize: 256)
        var offsets: [Offset] = []
        for library in libraries {
            let name = builder.create(string: library.name)
            let start = ferrex_library_Library.startLibrary(&builder)
            ferrex_library_Library.add(id: uuid(library.id), &builder)
            ferrex_library_Library.add(name: name, &builder)
            // The kind as a future server could send it, not through the known-value enum.
            builder.add(element: library.type, def: Int8(0), at: 8)
            offsets.append(ferrex_library_Library.endLibrary(&builder, start: start))
        }
        let items = builder.createVector(ofOffsets: offsets)
        return finish(&builder, ferrex_library_LibraryList.createLibraryList(&builder, itemsVectorOffset: items))
    }

    static func batchSyncResponse(stale: [UInt32], deleted: [UInt32], versions: [UInt32: UInt64]) -> Data {
        var builder = FlatBufferBuilder(initialSize: 256)
        let staleVector = builder.createVector(stale)
        let deletedVector = builder.createVector(deleted)
        var offsets: [Offset] = []
        for (batchId, version) in versions.sorted(by: { $0.key < $1.key }) {
            offsets.append(ferrex_library_BatchVersion.createBatchVersion(&builder, batchId: batchId, version: version))
        }
        let versionVector = builder.createVector(ofOffsets: offsets)
        return finish(&builder, ferrex_library_BatchSyncResponse.createBatchSyncResponse(
            &builder, staleBatchIdsVectorOffset: staleVector, deletedBatchIdsVectorOffset: deletedVector,
            serverVersionsVectorOffset: versionVector))
    }

    static func seriesSyncResponse(stale: [String], deleted: [String], versions: [String: UInt64]) -> Data {
        var builder = FlatBufferBuilder(initialSize: 256)
        let staleVector = builder.createVector(ofStructs: stale.map(uuid))
        let deletedVector = builder.createVector(ofStructs: deleted.map(uuid))
        var offsets: [Offset] = []
        for (seriesId, version) in versions.sorted(by: { $0.key < $1.key }) {
            offsets.append(ferrex_library_SeriesBundleVersion.createSeriesBundleVersion(&builder, seriesId: uuid(seriesId),
                                                                                        version: version))
        }
        let versionVector = builder.createVector(ofOffsets: offsets)
        return finish(&builder, ferrex_library_SeriesBundleSyncResponse.createSeriesBundleSyncResponse(
            &builder, staleSeriesIdsVectorOffset: staleVector, deletedSeriesIdsVectorOffset: deletedVector,
            serverVersionsVectorOffset: versionVector))
    }

    /// A `BatchFetchResponse`. `unknownVariant` adds one item whose union type
    /// is outside the schema, as a newer server might send it.
    static func batchFetchResponse(_ batches: [(id: UInt32, version: UInt64, movies: [Movie])],
                                   unknownVariant: Bool = false) -> Data {
        var builder = FlatBufferBuilder(initialSize: 1024)
        var batchOffsets: [Offset] = []
        for batch in batches {
            var items: [Offset] = []
            for movie in batch.movies { items.append(media(movie, batch: batch.id, &builder)) }
            if unknownVariant { items.append(unknownMedia(&builder)) }
            let vector = builder.createVector(ofOffsets: items)
            batchOffsets.append(ferrex_library_MediaBatchData.createMediaBatchData(
                &builder, batchId: batch.id, version: batch.version, itemsVectorOffset: vector))
        }
        let vector = builder.createVector(ofOffsets: batchOffsets)
        return finish(&builder, ferrex_library_BatchFetchResponse.createBatchFetchResponse(&builder, batchesVectorOffset: vector))
    }

    static func seriesFetchResponse(_ bundles: [(series: Series, version: UInt64)]) -> Data {
        var builder = FlatBufferBuilder(initialSize: 1024)
        var offsets: [Offset] = []
        for bundle in bundles { offsets.append(self.bundle(bundle.series, version: bundle.version, &builder)) }
        let vector = builder.createVector(ofOffsets: offsets)
        return finish(&builder, ferrex_library_SeriesBundleFetchResponse.createSeriesBundleFetchResponse(
            &builder, bundlesVectorOffset: vector))
    }

    // MARK: Builders

    private static func finish(_ builder: inout FlatBufferBuilder, _ root: Offset) -> Data {
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    private static func media(_ movie: Movie, batch: UInt32, _ builder: inout FlatBufferBuilder) -> Offset {
        var genreOffsets: [Offset] = []
        for genre in movie.genres {
            let name = builder.create(string: genre)
            genreOffsets.append(ferrex_details_GenreInfo.createGenreInfo(&builder, id: 0, nameOffset: name))
        }
        let genres = builder.createVector(ofOffsets: genreOffsets)
        var castOffsets: [Offset] = []
        for (index, member) in movie.cast.enumerated() {
            let name = builder.create(string: member)
            let character = builder.create(string: "Role \(index + 1)")
            let profile = ferrex_details_CreditProfile.createCreditProfile(&builder, personId: uuid(id(9_000 + index)))
            castOffsets.append(ferrex_details_CastCredit.createCastCredit(
                &builder, id: UInt64(index + 1), nameOffset: name, characterOffset: character, profileOffset: profile,
                order: UInt32(index)))
        }
        let cast = builder.createVector(ofOffsets: castOffsets)
        let overview = builder.create(string: movie.overview)
        let details = ferrex_details_EnhancedMovieDetails.createEnhancedMovieDetails(
            &builder, id: 1, overviewOffset: overview, runtime: 101, voteAverage: 7.5, genresVectorOffset: genres,
            primaryPosterIid: movie.poster.map(uuid), castVectorOffset: cast)
        var file = Offset()
        if let name = movie.file {
            let filename = builder.create(string: name)
            file = ferrex_files_MediaFile.createMediaFile(&builder, id: uuid(id(7_000)), filenameOffset: filename)
        }
        let title = builder.create(string: movie.title)
        let reference = ferrex_media_MovieReference.createMovieReference(
            &builder, id: uuid(movie.id), libraryId: uuid(movie.library), batchId: batch, tmdbId: 550,
            titleOffset: title, detailsOffset: details, fileOffset: file)
        return ferrex_media_Media.createMedia(&builder, variantType: .moviereference, variantOffset: reference)
    }

    private static func unknownMedia(_ builder: inout FlatBufferBuilder) -> Offset {
        let placeholder = ferrex_common_ApiResponse.createApiResponse(&builder)
        let start = ferrex_media_Media.startMedia(&builder)
        builder.add(element: UInt8(9), def: UInt8(0), at: 4)
        ferrex_media_Media.add(variant: placeholder, &builder)
        return ferrex_media_Media.endMedia(&builder, start: start)
    }

    private static func bundle(_ series: Series, version: UInt64, _ builder: inout FlatBufferBuilder) -> Offset {
        var items: [Offset] = []
        let name = builder.create(string: series.title)
        let details = ferrex_details_EnhancedSeriesDetails.createEnhancedSeriesDetails(
            &builder, nameOffset: name, availableSeasons: UInt16(series.seasons.count),
            availableEpisodes: UInt16(series.episodes.count))
        let title = builder.create(string: series.title)
        let reference = ferrex_media_SeriesReference.createSeriesReference(
            &builder, id: uuid(series.id), libraryId: uuid(series.library), tmdbId: 1_399, titleOffset: title,
            detailsOffset: details)
        items.append(ferrex_media_Media.createMedia(&builder, variantType: .seriesreference, variantOffset: reference))
        for season in series.seasons {
            let seasonName = builder.create(string: season.name)
            let seasonDetails = ferrex_details_SeasonDetails.createSeasonDetails(
                &builder, seasonNumber: season.number, nameOffset: seasonName)
            let value = ferrex_media_SeasonReference.createSeasonReference(
                &builder, id: uuid(season.id), libraryId: uuid(season.library ?? series.library), seasonNumber: season.number,
                seriesId: uuid(series.id), detailsOffset: seasonDetails)
            items.append(ferrex_media_Media.createMedia(&builder, variantType: .seasonreference, variantOffset: value))
        }
        for episode in series.episodes {
            var file = Offset()
            if let video = episode.video {
                let metadata = ferrex_files_MediaFileMetadata.createMediaFileMetadata(
                    &builder, height: video.height, bitrate: video.bitrate)
                let filename = builder.create(string: "Episode.mkv")
                file = ferrex_files_MediaFile.createMediaFile(
                    &builder, id: uuid(episode.id), filenameOffset: filename, size: video.bytes,
                    metadataOffset: metadata, libraryId: uuid(series.library))
            }
            let episodeName = builder.create(string: episode.name)
            let episodeDetails = ferrex_details_EpisodeDetails.createEpisodeDetails(
                &builder, episodeNumber: episode.number, seasonNumber: episode.seasonNumber, nameOffset: episodeName)
            let value = ferrex_media_EpisodeReference.createEpisodeReference(
                &builder, id: uuid(episode.id), libraryId: uuid(series.library), episodeNumber: episode.number,
                seasonNumber: episode.seasonNumber, seasonId: uuid(episode.season), seriesId: uuid(episode.series ?? series.id),
                detailsOffset: episodeDetails, fileOffset: file)
            items.append(ferrex_media_Media.createMedia(&builder, variantType: .episodereference, variantOffset: value))
        }
        let vector = builder.createVector(ofOffsets: items)
        return ferrex_library_SeriesBundleData.createSeriesBundleData(&builder, seriesId: uuid(series.id),
                                                                      version: version, itemsVectorOffset: vector)
    }
}

/// A Ferrex server's library protocol, answered from fixtures: it computes the
/// sync diffs from the request bodies, as the server's handlers do, and
/// records every request. Paths can be held, failed or answered with raw bytes.
@MainActor
final class FakeLibraryServer {
    var libraries: [LibraryFixtures.Library] = []
    /// Library id to batch id to (version, movies).
    var movies: [String: [UInt32: (version: UInt64, movies: [LibraryFixtures.Movie])]] = [:]
    /// Library id to series id to (version, series).
    var series: [String: [String: (version: UInt64, series: LibraryFixtures.Series)]] = [:]
    private(set) var requests: [NativeRequest] = []
    /// Per path: an HTTP status to answer with, an error to throw, or raw bytes to answer.
    /// A thrown error reaches the transport's typed catch, as the session's would.
    var statuses: [String: Int] = [:]
    var errors: [String: NativeRequestError] = [:]
    var bodies: [String: Data] = [:]
    /// Paths whose requests wait until `release()`.
    var held: Set<String> = []
    /// Answers a request before the fixtures do, when it returns one.
    var override: (@MainActor (NativeRequest) -> NativeResponse?)?
    private var waiting: [CheckedContinuation<Void, Never>] = []

    var waitingCount: Int { waiting.count }

    func paths() -> [String] { requests.map(\.path) }

    func count(_ path: String) -> Int { requests.filter { $0.path == path }.count }

    func release() {
        let resumed = waiting
        waiting = []
        for continuation in resumed { continuation.resume() }
    }

    func send(_ request: NativeRequest) async throws -> NativeResponse {
        requests.append(request)
        if held.contains(request.path) {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in waiting.append(continuation) }
        }
        if let response = override?(request) { return response }
        if let error = errors[request.path] { throw error }
        if let status = statuses[request.path] { return NativeResponse(status: status) }
        if let body = bodies[request.path] { return NativeResponse(status: 200, body: body) }
        return NativeResponse(status: 200, headers: ["Content-Type": "application/x-flatbuffers"], body: try answer(request))
    }

    /// The transport over this server.
    func transport() -> NativeLibrarySyncTransport {
        NativeLibrarySyncTransport(send: { [self] request in try await self.send(request) })
    }

    private func answer(_ request: NativeRequest) throws -> Data {
        if request.path == "api/v1/libraries" { return LibraryFixtures.libraryList(libraries) }
        let parts = request.path.split(separator: "/").map(String.init)
        let library = parts[3]
        let body = try requestBody(request)
        switch parts[4] {
        case "movie-batches:sync":
            let parsed: ferrex_library_BatchSyncRequest = try Self.root(body)
            var client: [UInt32: UInt64] = [:]
            for entry in parsed.cachedVersions { client[entry.batchId] = entry.version }
            let server = movies[library] ?? [:]
            let stale = server.keys.filter { client[$0] != server[$0]?.version }.sorted()
            let deleted = client.keys.filter { server[$0] == nil }.sorted()
            var versions: [UInt32: UInt64] = [:]
            for id in stale { versions[id] = server[id]?.version }
            return LibraryFixtures.batchSyncResponse(stale: stale, deleted: deleted, versions: versions)
        case "movie-batches:fetch":
            let parsed: ferrex_library_BatchFetchRequest = try Self.root(body)
            let server = movies[library] ?? [:]
            let batches = parsed.batchIds.compactMap { id in server[id].map { (id: id, version: $0.version, movies: $0.movies) } }
            return LibraryFixtures.batchFetchResponse(batches)
        case "series-bundles:sync":
            let parsed: ferrex_library_SeriesBundleSyncRequest = try Self.root(body)
            var client: [String: UInt64] = [:]
            for entry in parsed.cachedVersions { client[entry.seriesId.canonical] = entry.version }
            let server = series[library] ?? [:]
            let stale = server.keys.filter { client[$0] != server[$0]?.version }.sorted()
            let deleted = client.keys.filter { server[$0] == nil }.sorted()
            var versions: [String: UInt64] = [:]
            for id in stale { versions[id] = server[id]?.version }
            return LibraryFixtures.seriesSyncResponse(stale: stale, deleted: deleted, versions: versions)
        case "series-bundles:fetch":
            let parsed: ferrex_library_SeriesBundleFetchRequest = try Self.root(body)
            let server = series[library] ?? [:]
            let bundles = Set(parsed.seriesIds.map(\.canonical)).sorted().compactMap { id in
                server[id].map { (series: $0.series, version: $0.version) }
            }
            return LibraryFixtures.seriesFetchResponse(bundles)
        default:
            throw NativeRequestError.invalidPath
        }
    }

    private func requestBody(_ request: NativeRequest) throws -> Data {
        guard case .flatBuffers(let data)? = request.body else { throw NativeRequestError.undecodable }
        return data
    }

    nonisolated static func root<Root: FlatBufferTable & Verifiable>(_ data: Data) throws -> Root {
        var buffer = ByteBuffer(bytes: Array(data))
        return try getCheckedRoot(byteBuffer: &buffer)
    }
}

extension LibraryFixtures {
    /// `data` with the first byte of every occurrence of `text` replaced by
    /// 0xFF, which is never valid UTF-8. The buffer still verifies: the
    /// verifier checks a string's bounds and terminator, not its encoding.
    static func corrupting(_ text: String, in data: Data) -> Data {
        var bytes = [UInt8](data)
        let needle = [UInt8](text.utf8)
        let starts = (0...(bytes.count - needle.count)).filter { Array(bytes[$0..<($0 + needle.count)]) == needle }
        precondition(!starts.isEmpty, "\(text) must occur")
        for start in starts { bytes[start] = 0xFF }
        return Data(bytes)
    }

    /// Lets main-actor work scheduled by the code under test run, up to a bound.
    @MainActor
    static func settle(_ done: () -> Bool) async {
        for _ in 0..<2_000 where !done() {
            await Task.yield()
        }
    }
}
