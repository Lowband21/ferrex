#if os(iOS)
import AVFoundation
import Foundation
import MediaPlayer
import Network
import UIKit
import XCTest
@testable import FerrexFoundation

/// App state is never a loss of authority (Android-phone parity): resign
/// active, the background and the lock withdraw nothing; a suspension parks a
/// loaded item and dials a direct route again; a paused item is released when
/// the background grace ends. The production owner and the real Rust lifecycle
/// with controlled answers; media goes to a loopback listener that never
/// answers. Injected app events and an injected heartbeat gap are not evidence
/// of a physical suspension, lock screen or audio route.
@MainActor
final class NativeBackgroundLifecycleTests: XCTestCase {
    func testResignActiveBackgroundAndLockWithdrawNothing() {
        var events: [String] = []
        var revoked = 0
        let lifecycle = ApplicationLifecycle(revoke: { revoked += 1 }) { event in
            switch event {
            case .resumed: events.append("resumed")
            case .backgrounded: events.append("backgrounded")
            case .protectedDataUnavailable: events.append("locked")
            case .protectedDataAvailable: events.append("unlocked")
            }
        }
        lifecycle.start()
        defer { lifecycle.stop() }
        revoked = 0
        let center = NotificationCenter.default
        center.post(name: UIApplication.didBecomeActiveNotification, object: nil)
        lifecycle.setVerifiedReceptionLease(validUntilContinuousUS: HostClock.sample().continuousUS + 30_000_000)
        XCTAssertTrue(lifecycle.remoteReceptionAvailable)
        events.removeAll()
        center.post(name: UIApplication.willResignActiveNotification, object: nil) // Control Center, an alert
        XCTAssertEqual(events, [])
        XCTAssertFalse(lifecycle.remoteReceptionAvailable, "remote reception follows the active state")
        center.post(name: UIApplication.didBecomeActiveNotification, object: nil)
        XCTAssertEqual(events, ["resumed"])
        center.post(name: UIApplication.willResignActiveNotification, object: nil)
        center.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        center.post(name: UIApplication.protectedDataWillBecomeUnavailableNotification, object: nil)
        center.post(name: UIApplication.protectedDataDidBecomeAvailableNotification, object: nil)
        center.post(name: UIApplication.didBecomeActiveNotification, object: nil)
        XCTAssertEqual(events, ["resumed", "backgrounded", "locked", "unlocked", "resumed"])
        XCTAssertEqual(revoked, 0, "an app state change revoked")
    }

