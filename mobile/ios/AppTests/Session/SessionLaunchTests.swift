import Foundation
import XCTest
import FerrexFoundation
@testable import FerrexClient

final class SessionLaunchTests: XCTestCase {
    /// These tests run inside FerrexApp, so its launch environment is the one
    /// the gate read before its first render: the test runner's variables must
    /// be there, and the gate's factory must hand out the inert runtime. A
    /// failure names the signals this host does have.
    @MainActor
    func testFerrexAppHostingTheseTestsLaunchesInert() {
        let environment = ProcessInfo.processInfo.environment
        let present = SessionLaunchMode.testHostVariables.filter { !(environment[$0] ?? "").isEmpty }
        let injected = (environment["DYLD_INSERT_LIBRARIES"] ?? "").contains("XCTest")
        let signals = "test-runner variables present: \(present); XCTest injected: \(injected); "
            + "XCTest-named variables: \(environment.keys.filter { $0.hasPrefix("XC") }.sorted())"
        XCTAssertEqual(SessionLaunchMode.detect(environment: environment), .hostingTests, signals)
        XCTAssertEqual(SessionLaunchMode.current, .hostingTests, signals)
        // Never build the product owner here, even when detection is wrong.
        if SessionLaunchMode.current == .hostingTests {
            XCTAssertTrue(SessionLaunchMode.current.makeRuntime() is InertSessionRuntime, signals)
        }
    }

    /// A user launch has none of the runner's variables; any one of them, or
    /// XCTest's injected loader, marks a test host. Empty values do not count.
    func testOnlyTheTestRunnersLaunchEnvironmentMarksATestHost() {
        XCTAssertEqual(SessionLaunchMode.detect(environment: [:]), .live)
        XCTAssertEqual(SessionLaunchMode.detect(environment: ["PATH": "/usr/bin", "HOME": "/var/mobile"]), .live)
        XCTAssertEqual(SessionLaunchMode.detect(environment: ["XCTestBundlePath": ""]), .live)
        for variable in SessionLaunchMode.testHostVariables {
            XCTAssertEqual(SessionLaunchMode.detect(environment: [variable: "/tmp/runner"]), .hostingTests, variable)
        }
        XCTAssertEqual(SessionLaunchMode.detect(environment: [
            "DYLD_INSERT_LIBRARIES": "/Developer/usr/lib/libXCTestBundleInject.dylib",
        ]), .hostingTests)
    }

    /// The inert runtime knows no server and refuses every command without
    /// starting anything, so a rendered gate in the test host stays offline.
    @MainActor
    func testInertRuntimeRefusesEveryCommand() async throws {
        let runtime = InertSessionRuntime()
        XCTAssertEqual(runtime.state, .noServer(nil))
        XCTAssertNil(runtime.view)
        XCTAssertNil(runtime.deviceSignIn)
        runtime.start()
        runtime.perform(.retry)
        runtime.cancelServerChoice()
        runtime.stop()
        XCTAssertEqual(runtime.state, .noServer(nil))
        await assertRefused(SessionConnectionProblem.notCurrent) { try await runtime.connect(input: "https://ferrex.example") }
        await assertRefused(SessionConnectionProblem.notCurrent) { try await runtime.reconnect() }
        await assertRefused(SessionSignInProblem.notCurrent) { try await runtime.login(username: "alice", password: "secret") }
        await assertRefused(SessionSignInProblem.notCurrent) { try await runtime.rememberDevice(password: "secret") }
        await assertRefused(SessionSignOutProblem.notCurrent) { try await runtime.logout() }
        do {
            _ = try await runtime.send(NativeRequest(path: "api/v1/users/me"))
            XCTFail("The inert runtime sent a request")
        } catch {}
        XCTAssertThrowsError(try runtime.openWebSocket(NativeWebSocketRequest(path: "api/v1/remote")))
        let model = SessionModel(runtime: runtime)
        model.start()
        XCTAssertEqual(model.route, .connect(cancellable: false))
    }

    /// The runtime boundary throws this slice's own problem types, which
    /// test code can match (FerrexFoundation's types are linked into the test
    /// bundle as a second copy, so its errors cannot be cast across).
    @MainActor
    private func assertRefused<Problem: Error & Equatable>(_ expected: Problem, _ work: @MainActor () async throws -> Void,
                                                          file: StaticString = #filePath, line: UInt = #line) async {
        do {
            try await work()
            XCTFail("The inert runtime accepted a command", file: file, line: line)
        } catch {
            XCTAssertEqual(error as? Problem, expected, file: file, line: line)
        }
    }
}
