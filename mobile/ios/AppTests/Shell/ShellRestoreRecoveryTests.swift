import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Restore paths that must never leave the shell without a usable envelope or
/// waiting on a read Rust will not repeat.
final class ShellRestoreRecoveryTests: XCTestCase {
    /// A scope change that keeps the authority (fewer permitted libraries) while
    /// the stored stack's reads run still delivers their answer: Rust does not
    /// read again for it, so dropping the answer would leave restore resolving.
    @MainActor
    func testAScopeChangeKeepingTheAuthorityStillDeliversTheReads() async throws {
        let store = ShellMemoryStore()
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            shell.select(.libraries)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        }
        let reader = ShellRecordingReader()
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: reader)
        shell.follow(.ready(ShellFixtures.scope(epoch: 2)))
        XCTAssertEqual(shell.view.restore, .resolving)
        shell.follow(.ready(ShellFixtures.scope(epoch: 2, libraries: [ShellFixtures.libraryA])))
        await shell.settle()

        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertNotNil(shell.envelope, "The admitted stack brings its envelope")
        XCTAssertEqual(shell.view.top.surface, .detail(item: ShellFixtures.movieA))
        XCTAssertTrue(shell.changeEnvelope { $0.searchQuery = "after" })
    }

    /// Walking away from a stored stack still being read leaves a usable
    /// envelope at once, and a later epoch of the same account keeps it.
    @MainActor
    func testAbandoningAPendingRestoreKeepsAUsableEnvelope() async throws {
        let store = ShellMemoryStore()
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            shell.select(.libraries)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
            XCTAssertTrue(shell.changeEnvelope { $0.searchQuery = "kept" })
        }
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
        shell.follow(.ready(ShellFixtures.scope(epoch: 2)))
        XCTAssertEqual(shell.view.restore, .resolving)
        XCTAssertNil(shell.envelope)

        shell.select(.search)
        XCTAssertEqual(shell.view.restore, .idle, "Choosing a destination abandons the stored stack")
        XCTAssertEqual(shell.envelope?.searchQuery, "kept", "The envelope that waited is the shell's now")
        await shell.settle()

        shell.follow(.ready(ShellFixtures.scope(epoch: 3)))
        await shell.settle()
        XCTAssertNotNil(shell.envelope)
        XCTAssertTrue(shell.changeEnvelope { $0.searchQuery = "later" })
        let stored = try XCTUnwrap(store.read(.envelope, scope: ShellFixtures.storeScope()))
        XCTAssertEqual(shellEnvelopeDecode(bytes: stored)?.searchQuery, "later", "Changes are stored again")
    }

    /// A stored stack whose envelope is gone is still offered, and is admitted
    /// with a fresh envelope.
    @MainActor
    func testAStackWithoutItsEnvelopeIsStillRestored() async throws {
        let store = ShellMemoryStore()
        do {
            let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
            shell.follow(.ready(ShellFixtures.scope()))
            shell.select(.libraries)
            XCTAssertTrue(shell.open(.detail(item: ShellFixtures.series)))
        }
        store.write(nil, slot: .envelope, scope: ShellFixtures.storeScope())
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: ShellRecordingReader())
        shell.follow(.ready(ShellFixtures.scope(epoch: 2)))
        await shell.settle()

        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.top.surface, .detail(item: ShellFixtures.series))
        XCTAssertEqual(shell.envelope?.identity, ShellFixtures.scope().identity)
        XCTAssertEqual(shell.envelope?.searchQuery, "")
    }
}
