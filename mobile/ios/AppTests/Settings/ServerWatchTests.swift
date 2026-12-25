import Foundation
import Network
import XCTest
import FerrexFoundation
@testable import FerrexClient

final class ServerWatchTests: XCTestCase {
    @MainActor
    private func makeWatch(_ source: ServerFakeSource, _ time: ServerFakeTime) -> ServerWatch {
        ServerWatch(source: source, now: { time.now }, pause: { try await time.wait($0) })
    }

    /// Waits for something, while `step` seconds go by at each look.
    @MainActor
    private func until(_ what: String, _ time: ServerFakeTime, step: Double = 0, line: UInt = #line,
                       _ condition: () -> Bool) async {
        let end = ContinuousClock.now.advanced(by: .seconds(10))
        while !condition() {
            guard ContinuousClock.now < end else { return XCTFail("It never came to this: \(what)", line: line) }
            time.pass(step)
            try? await Task.sleep(for: .milliseconds(2))
        }
    }

    /// Long enough for a request that should not be there.
    @MainActor
    private func settle() async { try? await Task.sleep(for: .milliseconds(60)) }

    @MainActor
    func testWhatOnlyANewerServerKnowsCostsNothingElse() throws {
        let health: ServerHealth = try ServerSample.read("""
        {"version":null,"mood":"fine","needs":[
         {"key":"a","weight":"emergency","title":"A","remedy":{"do":"order_a_disk","size":"14 TB"},"since":"x"},
         {"key":"b","weight":"notice","title":"B","remedy":{"do":"look_again"},"seen_by":["Anna"]},
         "a line of another kind"]}
        """)
        XCTAssertEqual(health.needs.map(\.calls), [true, false], "A weight that nobody knows is no reason to stay quiet")
        XCTAssertEqual(health.needs.map(\.remedy), [nil, .lookAgain])
        let remedies: [ServerToken] = try [#"{"do":"open_library","id":""}"#, #"{"do":"open_library","id":"7"}"#,
                                           #"{"do":"open_jobs"}"#, #"{"do":"open_backups"}"#, #"{"do":"open_review"}"#,
                                           #"{"do":"open_connections","one":["program","7"]}"#].map { try ServerSample.read($0) }
        XCTAssertEqual(remedies.map { ServerRemedy($0) },
                       [.console(page: "libraries", word: "Add a library", rights: ["libraries:create"]),
                        .console(page: "libraries", word: "Open library", rights: AccountPermissions.libraries),
                        .console(page: "jobs", word: "Open jobs", rights: AccountPermissions.work),
                        .console(page: "backups", word: "Open backups", rights: AccountPermissions.work),
                        .console(page: "review", word: "Look at them", rights: ["libraries:scan", "libraries:update"]),
                        .console(page: "connections", word: "Open connections", rights: [])])
        let libraries: ServerLibraries = try ServerSample.read(ServerSample.libraries(ServerSample.scan("stopping")))
        XCTAssertEqual(libraries.all[1].scan?.status, "312 of 1,204 folders")
        XCTAssertEqual(libraries.all[1].scan?.orders, [], "Nobody knows what it can do")
    }

    @MainActor
    func testAnAnswerThatNamesNoNeedsIsNoGoodNews() async {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers(health: "{}")
        let watch = makeWatch(source, time)
        await watch.refresh()
        XCTAssertNil(watch.health.known)
        XCTAssertEqual(watch.health.trouble, .notUnderstood)
        XCTAssertNotNil(watch.jobs.known, "The rest works")
    }

    @MainActor
    func testThePageAsksAgainWhileItIsOpenAndNotAfterwards() async {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers()
        let watch = makeWatch(source, time)
        await settle()
        XCTAssertEqual(source.json.requests.count, 0, "Nobody looks yet")
        let open = Task { await watch.follow() }
        await until("the first answers", time) {
            watch.health.known != nil && watch.playback.known != nil && watch.libraries.known != nil && watch.jobs.known != nil
        }
        await settle()
        XCTAssertEqual(source.json.requests.count, 4)
        time.pass(5)
        await until("everything but health again", time) { source.json.requests.count == 7 }
        await settle()
        XCTAssertEqual(source.json.count(ServerFakeSource.health), 1)
        time.pass(5)
        await until("the third time", time) { source.json.count(ServerFakeSource.playback) == 3 }
        await settle()
        time.pass(5)
        await until("health again", time) { source.json.count(ServerFakeSource.health) == 2 }
        open.cancel()
        await open.value
        let before = source.json.requests.count
        time.pass(600)
        await settle()
        XCTAssertEqual(source.json.requests.count, before)
    }

    @MainActor
    func testAnOlderServerIsAskedOnceForWhatItDoesNotHave() async throws {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers(health: nil,
                       playback: #"{"watching":[{"user":"Anna","title":"Arrival","plays":"Original","converted":false}]}"#,
                       libraries: nil, jobs: nil)
        let watch = makeWatch(source, time)
        let open = Task { await watch.follow() }
        await until("the rest goes on", time, step: 0.5) { source.json.count(ServerFakeSource.playback) == 4 }
        XCTAssertTrue(watch.health.missing && watch.libraries.missing && watch.jobs.missing)
        XCTAssertEqual(source.json.count(ServerFakeSource.health), 1)
        XCTAssertEqual(source.json.count(ServerFakeSource.jobs), 1)
        XCTAssertNil(watch.loss, "It answers")
        watch.ask(toStop: try XCTUnwrap(watch.playback.known?.watching.first))
        XCTAssertNil(watch.question, "This server cannot stop anybody")
        // Somebody updates the server and pulls.
        source.answers(health: ServerSample.well)
        await watch.refresh()
        XCTAssertNotNil(watch.health.known)
        open.cancel()
    }

    @MainActor
    func testAConsoleThatIsNotThereIsFoundOutAndAskedForAgainAfterAnUpdate() async throws {
        let (source, time, site) = (ServerFakeSource(), ServerFakeTime(), ServerFakeSite())
        source.answers()
        let watch = ServerWatch(source: source, origin: "https://films.example", visit: { await site.visit($0) },
                                now: { time.now }, pause: { try await time.wait($0) })
        let address = try XCTUnwrap(watch.console())
        let open = Task { await watch.lookForConsole(at: address) }
        await until("the first question", time) { site.visited.count == 1 }
        await settle()
        XCTAssertFalse(watch.hasNoConsole, "Without an answer nobody knows")
        site.status = 404
        await until("an answer half a minute later", time, step: 0.5) { watch.hasNoConsole }
        time.pass(120)
        await settle()
        XCTAssertEqual(site.visited, [address, address], "It is not asked again while the page is open")
        // Somebody updates the server and pulls.
        site.status = 200
        await watch.refresh()
        XCTAssertFalse(watch.hasNoConsole)
        XCTAssertEqual(site.visited.count, 3)
        open.cancel()
    }

    @MainActor
    func testADirectConnectionHasTheConsoleWhereTheServerSays() async {
        let (source, site) = (ServerFakeSource(), ServerFakeSite())
        source.answers()
        let watch = ServerWatch(source: source, origin: SessionFixtures.directServer, visit: { await site.visit($0) })
        await watch.refresh()
        XCTAssertNotNil(watch.health.known)
        XCTAssertNil(watch.console())
        XCTAssertEqual(site.visited, [], "There is nowhere to look")
        source.answers(health: ServerSample.healthAt("https://films.example.org"))
        await watch.refresh()
        XCTAssertEqual(watch.console(page: "settings")?.absoluteString, "https://films.example.org/#settings")
        site.status = 404
        await watch.lookForConsole(at: watch.console())
        XCTAssertEqual(site.visited.map(\.absoluteString), ["https://films.example.org/"])
        XCTAssertTrue(watch.hasNoConsole)
        source.answers(health: ServerSample.healthAt("https://home.example.org"))
        await watch.refresh()
        XCTAssertFalse(watch.hasNoConsole, "The old address tells nothing about the new one")
        source.answers(health: ServerSample.healthAt("ftp://films.example.org"))
        await watch.refresh()
        XCTAssertNil(watch.console())
    }

    @MainActor
    func testWhoeverIsConnectedByAWebAddressKeepsIt() async {
        let (source, site) = (ServerFakeSource(), ServerFakeSite())
        source.answers(health: ServerSample.healthAt("https://films.example.org"))
        let watch = ServerWatch(source: source, origin: "http://nas:3000", visit: { await site.visit($0) })
        for _ in 0..<2 { await watch.refresh() }
        XCTAssertEqual(watch.health.known?.address, "https://films.example.org")
        XCTAssertEqual(watch.console(page: "jobs")?.absoluteString, "http://nas:3000/#jobs")
        XCTAssertEqual(Set(site.visited.map(\.absoluteString)), ["http://nas:3000/"], "Nobody looks elsewhere")
    }

    /// The questions are real, and so is the server that they go to.
    func testTheServersOwnAddressIsVisitedWithoutTheLogin() async throws {
        let site = try ServerLoopbackSite(["302 Found\r\nLocation: /elsewhere\r\nSet-Cookie: seen=1; Path=/", "404 Not Found"])
        defer { site.stop() }
        let address = try await site.start()
        let first = await ServerVisit.status(at: address)
        let second = await ServerVisit.status(at: address)
        XCTAssertEqual([first, second], [302, 404])
        XCTAssertEqual(site.asked.count, 2, "Nobody follows it")
        for asked in site.asked {
            XCTAssertTrue(asked.hasPrefix("HEAD / HTTP/1.1\r\n"), asked)
            XCTAssertFalse(asked.lowercased().contains("authorization:"), asked)
            XCTAssertFalse(asked.lowercased().contains("cookie:"), asked)
        }
        let nobody = await ServerVisit.status(at: try XCTUnwrap(URL(string: "http://127.0.0.1:1/")))
        XCTAssertNil(nobody)
    }

    @MainActor
    func testWhatAnAccountMayNotSeeIsNotAskedForAgain() async {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers()
        source.json.answer(ServerFakeSource.jobs, ServerSample.refusal(403, "Admin access required"))
        let watch = makeWatch(source, time)
        let open = Task { await watch.follow() }
        await until("the rest goes on", time, step: 0.5) { source.json.count(ServerFakeSource.playback) == 4 }
        XCTAssertEqual(watch.jobs.denied, "Admin access required")
        XCTAssertEqual(source.json.count(ServerFakeSource.jobs), 1)
        XCTAssertNotNil(watch.libraries.known)
        XCTAssertTrue(source.json.requests.allSatisfy { !$0.evidence.contains(.accessRefusal) },
                      "It says nothing about the libraries that the account may see")
        open.cancel()
    }

    @MainActor
    func testSomeoneIsStoppedAfterAYesOnceAndWithTheKeyThatCame() async throws {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        // A newer server may need more to tell two streams apart.
        let key = String(ServerSample.key(2).dropLast()) + #","screen":2}"#
        source.answers(playback: ServerSample.playback(
            ServerSample.anna, ServerSample.ben.replacingOccurrences(of: ServerSample.key(2), with: key)))
        source.json.answer(ServerFakeSource.stop, ServerSample.answer(ServerSample.playback(ServerSample.anna)))
        let watch = makeWatch(source, time)
        await watch.refresh()
        let ben = try XCTUnwrap(watch.playback.known?.watching.last)
        watch.ask(toStop: ben)
        XCTAssertEqual(watch.question?.stopQuestion, "Stop Spirited Away?")
        watch.isAsking = false
        XCTAssertNil(watch.question)
        XCTAssertEqual(source.json.count(ServerFakeSource.stop), 0, "Closing the question is a no")

        source.json.held = [ServerFakeSource.stop]
        let stopping = try XCTUnwrap(watch.stop(ben))
        XCTAssertNil(watch.stop(ben), "Once is enough")
        await source.json.waitForHeldRequest()
        XCTAssertTrue(watch.isStopping(ben))
        watch.ask(toStop: ben)
        XCTAssertNil(watch.question, "It is on its way already")
        source.answers(playback: ServerSample.playback(ServerSample.anna))
        source.json.release()
        await stopping.value
        XCTAssertFalse(watch.isStopping(ben))
        XCTAssertEqual(watch.playback.known?.watching.map(\.user), ["Anna"])
        XCTAssertEqual(watch.notice, ServerNotice(text: "Stopped", wrong: false, number: 1))
        let sent = source.json.requests.filter { $0.method == .post }
        XCTAssertEqual(sent.map(\.path), [ServerFakeSource.stop])
        guard case .json(let body)? = sent.first?.body else { return XCTFail("The key goes along") }
        XCTAssertEqual(try JSONDecoder().decode(JSONValue.self, from: body),
                       try JSONDecoder().decode(JSONValue.self, from: Data(key.utf8)))
    }

    @MainActor
    func testARefusalIsToldInTheWordsOfTheServer() async throws {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers()
        source.json.answer(ServerFakeSource.stop, ServerSample.refusal(404, "Nobody is watching this any more"))
        let watch = makeWatch(source, time)
        await watch.refresh()
        let ben = try XCTUnwrap(watch.playback.known?.watching.last)
        _ = await watch.stop(ben)?.value
        XCTAssertEqual(watch.notice?.text, "Nobody is watching this any more.")
        XCTAssertEqual(watch.notice?.wrong, true)
        XCTAssertNotNil(watch.playback.known, "No older server, only a stream that is over")
        source.json.errors[ServerFakeSource.stop] = .unreachable
        _ = await watch.stop(ben)?.value
        XCTAssertEqual(watch.notice?.text, "The server did not answer. This page shows whether it was done.")
    }

    @MainActor
    func testOrdersAndSecondTriesNameWhatTheyAreAbout() async throws {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers()
        let scan = "api/v1/admin/libraries/\(ServerSample.id(20))/scan"
        source.json.answer(scan, ServerSample.answer(ServerSample.libraries()))
        source.json.answer("api/v1/admin/jobs/try-again", ServerSample.answer(ServerSample.idle))
        let watch = makeWatch(source, time)
        await watch.refresh()
        let films = try XCTUnwrap(watch.libraries.known?.all.last)
        _ = await watch.order(.pause, for: films)?.value
        _ = await watch.tryAgain(try XCTUnwrap(watch.jobs.known?.failed.first))?.value
        let bodies = source.json.requests.compactMap { request -> String? in
            guard case .json(let body)? = request.body else { return nil }
            return String(decoding: body, as: UTF8.self)
        }
        XCTAssertEqual(bodies, [#"{"do":"pause"}"#, ServerSample.which])
        XCTAssertEqual(source.json.count(scan), 1)
        XCTAssertEqual(watch.notice?.text, "It is being tried again")
    }

    @MainActor
    func testTheSignIsSeldomAskedForAndCountsWhatNeedsSomebody() async {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers()
        let watch = makeWatch(source, time)
        var front = Task { await watch.glance() }
        await until("the count", time) { watch.calls == 2 }
        time.pass(240)
        await settle()
        XCTAssertEqual(source.json.requests.map(\.path), [ServerFakeSource.health], "Not yet, and nothing else")
        time.pass(60)
        await until("a few minutes later", time) { source.json.requests.count == 2 }
        await settle()
        // Whoever only answers a message is back at once.
        front.cancel()
        front = Task { await watch.glance() }
        await settle()
        XCTAssertEqual(source.json.requests.count, 2)
        front.cancel()
        time.pass(60)
        source.answers(health: ServerSample.health.replacingOccurrences(of: "attention", with: "notice"))
        front = Task { await watch.glance() }
        await until("notices do not call for anybody", time) { source.json.requests.count == 3 && watch.calls == 0 }
        front.cancel()
    }

    @MainActor
    func testWhoeverIsNoAdministratorIsAskedAboutOnce() async {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.json.answer(ServerFakeSource.health, ServerSample.refusal(403, "Admin access required"))
        let watch = makeWatch(source, time)
        for _ in 0..<3 {
            await watch.glance()
            time.pass(3_600)
        }
        XCTAssertEqual(source.json.requests.count, 1)
        XCTAssertEqual(watch.calls, 0)
    }

    @MainActor
    func testAServerThatIsGoneIsMissedAfterTheSecondTimeAndWhatWasKnownStays() async {
        let (source, time) = (ServerFakeSource(), ServerFakeTime())
        source.answers()
        let watch = makeWatch(source, time)
        await watch.refresh()
        source.json.errors[ServerFakeSource.playback] = .unreachable
        time.pass(20)
        await watch.refresh()
        XCTAssertNil(watch.loss, "One lost answer is not worth telling")
        for path in [ServerFakeSource.health, ServerFakeSource.playback, ServerFakeSource.libraries, ServerFakeSource.jobs] {
            source.json.errors[path] = .unreachable
        }
        time.pass(5)
        await watch.refresh()
        XCTAssertEqual(watch.loss, ServerLoss(since: ServerSample.now.addingTimeInterval(20)))
        XCTAssertEqual(watch.playback.known?.watching.count, 2)
        source.json.errors = [:]
        await watch.refresh()
        XCTAssertNil(watch.loss)
    }

    /// Only a password login has a watch, only somebody who may see a part of the page sees it, and
    /// another login starts over.
    @MainActor
    func testThePageBelongsToOneLogin() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(
            state: try settingsReadyState(view, account: "alice", server: SessionFixtures.directServer), connection: view)
        let account = SettingsFakeAccountService()
        account.overviewAnswer = .success(AccountOverview(username: "alice"))
        var dependencies = AccountSettingsDependencies(preferences: store, session: session, account: account,
                                                       notices: ThirdPartyNotice.bundled(fontFiles: []))
        let source = ServerFakeSource()
        source.answers()
        dependencies.server = source
        let model = AccountSettingsModel(dependencies: dependencies)
        await model.bindCurrentAccount()
        XCTAssertFalse(model.showsServer)
        model.open(.server)
        XCTAssertEqual(model.path, [])

        let people: [(AccountPermissions, Bool)] = [(.init(granted: ["users:read"]), false), (.init(granted: ["libraries:scan"]), true),
                                                    (.init(roles: ["admin"]), true)]
        for (permissions, shows) in people {
            account.overviewAnswer = .success(AccountOverview(username: "alice", permissions: permissions))
            await model.loadOverview()
            XCTAssertEqual(model.showsServer, shows, "\(permissions)")
        }
        model.open(.server)
        XCTAssertEqual(model.path, [.server])
        let first = try XCTUnwrap(model.server)
        XCTAssertNil(first.console())
        await first.refresh()
        XCTAssertEqual(first.calls, 2)

        session.state = try settingsReadyState(view, account: "bob")
        await model.bindCurrentAccount()
        XCTAssertEqual(model.path, [])
        XCTAssertEqual(model.server?.console()?.absoluteString, "https://ferrex.test/", "Bob is connected by a web address")
        XCTAssertEqual(model.server?.calls, 0)
        let before = source.json.requests.count
        XCTAssertNil(first.stop(try XCTUnwrap(first.playback.known?.watching.first)), "It belongs to the login before")
        XCTAssertEqual(source.json.requests.count, before)

        let identity = try XCTUnwrap(session.state.identity)
        session.state = .ready(NativeSessionIdentity(authority: identity.authority, access: identity.access,
                                                     deviceID: identity.deviceID, deviceSessionID: identity.deviceSessionID,
                                                     scope: .playback))
        await model.bindCurrentAccount()
        XCTAssertNil(model.server, "A PIN is for viewing")
    }
}

/// A server on this machine that has one answer for each visit, and keeps what it was asked.
private final class ServerLoopbackSite: @unchecked Sendable {
    enum Failure: Error { case setup }
    private let listener: NWListener
    private let queue = DispatchQueue(label: "org.ferrex.tests.site")
    private let lock = NSLock()
    private var answers: [String]
    private var requests: [String] = []
    private var ready = false

    init(_ answers: [String]) throws {
        self.answers = answers
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
    }

    var asked: [String] { lock.withLock { requests } }
    private var isReady: Bool {
        get { lock.withLock { ready } }
        set { lock.withLock { ready = newValue } }
    }

    func start() async throws -> URL {
        listener.stateUpdateHandler = { [weak self] state in
            if case .ready = state { self?.isReady = true }
        }
        listener.newConnectionHandler = { [weak self] connection in self?.serve(connection) }
        listener.start(queue: queue)
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while ContinuousClock.now < deadline {
            if isReady, let port = listener.port, let url = URL(string: "http://127.0.0.1:\(port.rawValue)/") {
                return url
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw Failure.setup
    }

    func stop() { listener.cancel() }

    private func serve(_ connection: NWConnection) {
        connection.start(queue: queue)
        connection.receive(minimumIncompleteLength: 1, maximumLength: 16 * 1024) { [weak self] data, _, _, _ in
            guard let self, let data else { return connection.cancel() }
            let answer = self.answer(to: String(decoding: data, as: UTF8.self))
            let head = "HTTP/1.1 \(answer)\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            connection.send(content: Data(head.utf8), contentContext: .finalMessage, isComplete: true,
                            completion: .contentProcessed { _ in connection.cancel() })
        }
    }

    private func answer(to request: String) -> String {
        lock.withLock {
            requests.append(request)
            return answers.isEmpty ? "500 Internal Server Error" : answers.removeFirst()
        }
    }
}
