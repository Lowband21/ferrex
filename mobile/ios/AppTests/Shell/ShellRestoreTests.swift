import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

final class ShellRestoreTests: XCTestCase {
    /// SHELL-04 across a simulated relaunch, through the real file store: a second
    /// process (new store object, new model, a new session epoch) offers the stored
    /// stack, admits it once the reads answer, and returns to the same frames,
    /// routes, root anchor and envelope.
    @MainActor
    func testRelaunchRestoresTheStackItsRoutesAndTheEnvelope() async throws {
        let directory = try ShellFixtures.directory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let rootAnchor = ViewportAnchor(item: "series:1", index: 12, offset: 30)
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: FileShellStateStore(directory: directory),
                                        restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            XCTAssertEqual(shell.view.restore, .idle, "Nothing was stored yet")
            XCTAssertEqual(shell.envelope?.identity, ShellFixtures.scope().identity)
            shell.select(.libraries)
            shell.noteAnchor(rootAnchor, for: shell.view.caller)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.series), route: "route:series:1", title: "The Series"))
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.episode), route: "route:episode:3"))
            XCTAssertTrue(shell.changeEnvelope { $0.searchQuery = "dune" })
            shell.saveState()
        }

        let reader = ShellRecordingReader()
        let shell = PhoneShellModel(clock: FixedClock(), store: FileShellStateStore(directory: directory),
                                    restoreReader: reader)
        shell.follow(.ready(ShellFixtures.scope(epoch: 7)))
        XCTAssertEqual(shell.view.restore, .resolving)
        XCTAssertEqual(shell.view.depth, 1, "The fresh stack shows while the reads run")
        XCTAssertNil(shell.envelope, "The stored envelope waits for its reads")
        await shell.settle()

        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.destination, .libraries)
        XCTAssertEqual(shell.view.depth, 3)
        XCTAssertEqual(shell.view.top.surface, .detail(item: ShellFixtures.episode))
        XCTAssertEqual(shell.view.below?.surface, .detail(item: ShellFixtures.series))
        XCTAssertEqual(shell.route(of: shell.view.top), "route:episode:3")
        XCTAssertEqual(shell.route(of: shell.view.below), "route:series:1")
        XCTAssertEqual(shell.envelope?.searchQuery, "dune")
        XCTAssertEqual(shell.envelope?.identity, ShellFixtures.scope().identity)
        let requests = await reader.requests
        XCTAssertEqual(requests.count, 1)
        XCTAssertEqual(Set(requests.first?.items ?? []), [ShellFixtures.series, ShellFixtures.episode])
        XCTAssertEqual(requests.first?.envelope?.searchQuery, "dune")

        shell.back(.explicit)
        XCTAssertEqual(shell.view.top.surface, .detail(item: ShellFixtures.series))
        shell.back(.explicit)
        XCTAssertEqual(shell.view.top.surface, .root)
        XCTAssertEqual(shell.view.destination, .libraries)
        XCTAssertEqual(shell.takeAnchor(for: shell.view.top.id), rootAnchor, "The root returns where it was left")
        XCTAssertNil(shell.takeAnchor(for: shell.view.top.id), "An anchor is taken once")
    }

    /// Another account on the same server never sees the stack, and a new login of
    /// the same account does not either: its old state is removed, not offered.
    @MainActor
    func testAnotherAccountOrLoginNeverSeesTheStoredStack() async throws {
        let directory = try ShellFixtures.directory()
        defer { try? FileManager.default.removeItem(at: directory) }
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: FileShellStateStore(directory: directory),
                                        restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            shell.select(.libraries)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        }

        let other = ShellRecordingReader()
        let shell = PhoneShellModel(clock: FixedClock(), store: FileShellStateStore(directory: directory),
                                    restoreReader: other)
        shell.follow(.ready(ShellFixtures.scope(account: "account-b")))
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.destination, .home)
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertEqual(shell.envelope?.identity.accountId, "account-b")
        let otherRequests = await other.requests
        XCTAssertTrue(otherRequests.isEmpty)
        let files = FileShellStateStore(directory: directory)
        XCTAssertNotNil(files.read(.navigation, scope: ShellFixtures.storeScope()), "Account A's state is its own")

        let relogin = ShellRecordingReader()
        let again = PhoneShellModel(clock: FixedClock(), store: FileShellStateStore(directory: directory),
                                    restoreReader: relogin)
        again.follow(.ready(ShellFixtures.scope(login: .known("login-2"))))
        await again.settle()
        XCTAssertEqual(again.view.depth, 1)
        XCTAssertEqual(again.view.destination, .home)
        let reloginRequests = await relogin.requests
        XCTAssertTrue(reloginRequests.isEmpty)
        let stored = try XCTUnwrap(files.read(.envelope, scope: ShellFixtures.storeScope()))
        XCTAssertEqual(shellEnvelopeDecode(bytes: stored)?.identity.loginGeneration, "login-2",
                       "The old login's state was replaced by this login's")
    }

    /// A transient session state keeps everything, a new epoch keeps the frames,
    /// and a sign-out returns Home and removes the account's stored state.
    @MainActor
    func testSignOutClearsTheAccountsStoredStateAndPendingKeepsIt() async throws {
        let store = ShellMemoryStore()
        let reader = ShellRecordingReader()
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: reader)
        shell.follow(.ready(ShellFixtures.scope()))
        shell.select(.libraries)
        XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        XCTAssertNotNil(store.read(.navigation, scope: ShellFixtures.storeScope()))
        XCTAssertNotNil(store.read(.envelope, scope: ShellFixtures.storeScope()))

        shell.follow(.pending)
        XCTAssertEqual(shell.view.depth, 2)
        XCTAssertEqual(shell.scope, ShellFixtures.scope())

        let revision = shell.revision
        shell.follow(.ready(ShellFixtures.scope()))
        XCTAssertEqual(shell.revision, revision, "Following the same scope again is a no-op")

        shell.follow(.ready(ShellFixtures.scope(epoch: 2)))
        await shell.settle()
        XCTAssertEqual(shell.view.depth, 2, "A new session epoch of the same account keeps the frames")
        XCTAssertEqual(shell.view.top.surface, .detail(item: ShellFixtures.movieA))
        let requests = await reader.requests
        XCTAssertTrue(requests.isEmpty)

        shell.follow(.signedOut)
        XCTAssertNil(shell.scope)
        XCTAssertNil(shell.envelope)
        XCTAssertEqual(shell.view.destination, .home)
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertNil(store.read(.navigation, scope: ShellFixtures.storeScope()))
        XCTAssertNil(store.read(.envelope, scope: ShellFixtures.storeScope()))
        let writes = store.writes
        shell.follow(.signedOut)
        XCTAssertEqual(store.writes, writes, "Signing out twice changes nothing")
    }

    /// SHELL-05: a stored frame whose library is no longer permitted, or whose item
    /// the reads report missing, is dropped; the rest of the stack returns.
    @MainActor
    func testRestoreDropsMissingItemsAndRevokedLibraries() async throws {
        let store = ShellMemoryStore()
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            shell.select(.libraries)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieB)))
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.series)))
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.episode)))
            XCTAssertEqual(shell.view.depth, 4)
        }
        let reader = ShellRecordingReader([.admit(missing: [ShellFixtures.episode])])
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: reader)
        shell.follow(.ready(ShellFixtures.scope(epoch: 3, libraries: [ShellFixtures.libraryA])))
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.depth, 2)
        XCTAssertEqual(shell.view.top.surface, .detail(item: ShellFixtures.series))
        XCTAssertEqual(shell.view.below?.surface, .root)
        XCTAssertFalse(shell.open(.detail(item: ShellFixtures.movieB)), "A library the account may not see opens nothing")
    }

    /// A failed read keeps Home usable with a fresh envelope and leaves the stored
    /// state alone; Retry reads again and admits the stack.
    @MainActor
    func testFailedReadsWaitForRetry() async throws {
        let store = ShellMemoryStore()
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            shell.select(.search)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
            XCTAssertTrue(shell.changeEnvelope { $0.searchQuery = "arrival" })
        }
        let storedEnvelope = store.read(.envelope, scope: ShellFixtures.storeScope())
        let reader = ShellRecordingReader([.fail])
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: reader)
        shell.follow(.ready(ShellFixtures.scope(epoch: 2)))
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .failed)
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertEqual(shell.envelope?.searchQuery, "", "Home is usable with a fresh envelope")
        XCTAssertFalse(shell.changeEnvelope { $0.searchQuery = "lost" }, "Nothing changes while the stack waits")
        XCTAssertEqual(store.read(.envelope, scope: ShellFixtures.storeScope()), storedEnvelope)

        shell.retryRestore()
        XCTAssertEqual(shell.view.restore, .resolving)
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.destination, .search)
        XCTAssertEqual(shell.view.top.surface, .detail(item: ShellFixtures.movieA))
        XCTAssertEqual(shell.envelope?.searchQuery, "arrival")
        let requests = await reader.requests
        XCTAssertEqual(requests.count, 2)
    }

    /// Without a reader restore is off: nothing stored is offered, and the live
    /// stack is still stored for the reader integration will plug in.
    @MainActor
    func testWithoutAReaderNothingIsOfferedButTheStackIsStored() throws {
        let store = ShellMemoryStore()
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            shell.select(.libraries)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        }
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: nil)
        shell.follow(.ready(ShellFixtures.scope(epoch: 2)))
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertEqual(shell.view.destination, .home)
        let stored = try XCTUnwrap(store.read(.navigation, scope: ShellFixtures.storeScope()))
        XCTAssertEqual(navigationStoredFrames(bytes: stored), [shell.view.top.id])
    }

    /// The file store keeps each account apart under a hashed folder (no account or
    /// server name on disk), excluded from backups, touches nothing until written,
    /// and refuses oversize values.
    @MainActor
    func testFileStoreKeepsAccountsApartAndNamesNoAccountOnDisk() throws {
        let parent = try ShellFixtures.directory()
        defer { try? FileManager.default.removeItem(at: parent) }
        let directory = parent.appending(path: "State", directoryHint: .isDirectory)
        let store = FileShellStateStore(directory: directory)
        let a = ShellFixtures.storeScope(), b = ShellFixtures.storeScope(account: "account-b")
        XCTAssertNil(store.read(.navigation, scope: a))
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path(percentEncoded: false)))

        store.write(Data([1, 2, 3]), slot: .navigation, scope: a)
        store.write(Data([4]), slot: .envelope, scope: b)
        XCTAssertNil(store.lastFailure)
        let relaunched = FileShellStateStore(directory: directory)
        XCTAssertEqual(relaunched.read(.navigation, scope: a), Data([1, 2, 3]))
        XCTAssertNil(relaunched.read(.envelope, scope: a))
        XCTAssertNil(relaunched.read(.navigation, scope: b))
        XCTAssertEqual(relaunched.read(.envelope, scope: b), Data([4]))

        let paths = try FileManager.default.subpathsOfDirectory(atPath: directory.path(percentEncoded: false))
        XCTAssertFalse(paths.contains { $0.contains("account") || $0.contains("ferrex") })
        XCTAssertEqual(try directory.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)

        store.write(Data(count: FileShellStateStore.maximumBytes + 1), slot: .navigation, scope: a)
        XCTAssertNil(store.read(.navigation, scope: a), "An oversize value removes the older one")
        store.write(nil, slot: .envelope, scope: b)
        XCTAssertNil(store.read(.envelope, scope: b))
    }
}
