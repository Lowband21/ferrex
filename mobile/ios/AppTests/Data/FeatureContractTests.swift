import Foundation
import XCTest
import FerrexConnectFfi

/// Replay the same server answers as Android's FeatureContractTest through real Swift bindings.
final class FeatureContractTests: XCTestCase {
    func testCatalogBindsContinuationAudioAndResumeToOneAuthority() throws {
        let request = try CatalogRequestHandle.directory(grant: grant)
        let dispatch = try request.request(current: grant)
        XCTAssertEqual(dispatch.versionHeader, "x-ferrex-catalog-version")
        XCTAssertEqual(dispatch.version, "1")
        let first = try request.decode(current: grant, nowMs: 0, status: 200, retryAfter: nil,
                                       body: ClientCoreCorpus.catalogDirectory.body)
        guard case .directory(let session) = first.value else { return XCTFail("Expected a directory") }
        let entries = try session.libraries(current: grant)
        XCTAssertEqual(entries.map { $0.family }, ["music", "personal_videos"])
        XCTAssertTrue(entries[1].isPrivate)
        let page = try session.page(library: entries[0].id, limit: 1)
        let result = try page.decode(current: grant, nowMs: 0, status: 200, retryAfter: nil,
                                     body: ClientCoreCorpus.catalogMusic.body)
        guard case .page(let songs) = result.value else { return XCTFail("Expected a page") }
        let options = CatalogOptions(outputs: Outputs(audio: true, video: false, visualization: false,
                                                      pages: false, text: false, image: false),
                                     presentation: .audio, edition: nil, rendition: nil)
        let call = try session.open(summary: XCTUnwrap(songs.titles.first), options: options)
        XCTAssertFalse(try call.request(current: grant).request.readOnly)
        let opened = try call.decode(current: grant, nowMs: 0, status: 200, retryAfter: nil,
                                     body: ClientCoreCorpus.catalogAudio.body)
        guard case .opened(let plan) = opened.value else { return XCTFail("Expected an open plan") }
        let part = try XCTUnwrap(plan.parts(current: grant, start: 0, count: 1).first)
        let clock = try plan.timeline(current: grant, part: part.id)
        XCTAssertTrue(clock.audio)
        XCTAssertFalse(clock.videoSurface)
        XCTAssertEqual(clock.resumeSourceMs, 1234)
        let stale = FeatureGrant(accountId: grant.accountId, serverId: grant.serverId, policyRevision: 8,
                                 corpusRevision: 11, permittedLibraries: [id(0xa1)])
        let next = try XCTUnwrap(result.next)
        XCTAssertThrowsError(try next.request(current: stale))
        XCTAssertThrowsError(try plan.resource(current: stale, part: part.id, nowMs: 0))
    }

    private func id(_ n: Int) -> String { String(format: "00000000-0000-4000-8000-%012x", n) }

    private var grant: FeatureGrant {
        FeatureGrant(accountId: id(0xacc), serverId: id(0x5e), policyRevision: 7, corpusRevision: 11,
                     permittedLibraries: [id(0xa1), id(0xa2)])
    }

    func testOnlyTheMatchingBatchAndGrantCanResolveReferences() throws {
        let items = [ContentId(kind: .movie, mediaId: id(0x101)), ContentId(kind: .series, mediaId: id(0x202)),
                     ContentId(kind: .season, mediaId: id(0x301)), ContentId(kind: .episode, mediaId: id(0x401))]
        let batch = try ReferenceRequestHandle(grant: grant, requestId: id(0xbeef), items: items)
        let answer = ClientCoreCorpus.mediaReferences.body
        let invalid = FeatureGrant(accountId: grant.accountId, serverId: grant.serverId, policyRevision: 7,
                                   corpusRevision: 0, permittedLibraries: grant.permittedLibraries)
        XCTAssertThrowsError(try ReferenceRequestHandle(grant: invalid, requestId: id(0xbeef), items: items))
        XCTAssertEqual(try batch.request().method, .post)
        XCTAssertTrue(try batch.request().readOnly)
        let rows = try batch.decode(status: 200, retryAfter: nil, body: answer)
        XCTAssertEqual(rows.map(\.item), items)
        XCTAssertNil(rows.first?.route)
        XCTAssertEqual(rows[2].route?.seriesId, id(0x201))
        XCTAssertEqual(rows[3].route?.seasonId, id(0x301))
        let changed = FeatureGrant(accountId: id(0xacc), serverId: id(0x5e), policyRevision: 7, corpusRevision: 11,
                                   permittedLibraries: [id(0xa1)])
        let revoked = try ReferenceRequestHandle(grant: changed, requestId: id(0xbeef), items: items)
        XCTAssertThrowsError(try revoked.decode(status: 200, retryAfter: nil, body: answer)) { error in
            guard case ResponseError.Forbidden = error else { return XCTFail("Unexpected refusal \(error)") }
        }
        let stale = try ReferenceRequestHandle(grant: grant, requestId: id(0xbaad), items: items)
        XCTAssertThrowsError(try stale.decode(status: 200, retryAfter: nil, body: answer))
    }