    func testBackgroundLockAndReturnKeepTheSessionWithoutReconnecting() async throws {
        let fixture = HintConnection()
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let lease = try XCTUnwrap(owner.lifetime)
        let driver = try XCTUnwrap(owner.driver)
        let verifications = fixture.api.count("api/v1/users/me/content-access")
        owner.applicationEvent(.backgrounded)
        owner.applicationEvent(.protectedDataUnavailable)
        try await settle()
        XCTAssertEqual(owner.session.state.identity, identity)
        XCTAssertTrue(owner.lifetime === lease, "the background withdrew native permits")
        XCTAssertTrue(owner.driver === driver)
        XCTAssertNotNil(fixture.profile, "the background retired the route")
        let response = try await owner.send(NativeRequest(path: "api/v1/probe")) // work continues in the background
        XCTAssertEqual(response.status, 200)
        owner.applicationEvent(.protectedDataAvailable)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
        try await settle()
        XCTAssertTrue(owner.driver === driver)
        XCTAssertTrue(owner.lifetime === lease)
        XCTAssertEqual(fixture.connects, 1, "returning reconnected")
        XCTAssertEqual(fixture.api.count("api/v1/users/me/content-access"), verifications,
                       "a quick return verified access again")
        // A return after the device slept verifies access again, on the same session.
        owner.applicationEvent(.backgrounded)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 60_000_000))
        try await eventually { fixture.api.count("api/v1/users/me/content-access") > verifications }
        try await eventually { owner.session.state.identity?.authority == identity.authority && owner.canBrowse }
        XCTAssertTrue(owner.lifetime === lease)
        XCTAssertEqual(fixture.connects, 1)
    }

    func testSuspensionRedialsADirectRouteAndKeepsTheLifecycle() async throws {
        let fixture = HintConnection()
        fixture.direct = true
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let driver = try XCTUnwrap(owner.driver)
        let lease = try XCTUnwrap(owner.lifetime)
        let logins = fixture.api.logins.count
        owner.applicationEvent(.backgrounded)
        owner.wake()
        try await settle()
        XCTAssertEqual(fixture.connects, 1, "a running heartbeat is not a suspension")
        owner.lastBeat = beat(secondsAgo: 10) // the heartbeat stopped: the process was suspended
        owner.wake()
        try await eventually { fixture.connects == 2 && owner.canBrowse }
        XCTAssertTrue(owner.driver === driver, "the lifecycle was restarted")
        XCTAssertFalse(lease.isCurrent, "permits bound to the old route survived it")
        XCTAssertFalse(owner.lifetime === lease)
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
        XCTAssertEqual(fixture.api.logins.count, logins, "a redial signed in again")
        let response = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(response.status, 200)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
    }

    func testFailedRedialIsDialedAgainWhenThePathReturns() async throws {
        let fixture = HintConnection()
        fixture.direct = true
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let driver = try XCTUnwrap(owner.driver)
        let identity = try XCTUnwrap(owner.session.state.identity)
        owner.applicationEvent(.backgrounded)
        fixture.failingDials = 1 // no network yet when the process wakes
        owner.lastBeat = beat(secondsAgo: 10)
        owner.wake()
        try await eventually { fixture.connects == 2 && fixture.profile == nil }
        try await settle()
        XCTAssertFalse(owner.canBrowse, "permits survived the retired route")
        XCTAssertTrue(owner.driver === driver)
        owner.wake() // a heartbeat alone does not hammer a missing network
        try await settle()
        XCTAssertEqual(fixture.connects, 2)
        owner.networkChanged(.changed) // the path returns
        try await eventually { fixture.connects == 3 && owner.canBrowse }
        XCTAssertTrue(owner.driver === driver, "the lifecycle was restarted")
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
    }

    func testForegroundRecoveryDialsAgainEvenWhenTheSameNetworkStaysUp() async throws {
        let fixture = HintConnection()
        fixture.direct = true
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let driver = try XCTUnwrap(owner.driver)
        let identity = try XCTUnwrap(owner.session.state.identity)
        let old = try XCTUnwrap(owner.lifetime)
        let logins = fixture.api.logins.count
        owner.applicationEvent(.backgrounded)
        owner.lastBeat = beat(secondsAgo: 10)
        fixture.failingDials = 2
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
        try await eventually {
            if case .failed(.unavailable) = owner.session.state { return true }
            return false
        }
        XCTAssertFalse(old.isCurrent)
        XCTAssertFalse(owner.canBrowse)
        // No path change, playback command or second foreground event.
        try await eventually { fixture.connects == 4 && owner.canBrowse && owner.session.state.identity != nil }
        XCTAssertTrue(owner.driver === driver)
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
        XCTAssertEqual(fixture.api.logins.count, logins)
        let response = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(response.status, 200)
    }

    func testIdentityRefusalDuringWakeEndsTheSessionInsteadOfRetrying() async throws {
        let fixture = HintConnection()
        fixture.direct = true
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let old = try XCTUnwrap(owner.lifetime)
        owner.applicationEvent(.backgrounded)
        owner.lastBeat = beat(secondsAgo: 10)
        fixture.failingDials = 1
        fixture.dialFailure = .identityMismatch
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
        try await eventually { owner.session.state == .failed(.connection(.identityMismatch)) }
        owner.networkChanged(.unavailable)
        owner.networkChanged(.changed)
        owner.applicationEvent(.backgrounded)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
        try await settle()
        XCTAssertEqual(owner.session.state, .failed(.connection(.identityMismatch)))
        XCTAssertEqual(fixture.connects, 2)
        XCTAssertFalse(old.isCurrent)
        XCTAssertFalse(owner.canBrowse)
        XCTAssertNil(owner.driver)
        XCTAssertNil(fixture.profile)
    }

    func testSuspensionOnADirectRouteOffersTheParkedItemAgainAfterTheRedial() async throws {
        let origin = try SilentMediaOrigin()
        let port = try await origin.start()
        defer { origin.stop() }
        let fixture = HintConnection()
        fixture.direct = true
        fixture.mediaPort = port
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        try await owner.browse()
        try await owner.play(XCTUnwrap(owner.items.first))
        owner.pause()
        owner.applicationEvent(.backgrounded)
        owner.lastBeat = beat(secondsAgo: 10)
        owner.wake()
        try await eventually { fixture.connects == 2 && owner.canBrowse }
        XCTAssertEqual(owner.playbackStop, .parked)
        let info = try XCTUnwrap(MPNowPlayingInfoCenter.default().nowPlayingInfo, "the redial lost the lock-screen item")
        XCTAssertEqual(info[MPMediaItemPropertyTitle] as? String, "Fixture movie")
        XCTAssertEqual(info[MPNowPlayingInfoPropertyPlaybackRate] as? Double, 0)
        let tickets = fixture.tickets
        owner.resume()
        try await eventually { fixture.tickets == tickets + 1 && owner.player.currentItem != nil }
        XCTAssertNil(owner.playbackStop)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
    }

    func testSuspensionParksAPausedItemThatPlayLoadsAgain() async throws {
        let origin = try SilentMediaOrigin()
        let port = try await origin.start()
        defer { origin.stop() }
        let fixture = HintConnection()
        fixture.mediaPort = port
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let lease = try XCTUnwrap(owner.lifetime)
        try await owner.browse()
        let item = try XCTUnwrap(owner.items.first)
        try await owner.play(item)
        owner.pause()
        owner.applicationEvent(.backgrounded)
        XCTAssertNotNil(owner.pausedSinceUS, "the paused grace did not start")
        owner.lastBeat = beat(secondsAgo: 10)
        owner.wake()
        XCTAssertEqual(owner.playbackStop, .parked)
        XCTAssertNil(owner.player.currentItem)
        XCTAssertTrue(owner.lifetime === lease, "parking withdrew the session's permits")
        let info = try XCTUnwrap(MPNowPlayingInfoCenter.default().nowPlayingInfo, "the lock screen lost the item")
        XCTAssertEqual(info[MPMediaItemPropertyTitle] as? String, "Fixture movie")
        XCTAssertEqual(info[MPNowPlayingInfoPropertyPlaybackRate] as? Double, 0)
        let tickets = fixture.tickets
        owner.resume() // Play, as the lock screen sends it
        try await eventually { fixture.tickets == tickets + 1 && owner.player.currentItem != nil }
        XCTAssertNil(owner.playbackStop)
        XCTAssertTrue(owner.lifetime === lease)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
        XCTAssertNil(owner.pausedSinceUS)
    }

    func testPausedItemIsReleasedWhenTheBackgroundGraceEnds() async throws {
        let origin = try SilentMediaOrigin()
        let port = try await origin.start()
        defer { origin.stop() }
        let fixture = HintConnection()
        fixture.mediaPort = port
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let lease = try XCTUnwrap(owner.lifetime)
        try await owner.browse()
        try await owner.play(XCTUnwrap(owner.items.first))
        owner.pause()
        owner.applicationEvent(.backgrounded)
        XCTAssertNotNil(owner.pausedSinceUS)
        owner.wake()
        XCTAssertNil(owner.playbackStop, "released before the grace ended")
        XCTAssertNotNil(owner.player.currentItem)
        owner.pausedGrace = 0 // the ten minutes have passed
        owner.wake()
        XCTAssertEqual(owner.playbackStop, .pausedTooLong)
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNil(MPNowPlayingInfoCenter.default().nowPlayingInfo)
        XCTAssertTrue(owner.lifetime === lease, "releasing the item withdrew the session's permits")
        XCTAssertTrue(owner.canBrowse)
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
        XCTAssertNotNil(owner.session.state.identity)
    }

    func testProxyChangeStopsOnlyDirectRouteMedia() async throws {
        let origin = try SilentMediaOrigin()
        let port = try await origin.start()
        defer { origin.stop() }
        let fixture = HintConnection()
        fixture.mediaPort = port
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        try await owner.browse()
        let item = try XCTUnwrap(owner.items.first)
        try await owner.play(item)
        owner.proxyChanged(enabled: true) // HTTPS media goes to the server over TLS
        XCTAssertNil(owner.playbackStop)
        XCTAssertNotNil(owner.player.currentItem)
        owner.stop()

        let direct = HintConnection()
        direct.direct = true
        direct.mediaPort = port
        let isolated = try await signedIn(direct)
        defer { isolated.stop() }
        let identity = try XCTUnwrap(isolated.session.state.identity)
        let lease = try XCTUnwrap(isolated.lifetime)
        try await isolated.browse()
        try await isolated.play(XCTUnwrap(isolated.items.first))
        isolated.proxyChanged(enabled: false)
        XCTAssertNil(isolated.playbackStop)
        isolated.proxyChanged(enabled: true) // the loopback capability must not reach a proxy
        XCTAssertEqual(isolated.playbackStop, .proxyIsolation)
        XCTAssertNil(isolated.player.currentItem)
        XCTAssertEqual(isolated.session.state.identity, identity, "a proxy change ended the session")
        XCTAssertTrue(isolated.lifetime === lease)
        XCTAssertNotNil(direct.profile, "a proxy change retired the proxy-free route")
    }

    func testTheAppAndPlayerAreConfiguredForBackgroundAudio() {
        XCTAssertEqual(Bundle.main.object(forInfoDictionaryKey: "UIBackgroundModes") as? [String], ["audio"])
        let player = AVPlayer()
        _ = CookiePlaybackTransport(player: player)
        XCTAssertEqual(player.audiovisualBackgroundPlaybackPolicy, .continuesIfPossible)
    }

    // MARK: - Helpers

    private func signedIn(_ fixture: HintConnection) async throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
        return owner
    }
    /// A heartbeat sample from `seconds` ago, as if the heartbeat had not run since.
    private func beat(secondsAgo seconds: UInt64) -> HostClockSample {
        let now = HostClock.sample()
        let gap = seconds * 1_000_000
        return HostClockSample(continuousUS: now.continuousUS - min(gap, now.continuousUS),
                               awakeUS: now.awakeUS - min(gap, now.awakeUS),
                               unixMS: now.unixMS - Int64(seconds) * 1_000)
    }
    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<250 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled background transition did not complete")
        throw NativeRequestError.stale
    }
    private func settle() async throws {
        for _ in 0..<10 { await Task.yield() }
        try await Task.sleep(for: .milliseconds(150))
    }
}

