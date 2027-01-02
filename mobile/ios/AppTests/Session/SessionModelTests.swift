import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class SessionModelTests: XCTestCase {
    private typealias F = SessionFixtures

    /// The model starts its runtime once and follows every published state.
    @MainActor
    func testStartsOnceAndFollowsPublishedStates() {
        let runtime = FakeSessionRuntime(state: .idle(server: F.server))
        let model = SessionModel(runtime: runtime)
        XCTAssertEqual(model.route, .loading)
        model.start()
        model.start()
        XCTAssertEqual(runtime.calls, [.start])
        runtime.publish(.signedOut(server: F.server, reason: .noSession))
        XCTAssertEqual(model.state, .signedOut(server: F.server, reason: .noSession))
        XCTAssertEqual(model.route, .signIn(server: F.server))
        XCTAssertNil(model.signInNotice, "a first sign-in needs no notice")
        runtime.publish(.ready(F.identity()))
        XCTAssertEqual(model.route, .content)
        XCTAssertEqual(model.contentAuthority, F.identity().authority)
        model.stop()
        model.stop()
        XCTAssertEqual(runtime.calls, [.start, .stop])
    }

    /// A start the owner refuses (a locked Keychain) still shows what it published.
    @MainActor
    func testRefusedStartShowsThePublishedFailure() {
        let runtime = FakeSessionRuntime()
        runtime.startError = SecretStoreError.unavailable(-25308)
        let model = SessionModel(runtime: runtime)
        runtime.publish(.failed(.secureStorageUnavailable))
        model.start()
        XCTAssertEqual(model.route, .recovery(.secureStorageUnavailable))
        XCTAssertEqual(model.recovery(for: .secureStorageUnavailable).title, "Saved sign-in unavailable")
    }

    /// Nothing reaches the owner until the address is valid: the owner retires
    /// the current session before it dials, so a typo must not cost one.
    @MainActor
    func testConnectValidatesBeforeTheOwnerSeesTheAddress() async {
        let runtime = FakeSessionRuntime()
        let model = SessionModel(runtime: runtime)
        model.serverDraft = "not a connection"
        await model.connect()
        XCTAssertEqual(model.connectionProblem, .connection(.invalidAddress))
        model.serverDraft = "ferrex.example"
        await model.connect()
        XCTAssertEqual(model.connectionProblem, .insecureAddress(suggestion: "https://ferrex.example"))
        model.acceptSuggestion()
        XCTAssertEqual(model.serverDraft, "https://ferrex.example")
        XCTAssertNil(model.connectionProblem)
        XCTAssertEqual(runtime.calls, [])
        model.serverDraft = "nonsense here"
        await model.connect()
        XCTAssertNotNil(model.connectionProblem)
        model.serverDraftEdited()
        XCTAssertNil(model.connectionProblem)
    }

    /// A connect keeps the connection screen up while the owner publishes
    /// `.connecting`, then shows a typed failure from the owner's dial.
    @MainActor
    func testConnectKeepsItsScreenAndShowsTypedFailures() async {
        let runtime = FakeSessionRuntime()
        let model = SessionModel(runtime: runtime)
        let seen = SessionRouteRecorder()
        runtime.whileRunning = { seen.routes.append(model.route) }
        runtime.connectStates = [.connecting(server: nil)]
        runtime.connectError = SessionConnectionProblem.connection(.noDirectRoute)
        model.serverDraft = " https://ferrex.example "
        await model.connect()
        XCTAssertEqual(seen.routes, [.connect(cancellable: false)])
        XCTAssertEqual(runtime.calls, [.connect("https://ferrex.example")])
        XCTAssertEqual(model.connectionProblem, .connection(.noDirectRoute))
        runtime.publish(.failed(.connection(.noDirectRoute)))
        XCTAssertEqual(model.route, .connect(cancellable: false))
        XCTAssertEqual(model.serverDraft, " https://ferrex.example ", "the typed text survives")

        runtime.connectError = nil
        runtime.connectStates = [.connecting(server: nil), .connecting(server: F.server)]
        await model.connect()
        XCTAssertNil(model.connectionProblem)
        XCTAssertEqual(model.route, .loading)
        runtime.publish(.signedOut(server: F.server, reason: .noSession))
        XCTAssertEqual(model.route, .signIn(server: F.server))
    }

    /// A connection-code link is looked up first (Android's "Looking up..."),
    /// and only its resolved connection reaches the owner; a failed lookup
    /// sends nothing.
    @MainActor
    func testConnectionCodeIsLookedUpBeforeConnecting() async throws {
        let runtime = FakeSessionRuntime()
        let seen = SessionRouteRecorder()
        let link = "https://directory.example/ferrex-connect/join/ABCDEFGHJK"
        let direct = try F.directLink()
        let model = SessionModel(runtime: runtime) { requested in
            XCTAssertEqual(requested, link)
            seen.flags.append(seen.model?.lookingUp ?? false)
            return F.profile(endpoint: direct, identity: F.directServer, direct: true)
        }
        seen.model = model
        model.serverDraft = link
        await model.connect()
        XCTAssertEqual(seen.flags, [true])
        XCTAssertFalse(model.lookingUp)
        XCTAssertEqual(runtime.calls, [.connect(direct)])

        let failing = SessionModel(runtime: runtime) { _ in throw ConnectError.CodeUnavailable }
        failing.serverDraft = link
        await failing.connect()
        XCTAssertEqual(failing.connectionProblem, .connection(.codeUnavailable))
        XCTAssertFalse(failing.lookingUp)
        XCTAssertEqual(runtime.calls, [.connect(direct)], "a failed lookup sends nothing")
    }

    /// Change server opens the lifecycle's picker over the content, prefilled
    /// with the current HTTPS server; Cancel answers the lifecycle and the
    /// content was never unmounted. The current server is refused, as on Android.
    @MainActor
    func testChangeServerOpensThePickerOverContentAndCancelReturns() async {
        let identity = F.identity()
        let ready = F.view(.ready(authority: identity.authority, access: identity.access),
                           actions: [F.action(.changeServer, label: "Change server")])
        let runtime = FakeSessionRuntime(state: .ready(identity), view: ready)
        runtime.hostRequests[.changeServer] = .chooseServer(current: F.server)
        let model = SessionModel(runtime: runtime)
        XCTAssertEqual(model.route, .content)
        model.changeServer()
        XCTAssertEqual(runtime.calls, [.perform(.changeServer)])
        XCTAssertEqual(model.serverChoice, SessionServerChoice(current: F.server))
        XCTAssertEqual(model.route, .connect(cancellable: true))
        XCTAssertEqual(model.content, identity, "the content stays mounted under the picker")
        XCTAssertEqual(model.serverDraft, F.server)
        await model.connect()
        XCTAssertEqual(model.connectionProblem, .alreadyCurrent)
        model.cancelServerChoice()
        XCTAssertEqual(runtime.calls, [.perform(.changeServer), .cancelServerChoice])
        XCTAssertNil(model.serverChoice)
        XCTAssertNil(model.connectionProblem)
        XCTAssertEqual(model.route, .content)
    }

    /// Choosing another server replaces the session: the picker closes, the
    /// old content goes once the new server is named, and sign-in follows.
    @MainActor
    func testChoosingAnotherServerReplacesTheSession() async {
        let identity = F.identity()
        let runtime = FakeSessionRuntime(state: .ready(identity))
        let model = SessionModel(runtime: runtime)
        runtime.emit(.chooseServer(current: F.server))
        model.serverDraft = F.otherServer
        runtime.connectStates = [.connecting(server: nil), .connecting(server: F.otherServer)]
        await model.connect()
        XCTAssertEqual(runtime.calls, [.connect(F.otherServer)])
        XCTAssertNil(model.serverChoice)
        XCTAssertNil(model.content)
        XCTAssertEqual(model.route, .loading)
        runtime.publish(.signedOut(server: F.otherServer, reason: .changedServer))
        XCTAssertEqual(model.route, .signIn(server: F.otherServer))
        XCTAssertEqual(model.signInNotice, "Sign in to continue on this server.")
    }

    /// After a sign-out the lifecycle has ended, so Change server opens a
    /// local picker; a direct server's identity is not put in the field.
    @MainActor
    func testChangeServerWithoutALifecycleOpensALocalPicker() {
        let runtime = FakeSessionRuntime(state: .signedOut(server: F.directServer, reason: .signedOut))
        let model = SessionModel(runtime: runtime)
        XCTAssertTrue(model.offersLocalChangeServer)
        XCTAssertEqual(model.signInActions, [])
        XCTAssertEqual(model.signInNotice, "You signed out of this server.")
        model.changeServer()
        XCTAssertEqual(runtime.calls, [])
        XCTAssertEqual(model.serverChoice, SessionServerChoice(current: F.directServer))
        XCTAssertEqual(model.serverDraft, "")
        XCTAssertEqual(model.currentServer, F.directServer)
        runtime.publish(.noServer(.resetConnection))
        XCTAssertNil(model.serverChoice, "a reset leaves nothing to cancel back to")
    }

    /// Password sign-in sends the trimmed username, maps refusals, never keeps
    /// the password, and keeps the sign-in screen up while a sign-in after
    /// sign-out reconnects first.
    @MainActor
    func testSignInMapsRefusalsAndKeepsItsScreen() async {
        let runtime = FakeSessionRuntime(state: .signedOut(server: F.server, reason: .signedOut))
        let model = SessionModel(runtime: runtime)
        model.usernameDraft = "  "
        await model.signIn(password: "secret")
        XCTAssertEqual(model.signInProblem, .missingCredentials)
        model.usernameDraft = " alice "
        await model.signIn(password: "")
        XCTAssertEqual(model.signInProblem, .missingCredentials)
        XCTAssertEqual(runtime.calls, [])

        let seen = SessionRouteRecorder()
        runtime.whileRunning = { seen.routes.append(model.route) }
        runtime.loginStates = [.connecting(server: nil), .authenticating(server: F.server)]
        runtime.loginError = SessionSignInProblem.refused(status: 401)
        await model.signIn(password: "wrong")
        XCTAssertEqual(seen.routes, [.signIn(server: F.server)])
        XCTAssertEqual(runtime.calls, [.login("alice")])
        XCTAssertEqual(runtime.passwords, ["wrong"])
        XCTAssertEqual(model.signInProblem, .refused(status: 401))
        XCTAssertEqual(model.usernameDraft, " alice ")

        runtime.loginError = nil
        runtime.loginStates = [.authenticating(server: F.server), .connecting(server: F.server)]
        await model.signIn(password: "right")
        XCTAssertNil(model.signInProblem)
        XCTAssertEqual(model.route, .loading)
        runtime.publish(.ready(F.identity()))
        XCTAssertEqual(model.route, .content)
    }

    @MainActor
    func testTapCannotSignInOnAnotherServerOrAfterAccountEditsOrCancellation() async throws {
        let original = NativeSessionState.signedOut(server: F.server, reason: .noSession)
        let runtime = FakeSessionRuntime(state: original)
        let model = SessionModel(runtime: runtime)
        model.usernameDraft = "alice"
        func tap() throws -> Task<Void, Never> {
            try XCTUnwrap(model.submitSignIn(on: F.server) { await $0.signIn(password: "fixture") })
        }
        let stale = try tap()
        runtime.publish(.signedOut(server: F.otherServer, reason: .changedServer))
        XCTAssertNil(model.submitSignIn(on: F.server) { _ in XCTFail("stale server") })
        runtime.publish(original)
        model.usernameDraft = "alice"
        await stale.value

        let edited = try tap()
        model.usernameDraft = "bob"
        await edited.value
        let renamed = try tap()
        model.deviceNameDraft = "Another phone"
        await renamed.value
        let cancelled = try tap()
        cancelled.cancel()
        await cancelled.value
        let changedMethod = try tap()
        model.chooseSignInMethod()
        await changedMethod.value
        XCTAssertTrue(runtime.calls.isEmpty)

        let first = try tap()
        let latest = try tap()
        await first.value
        await latest.value
        XCTAssertEqual(runtime.calls, [.login("bob")])
        runtime.publish(.ready(F.identity()))
        XCTAssertTrue(model.usernameDraft.isEmpty)
        model.usernameDraft = "should not be sent"
        XCTAssertNil(model.submitSignIn(on: F.server) { _ in XCTFail("already signed in") })
        await model.signIn(password: "fixture")
        XCTAssertEqual(runtime.calls, [.login("bob")])
    }

    /// An expired login shows sign-in with the lifecycle's own notice.
    @MainActor
    func testExpiredLoginShowsSignInWithTheLifecyclesNotice() {
        let actions = [F.action(.changeServer, label: "Change server"), F.action(.resetConnection, label: "Reset")]
        let view = F.view(.loginExpired(server: F.server), short: "Sign in again",
                          detail: "Your session expired. Sign in again.", actions: actions)
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        let model = SessionModel(runtime: runtime)
        runtime.publish(.expired(server: F.server), view: view)
        XCTAssertNil(model.content)
        XCTAssertEqual(model.route, .signIn(server: F.server))
        XCTAssertEqual(model.signInNotice, "Your session expired. Sign in again.")
        XCTAssertEqual(model.signInActions, actions.map { SessionRecoveryAction.lifecycle($0) })
        XCTAssertFalse(model.offersLocalChangeServer)
        runtime.publish(.expired(server: F.server))
        XCTAssertEqual(model.signInNotice, "Your sign-in expired. Sign in again to continue.")
    }

    /// The chosen-device-name seam: when a runtime offers it, the model signs
    /// in through it with the chosen (or proposed) device name.
    @MainActor
    func testDeviceBoundSignInSeamCarriesTheDeviceName() async {
        let runtime = FakeSessionRuntime(state: .signedOut(server: F.server, reason: .noSession))
        let device = FakeDeviceSignIn()
        runtime.deviceSignIn = device
        let model = SessionModel(runtime: runtime)
        XCTAssertEqual(model.deviceNameDraft, "Living Room iPhone")
        model.usernameDraft = "alice"
        model.deviceNameDraft = "  "
        await model.signIn(password: "secret")
        model.deviceNameDraft = "Kitchen"
        await model.signIn(password: "secret")
        XCTAssertEqual(device.logins.map { $0.deviceName }, ["Living Room iPhone", "Kitchen"])
        XCTAssertEqual(runtime.calls, [], "the fixed-name login is not used when the seam exists")
        for name in ["Invalid\nname", "Left\u{202e}Right", "\u{2060}\u{FE0F}",
                     String(repeating: "\u{2060}", count: 120) + "A", String(repeating: "a", count: 129)] {
            model.deviceNameDraft = name
            await model.signIn(password: "secret")
            XCTAssertEqual(model.signInProblem, .invalidDeviceName)
        }
        XCTAssertEqual(device.logins.count, 2)
        runtime.publish(.signedOut(server: "https://other.example", reason: .changedServer))
        XCTAssertEqual(model.deviceNameDraft, device.proposedDeviceName)
        XCTAssertEqual(model.usernameDraft, "")
        XCTAssertNil(model.signInProblem)
    }

    /// Content survives the same session's background round trip and access
    /// renewals without being remounted.
    @MainActor
    func testContentSurvivesBackgroundAndReconnect() {
        let identity = F.identity()
        let runtime = FakeSessionRuntime(state: .ready(identity))
        let model = SessionModel(runtime: runtime)
        let key = model.contentKey
        let transient: [NativeSessionState] = [.failed(.backgrounded), .idle(server: F.server), .connecting(server: nil),
                                               .connecting(server: F.server)]
        for state in transient {
            runtime.publish(state)
            XCTAssertEqual(model.route, .content, "\(state)")
            XCTAssertEqual(model.contentKey, key)
        }
        XCTAssertEqual(model.contentStatus, "Reconnecting…")
        runtime.publish(.ready(F.identity(policy: 2)))
        XCTAssertEqual(model.contentKey, key)
        XCTAssertNil(model.contentStatus)
        runtime.publish(.ready(NativeSessionIdentity(authority: identity.authority, access: identity.access,
                                                     deviceID: identity.deviceID, deviceSessionID: identity.deviceSessionID,
                                                     scope: .playback)))
        XCTAssertNotEqual(model.contentKey, key, "viewing access cannot keep password-only views mounted")
        runtime.publish(.ready(F.identity(account: "bob")))
        XCTAssertNotEqual(model.contentKey, key, "another account is new content")
        runtime.publish(.failed(.accessRejected(server: F.server, refusal: .forbidden)))
        XCTAssertNil(model.content)
        XCTAssertEqual(model.route, .recovery(.accessRejected(server: F.server, refusal: .forbidden)))
    }

    /// Sign out removes the content at once and shows sign-in while the server
    /// confirms the revocation, even while the owner passes through states that
    /// would otherwise carry it or show Loading.
    @MainActor
    func testSignOutEndsContentAtOnce() async {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        let model = SessionModel(runtime: runtime)
        let seen = SessionRouteRecorder()
        runtime.whileRunning = {
            seen.routes.append(model.route)
            seen.flags.append(model.isSigningOut && model.signInNotice == "Signing out…")
        }
        runtime.logoutStates = [.idle(server: F.server)]
        model.usernameDraft = "alice"
        await model.signOut()
        XCTAssertTrue(model.usernameDraft.isEmpty)
        XCTAssertEqual(seen.routes, [.signIn(server: F.server)])
        XCTAssertEqual(seen.flags, [true])
        XCTAssertFalse(model.isSigningOut)
        XCTAssertEqual(runtime.calls, [.logout])
        runtime.publish(.signedOut(server: F.server, reason: .signedOut))
        XCTAssertEqual(model.route, .signIn(server: F.server))
        runtime.publish(.connecting(server: F.server))
        XCTAssertNil(model.content, "nothing carries until a new session is verified")
        runtime.publish(.ready(F.identity()))
        XCTAssertNotNil(model.content)
    }

    /// When the server could not confirm a sign-out, the local session is gone
    /// already: the model reconnects so sign-in shows. A storage failure stays
    /// on its recovery screen instead.
    @MainActor
    func testSignOutTheServerDidNotConfirmReconnects() async {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        let model = SessionModel(runtime: runtime)
        runtime.logoutStates = [.idle(server: F.server)]
        runtime.logoutError = SessionSignOutProblem.serverUnconfirmed
        await model.signOut()
        XCTAssertEqual(runtime.calls, [.logout, .reconnect])

        let locked = FakeSessionRuntime(state: .ready(F.identity()))
        let lockedModel = SessionModel(runtime: locked)
        locked.logoutStates = [.failed(.secureStorageUnavailable)]
        locked.logoutError = SessionSignOutProblem.secureStorageUnavailable
        await lockedModel.signOut()
        XCTAssertEqual(locked.calls, [.logout])
        XCTAssertEqual(lockedModel.route, .recovery(.secureStorageUnavailable))
        let message = lockedModel.recovery(for: .secureStorageUnavailable)
        XCTAssertEqual(message.title, "Sign-out needs attention")
        XCTAssertTrue(message.detail.contains("return to Ferrex"))
        XCTAssertTrue(message.actions.isEmpty)
        locked.publish(.ready(F.identity()))
        locked.publish(.failed(.secureStorageUnavailable))
        XCTAssertEqual(lockedModel.recovery(for: .secureStorageUnavailable).title, "Saved sign-in unavailable")
    }

    /// Recovery actions: Sign out and Reset connection end the content at
    /// once; the rest go to the lifecycle unchanged.
    @MainActor
    func testRecoveryActionsReachTheRuntime() async {
        let identity = F.identity()
        let view = F.view(.ready(authority: identity.authority, access: identity.access),
                          actions: [F.action(.resetConnection, label: "Reset connection")])
        let runtime = FakeSessionRuntime(state: .ready(identity), view: view)
        let model = SessionModel(runtime: runtime)
        await model.perform(.retry)
        await model.perform(.clearCache)
        XCTAssertNotNil(model.content)
        await model.perform(.resetConnection)
        XCTAssertNil(model.content)
        await model.perform(.signOut)
        await model.reconnect()
        XCTAssertEqual(runtime.calls, [.perform(.retry), .perform(.clearCache), .perform(.resetConnection), .logout,
                                       .reconnect])
    }

    /// Diagnostics recovery opens the host's privacy and sharing screen.
    /// There is no automatic file creation or sharing in the session layer.
    @MainActor
    func testHostRequestsReachTheirHandlers() {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        let model = SessionModel(runtime: runtime)
        let seen = SessionRouteRecorder()
        model.onClearCaches = { server, account in seen.flags.append(server == F.server && account == "alice") }
        runtime.emit(.clearCaches(server: F.server, account: "alice"))
        runtime.emit(.exportDiagnostics)
        XCTAssertEqual(seen.flags, [true])
        model.onExportDiagnostics = { seen.flags.append(false) }
        runtime.emit(.exportDiagnostics)
        XCTAssertEqual(seen.flags, [true, false])
        XCTAssertEqual(model.route, .content)
        XCTAssertNil(model.serverChoice)
    }

    /// The gate's hooks hear the state at once and after every change (sign-out
    /// included, which unmounts the content), and every cache clear.
    @MainActor
    func testGateHooksHearEveryStateAndCacheClear() {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        let model = SessionModel(runtime: runtime)
        let seen = SessionRouteRecorder()
        let stateSink = SessionStateRecorder()
        model.attach(SessionGateHooks(
            stateChanged: { state in stateSink.states.append(state) },
            clearCaches: { server, account in seen.flags.append(server == F.server && account == nil) }))
        runtime.publish(.ready(F.identity()))
        runtime.publish(.signedOut(server: F.server, reason: .signedOut))
        runtime.emit(.clearCaches(server: F.server, account: nil))
        XCTAssertEqual(stateSink.states, [.ready(F.identity()), .signedOut(server: F.server, reason: .signedOut)])
        XCTAssertEqual(seen.flags, [true])
        XCTAssertNil(model.content)
    }

    /// A return of the server is heard once each time, also when no state
    /// ever showed that it was away.
    @MainActor
    func testGateHooksHearEachReturnOfTheServerOnce() {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        runtime.restore()
        let model = SessionModel(runtime: runtime)
        let returns = SessionRouteRecorder()
        model.attach(SessionGateHooks(restored: { returns.flags.append(true) }))
        runtime.publish(.ready(F.identity()))
        XCTAssertEqual(returns.flags, [], "Nothing came back")
        runtime.restore()
        runtime.publish(.ready(F.identity()))
        XCTAssertEqual(returns.flags, [true])
        XCTAssertEqual(model.restorations, 2)
        runtime.restore()
        XCTAssertEqual(returns.flags, [true, true])
    }

    /// The authorized request seam goes through the runtime unchanged.
    @MainActor
    func testAuthorizedRequestsGoThroughTheRuntime() async throws {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        runtime.response = NativeResponse(status: 204)
        let model = SessionModel(runtime: runtime)
        let response = try await model.send(NativeRequest(path: "api/v1/users/me"))
        XCTAssertEqual(response.status, 204)
        XCTAssertEqual(runtime.calls, [.send("api/v1/users/me")])
        XCTAssertThrowsError(try model.openWebSocket(NativeWebSocketRequest(path: "api/v1/remote")))
    }
}