    func testSearchPreservesGroupEvidenceAndOriginalUTF16Offsets() throws {
        let query = SearchQuery(text: "the cafe no", tab: .series, libraries: [id(0xa2)], pageSize: 1, cursor: nil)
        let search = try SearchRequestHandle(grant: grant, query: query)
        XCTAssertEqual(try search.request().path, "/api/v1/search")
        let body = ClientCoreCorpus.searchSeries.body
        let page = try search.decode(status: 200, retryAfter: nil, body: body)
        XCTAssertEqual(page.totalGroups, 2)
        XCTAssertEqual(page.nextCursor, "7b7d")
        let group = try XCTUnwrap(page.groups.first)
        XCTAssertEqual(group.section, .titles)
        XCTAssertTrue(group.parent.highlights.isEmpty)
        let child = try XCTUnwrap(group.episodes.first)
        XCTAssertEqual(child.route.seriesId, group.parent.route.item.mediaId)
        XCTAssertEqual(child.highlights.map { $0.start..<$0.end }, [5..<10, 11..<13])
        let wrongTab = SearchQuery(text: query.text, tab: .movie, libraries: [], pageSize: 1, cursor: nil)
        let other = try SearchRequestHandle(grant: grant, query: wrongTab)
        XCTAssertThrowsError(try other.decode(status: 200, retryAfter: nil, body: body))
    }

    func testDiscoverIsBoundToTheExplicitRunAndContainsNoHistory() throws {
        let request = try DiscoverRequestHandle(grant: grant, requestId: id(0xabc), text: "Winter series")
        let body = try XCTUnwrap(request.start().body)
        XCTAssertFalse(try request.start().readOnly)
        let command = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(command["use_watch_history"] as? Bool, false)
        let started = try JSONSerialization.data(withJSONObject: [
            "status": "success", "data": ["proposal_id": id(0x901), "run_id": id(0x902)]
        ])
        let run = try request.started(status: 200, retryAfter: nil, body: started)
        let answer = ClientCoreCorpus.discoverSuggestions.body
        let result = try run.decode(status: 200, retryAfter: nil, body: answer)
        guard case .ready(let page) = result else { return XCTFail("Expected suggestions") }
        XCTAssertEqual(page.choices.first?.facts, ["Series from 2021"])
        XCTAssertEqual(page.choices.first?.interpretation, "A wintry setting.")
        XCTAssertEqual(try run.cancel().path, "/api/v1/discovery/proposals/\(id(0x901))/cancel")
        XCTAssertFalse(try run.cancel().readOnly)
        let stale = try DiscoverRequestHandle(grant: grant, requestId: id(0xdef), text: "Winter series")
        let other = try stale.started(status: 200, retryAfter: nil, body: started)
        XCTAssertThrowsError(try other.decode(status: 200, retryAfter: nil, body: answer))
    }

    func testCollectionsRequireTheOwnerAndOneCompleteRevision() throws {
        let directory = try CollectionDirectoryHandle(grant: grant)
        let page = try directory.decode(status: 200, retryAfter: nil, body: ClientCoreCorpus.collectionDirectory.body)
        XCTAssertEqual(page.collections.map(\.title), ["Weekend"])
        XCTAssertFalse(page.more)
        XCTAssertThrowsError(try directory.request())
        let header = try XCTUnwrap(page.collections.first)
        let members = try CollectionItemsHandle(collection: header.id, revision: header.revision)
        XCTAssertEqual(try members.request().query.first?.value, "normal")
        let body = ClientCoreCorpus.collectionItems.body
        let result = try members.decode(status: 200, retryAfter: nil, body: body)
        XCTAssertEqual(result.items.map(\.item.kind), [.movie, .series, .season, .episode])
        XCTAssertNil(result.items.last?.title)
        let stale = try CollectionItemsHandle(collection: header.id, revision: 18)
        XCTAssertThrowsError(try stale.decode(status: 200, retryAfter: nil, body: body)) { error in
            guard case ResponseError.Conflict = error else { return XCTFail("Expected a revision refusal") }
        }
    }