/// Accepts loopback connections and never answers: an item pointed at it stays
/// loading for the whole test, without failing and without leaving the device.
private final class SilentMediaOrigin: @unchecked Sendable {
    enum Failure: Error { case setup }
    private final class State: @unchecked Sendable {
        private let lock = NSLock()
        private var ready = false
        private var failed = false
        private var connections: [NWConnection] = []
        func update(ready: Bool? = nil, failed: Bool? = nil) {
            lock.withLock {
                if let ready { self.ready = ready }
                if let failed { self.failed = failed }
            }
        }
        func add(_ connection: NWConnection) { lock.withLock { connections.append(connection) } }
        var snapshot: (ready: Bool, failed: Bool) { lock.withLock { (ready, failed) } }
        func drain() -> [NWConnection] {
            lock.withLock {
                let active = connections
                connections.removeAll()
                return active
            }
        }
    }
    private let listener: NWListener
    private let queue = DispatchQueue(label: "org.ferrex.tests.silent-media")
    private let state = State()

    init() throws {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
    }

    func start() async throws -> UInt16 {
        let state = self.state
        let queue = self.queue
        listener.stateUpdateHandler = { update in
            switch update {
            case .ready: state.update(ready: true)
            case .failed: state.update(failed: true)
            default: break
            }
        }
        listener.newConnectionHandler = { connection in
            state.add(connection)
            connection.start(queue: queue) // accepted, and never answered
        }
        listener.start(queue: queue)
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while ContinuousClock.now < deadline {
            let snapshot = state.snapshot
            if snapshot.failed { throw Failure.setup }
            if snapshot.ready, let port = listener.port { return port.rawValue }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw Failure.setup
    }

    func stop() {
        listener.cancel()
        state.drain().forEach { $0.cancel() }
    }
}
#endif