    func testSavingFromACompleteBaseKeepsRestrictedKeysAndMakesAReplayableCommand() throws {
        let authoring = try CollectionAuthoringHandle.decode(grant: grant, status: 200, retryAfter: nil,
                                                            body: ClientCoreCorpus.collectionActions.body)
        XCTAssertFalse(authoring.actions().terminalResolution)
        let directory = try CollectionDirectoryHandle(grant: grant)
        let page = try directory.decode(status: 200, retryAfter: nil, body: ClientCoreCorpus.collectionDirectory.body)
        let base = try authoring.snapshot(header: XCTUnwrap(page.collections.first), status: 200, retryAfter: nil,
                                          body: ClientCoreCorpus.collectionEdit.body)
        let restricted = try XCTUnwrap(base.window(offset: 1, limit: 256).first)
        XCTAssertTrue(restricted.restricted)
        XCTAssertNil(restricted.item)
        XCTAssertNil(restricted.title)
        let changes = CollectionChanges(title: "Updated", removed: ["key-1"], added: [], moves: [])
        let command = try base.prepare(grant: grant, operation: id(0x777), changes: changes)
        let plan = try collectionWritePlan(command: command, serverId: grant.serverId)
        XCTAssertEqual(plan.path, "/api/v1/collections/\(id(0xb1))/edits")
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: command.body) as? [String: Any])
        let order = try XCTUnwrap(json["order"] as? [[String: String]])
        XCTAssertEqual(order, [["kind": "existing", "item_key": restricted.key]])
        let resolve = try XCTUnwrap(JSONSerialization.jsonObject(with: plan.resolveBody) as? [String: Any])
        XCTAssertTrue(plan.payloadHash.hasPrefix("v1:"))
        let stored = try XCTUnwrap(resolve["operation"] as? [String: Any])
        XCTAssertEqual(stored["request_json"] as? String, String(decoding: command.body, as: UTF8.self))
    }

    func testSavingRequiresAnAdmittedLibraryAndTheWholeOrderedPreview() throws {
        let caps = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil,
                                                      body: ClientCoreCorpus.catalogIndexCapabilitiesCurrent.body)
        let query = CatalogIndexQuery(sort: .title, order: .ascending, genres: [], contentRatings: [], yearRange: nil,
                                      ratingRange: nil, resolutionRange: nil, watchStatus: nil, search: nil)
        let request = try CatalogIndexRequest(requestId: id(0xbef1), scope: .library(libraryId: id(0xa1), kind: .movie),
                                              query: query, capabilities: caps, expected: nil)
        let bytes = ClientCoreCorpus.catalogIndexLibraryMovies.body
        let unbound = try CatalogIndexHandle.decode(status: 200, retryAfter: nil, body: bytes)
        XCTAssertNil(collectionCapture(index: unbound))
        let index = try CatalogIndexHandle.decodeAnswer(request: request, status: 200, retryAfter: nil, body: bytes)
        let capture = try XCTUnwrap(collectionCapture(index: index))
        let authoring = try CollectionAuthoringHandle.decode(grant: grant, status: 200, retryAfter: nil,
                                                            body: ClientCoreCorpus.collectionActions.body)
        XCTAssertEqual(try capture.preview(authoring: authoring).path, "/api/v1/collections/browse-preview")
        let base = try capture.confirmed(authoring: authoring, status: 200, retryAfter: nil,
                                         body: ClientCoreCorpus.collectionPreview.body)
        XCTAssertEqual(base.count(), 2)
        let cmd = try base.prepare(grant: grant, operation: id(0x777), title: "Weekend", previous: nil)
        XCTAssertEqual(cmd.kind, "create_browse")
        XCTAssertNil(cmd.collection)
        XCTAssertEqual(try collectionWritePlan(command: cmd, serverId: grant.serverId).path, "/api/v1/collections/browse")
    }

    func testAColdMovieIsBoundToItsFileAndLibrary() throws {
        let request = try ReferenceRequestHandle(grant: grant, requestId: id(0xbeef),
                                                 items: [ContentId(kind: .movie, mediaId: id(0x110))])
        let movie = try XCTUnwrap(request.decodeMovie(status: 200, retryAfter: nil, body: ClientCoreCorpus.movieReference.body))
        XCTAssertEqual(try request.decodeMovies(status: 200, retryAfter: nil,
                                                body: ClientCoreCorpus.movieReference.body), [movie])
        XCTAssertEqual(movie.route.libraryId, id(0xa1))
        XCTAssertEqual(movie.fileId, id(0xf2))
        XCTAssertEqual(movie.overview, "A summer on the coast.")
        XCTAssertEqual(movie.runtimeMinutes, 101)
    }

    func testChannelsNegotiateOnceAndCheckDeviceOwnershipAndForecastRevision() throws {
        let channels = try ChannelClientHandle(grant: grant, status: 200, retryAfter: nil,
                                               body: ClientCoreCorpus.channelCapabilities.body)
        XCTAssertTrue(channels.support().personal)
        XCTAssertTrue(channels.support().collections)
        XCTAssertEqual(channels.directory().query.map(\.name), ["personal_channels_version", "collection_source_version"])
        let cards = try channels.cards(status: 200, retryAfter: nil, body: ClientCoreCorpus.channelDirectory.body)
        XCTAssertEqual(cards.map(\.kind), [.finite, .personal])
        XCTAssertEqual(cards.map(\.title), ["Coast", "Following"])
        let forecast = try channels.decodeForecast(revision: cards[1].revision, limit: 50, status: 200, retryAfter: nil,
                                                   body: ClientCoreCorpus.channelForecast.body)
        XCTAssertEqual(forecast.programme.first?.item, ContentId(kind: .episode, mediaId: id(0x401)))
        XCTAssertThrowsError(try channels.decodeForecast(revision: 5, limit: 50, status: 200, retryAfter: nil,
                                                          body: ClientCoreCorpus.channelForecast.body))
        let active = try channels.decodeMode(device: id(0xd1), status: 200, retryAfter: nil, body: ClientCoreCorpus.channelMode.body)
        XCTAssertTrue(active.onThisDevice)
        XCTAssertEqual(active.sessions.first?.item?.mediaId, id(0x110))
        XCTAssertFalse(try channels.decodeMode(device: id(0xd2), status: 200, retryAfter: nil,
                                               body: ClientCoreCorpus.channelMode.body).onThisDevice)
        let older = try ChannelClientHandle(grant: grant, status: 200, retryAfter: nil,
                                           body: ClientCoreCorpus.channelLegacy.body)
        XCTAssertTrue(older.directory().query.isEmpty)
        XCTAssertThrowsError(try older.forecast(channel: id(0xca2), limit: 50))
    }

    func testOnlyAnUnexpiredConfirmedChannelPreviewCanBeSaved() throws {
        let client = try ChannelClientHandle(grant: grant, status: 200, retryAfter: nil, body: ClientCoreCorpus.channelCapabilities.body)
        let route = ContentRoute(item: ContentId(kind: .movie, mediaId: id(0x110)), libraryId: id(0xa1),
                                 seriesId: nil, seasonId: nil)
        let series = try ReferenceRequestHandle(grant: grant, requestId: id(0xbeef),
                                                items: [ContentId(kind: .series, mediaId: id(0x201))])
        let answer = ClientCoreCorpus.seriesReference.body
        XCTAssertEqual(try series.decodeSeries(tmdb: 400, status: 200, retryAfter: nil, body: answer)?.libraryId, id(0xa2))
        XCTAssertThrowsError(try series.decodeSeries(tmdb: 401, status: 200, retryAfter: nil, body: answer))
        let base = ChannelBase(id: id(0xca1), revision: 3, kind: .finite)
        let draft = try client.manual(title: "Coast", items: [route], limit: 50, base: base)
        let preview = try draft.confirm(status: 200, retryAfter: nil, body: ClientCoreCorpus.channelPreview.body)
        XCTAssertEqual(preview.view().expiresMs, 1_700_000_000_000)
        XCTAssertThrowsError(try preview.save(grant: grant, operation: id(8), nowMs: 1_700_000_000_000))
        let edit = try preview.save(grant: grant, operation: id(8), nowMs: 1_699_999_999_000)
        XCTAssertEqual(edit.operation(), id(8))
        let request = try edit.request(grant: grant)
        XCTAssertEqual(request.method, .put)
        XCTAssertEqual(request.path, "/api/v1/channels/\(base.id)")
        let body = try XCTUnwrap(request.body)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(json["expected_revision"] as? Int, 3)
        XCTAssertEqual(json["preview_id"] as? String, id(0xca0))
        XCTAssertNil(try client.archive(base: base, archived: true).operation())
    }

    func testRenameReceiptReturnsTheAssignedNameOnlyForTheMatchingDevice() throws {
        let client = try AccountClientHandle(grant: grant, deviceSession: id(0xd2), full: true)
        let body = Data(#"{"status":"success","data":{"device_id":"\#(id(0xd3))","device_name":"Living room (2)"}}"#.utf8)
        XCTAssertEqual(try client.changedDevice(action: .rename, target: id(0xd3), name: "Living room",
                                                status: 200, retryAfter: nil, body: body), "Living room (2)")
        XCTAssertThrowsError(try client.changedDevice(action: .rename, target: id(0xd2), name: "Living room",
                                                      status: 200, retryAfter: nil, body: body))
    }

    func testDeviceIdentityUsesTheServerRegistrationAndTheCurrentPermissionMap() throws {
        let client = try AccountClientHandle(grant: grant, deviceSession: id(0xd2), full: true)
        let devices = try client.decodeDevices(trusted: [id(0xd2)], status: 200, retryAfter: nil,
                                               body: ClientCoreCorpus.accountDevices.body)
        XCTAssertEqual(devices.map(\.name), ["Living room", "Living room"])
        XCTAssertEqual(devices.filter(\.current).map(\.id), [id(0xd2)])
        XCTAssertEqual(devices.filter(\.remembered).map(\.id), [id(0xd2)])
        let rights = try client.decodePermissions(status: 200, retryAfter: nil, body: ClientCoreCorpus.accountPermissions.body)
        XCTAssertTrue(rights.granted.contains("users:read"))
        XCTAssertFalse(rights.granted.contains("users:delete"))
        let playback = try AccountClientHandle(grant: grant, deviceSession: id(0xd2), full: false)
        XCTAssertThrowsError(try playback.devices())
        XCTAssertThrowsError(try playback.editProfile(displayName: "Changed", current: nil, new: nil))
        XCTAssertTrue(try playback.decodePermissions(status: 200, retryAfter: nil,
                                                     body: ClientCoreCorpus.accountPermissions.body).granted.isEmpty)
        XCTAssertEqual(try playback.decodeSubtitles(expected: .on, status: 200, retryAfter: nil,
                                                    body: ClientCoreCorpus.accountPreferences.body), .on)
    }

    func testDirectoryRequiresTheActualOperatorAndPreservesInactiveRows() throws {
        let client = try AccountClientHandle(grant: grant, deviceSession: id(0xd2), full: true)
        let admin = try client.administration(status: 200, retryAfter: nil, body: ClientCoreCorpus.accountPermissions.body)
        let directory = try admin.users()
        XCTAssertEqual(try directory.request().query.map(\.value), ["true", "256", "0"])
        let result = try directory.accept(status: 200, retryAfter: nil, body: ClientCoreCorpus.adminUsers.body)
        XCTAssertTrue(result.complete)
        XCTAssertEqual(result.users.map(\.active), [true, false])
        XCTAssertThrowsError(try directory.request())
        XCTAssertEqual(try admin.decodeRoles(status: 200, retryAfter: nil, body: ClientCoreCorpus.adminRoles.body).first?.id,
                       id(0xe2))
        let policy = try admin.decodePolicy(user: result.users[0].id, status: 200, retryAfter: nil,
                                            body: ClientCoreCorpus.adminPolicy.body)
        XCTAssertEqual(policy.libraries, [id(0xa1)])
        let hidden = String(decoding: ClientCoreCorpus.adminPolicy.body, as: UTF8.self)
            .replacingOccurrences(of: id(0xa1), with: id(42))
        XCTAssertThrowsError(try admin.decodePolicy(user: result.users[0].id, status: 200, retryAfter: nil,
                                                    body: Data(hidden.utf8)), "A library that the operator does not see")
        let unseeing = String(decoding: ClientCoreCorpus.accountPermissions.body, as: UTF8.self)
            .replacingOccurrences(of: "users:read", with: "users:create")
        let other = try client.administration(status: 200, retryAfter: nil, body: Data(unseeing.utf8))
        XCTAssertThrowsError(try other.users())
        XCTAssertThrowsError(try other.policy(user: result.users[0].id))
    }

    func testAnOperatorCanAssignRolesWithoutDeletingUsers() throws {
        let client = try AccountClientHandle(grant: grant, deviceSession: id(0xd2), full: true)
        let admin = try client.administration(status: 200, retryAfter: nil, body: ClientCoreCorpus.accountPermissions.body)
        let user = id(1)
        let roles = try admin.assign(user: user, roles: [id(0xe2)])
        XCTAssertEqual(roles.request().method, .put)
        XCTAssertEqual(roles.request().path, "/api/v1/users/\(user)/roles")
        XCTAssertEqual(try roles.acknowledge(status: 200, retryAfter: nil, body: Data(#"{"status":"success","data":null}"#.utf8)),
                       user)
        XCTAssertThrowsError(try admin.deleteUser(user: user))
        XCTAssertThrowsError(try admin.assign(user: user, roles: [id(0xe2), id(0xe2)]))
    }

    func testOperatorLibraryScopeAndAdministratorPolicyAreSeparate() throws {
        let client = try AccountClientHandle(grant: grant, deviceSession: id(0xd2), full: true)
        let rights = ClientCoreCorpus.accountPermissions.body
        let limited = try client.administration(status: 200, retryAfter: nil, body: rights)
        let rows = try limited.decodeLibraries(status: 200, retryAfter: nil, body: ClientCoreCorpus.adminLibraries.body)
        XCTAssertEqual(rows.map(\.id), [id(0xa1)])
        XCTAssertEqual(rows.first?.settings.movieRefBatchSize, 250)
        XCTAssertThrowsError(try limited.security())
        let full = String(decoding: rights, as: UTF8.self).replacingOccurrences(of: "operator", with: "admin")
        let admin = try client.administration(status: 200, retryAfter: nil, body: Data(full.utf8))
        let settings = try admin.decodeSecurity(expected: nil, status: 200, retryAfter: nil, body: ClientCoreCorpus.adminSecurity.body)
        XCTAssertFalse(settings.deviceTrustPolicy.adminPinUnlockEnabled)
        XCTAssertEqual(try admin.setSecurity(original: settings, current: settings, desired: settings).method, .put)
    }

    func testScanControlsAreBoundToThePermittedLibraryAndRun() throws {
        let client = try AccountClientHandle(grant: grant, deviceSession: id(0xd2), full: true)
        let rights = ClientCoreCorpus.accountPermissions.body
        let ordinary = try client.administration(status: 200, retryAfter: nil, body: rights)
        XCTAssertThrowsError(try ordinary.scanCapabilities(library: id(0xa1)))
        let full = String(decoding: rights, as: UTF8.self).replacingOccurrences(of: "libraries:read", with: "libraries:scan")
        let admin = try client.administration(status: 200, retryAfter: nil, body: Data(full.utf8))
        let caps = Data(#"{"status":"success","data":{"version":1,"durable_run_status":true,"durable_start_commands":true,"start_command_replay":false,"library_active_runs":true}}"#.utf8)
        let scan = try admin.scans(library: id(0xa1), status: 200, retryAfter: nil, body: caps)
        let rows = try scan.decodeActive(status: 200, retryAfter: nil, body: ClientCoreCorpus.adminScans.body)
        let current = try XCTUnwrap(rows.first)
        XCTAssertEqual(current.completed, 8)
        XCTAssertEqual(current.phase, .running)
        XCTAssertFalse(scan.supportsReplay())
        XCTAssertThrowsError(try scan.control(run: current, action: .resume))
        XCTAssertTrue(try scan.control(run: current, action: .pause).path.hasSuffix("/scans:pause"))
        XCTAssertThrowsError(try admin.scanCapabilities(library: id(42)))
    }
}
