import Foundation
import FerrexRemoteCoreFfi

/// A single reader and ordered writer for the login's existing remote endpoint.
/// A socket, its roster decoder and its clock are always retired together.
@MainActor
public final class WatchPartyLink {
    public typealias Dial = @MainActor (NativeWebSocketRequest) throws -> any WatchPartySocket
    public private(set) var run = UUID().uuidString.lowercased()
    private let dial: Dial
    private let now: @MainActor () -> UInt64
    private let identity: @MainActor () -> NativeSessionIdentity?
    public var receive: (@MainActor (PartyInput) -> Void)?
    public var roster: (@MainActor (DeviceKey?, [Device]) -> Void)?
    public var moveStatus: (@MainActor (DeviceKey, Status) -> Void)?
    /// What the server does, as far as somebody who watches has to know.
    public enum Server: Equatable { case restarting, answered(boot: String) }
    public var server: (@MainActor (Server) -> Void)?
    private var you: DeviceKey?
    private var state = WatchPartyLink.controllerState()
    private struct Move {
        let key: IntentKey
        let session: SessionId
        let destination: DeviceKey
        let submitted: UInt64
        var context: RemoteContext
        var wait: IntentWaitHandle
    }
    private struct Control {
        let key: IntentKey
        let context: RemoteContext
        let wait: IntentWaitHandle
    }
    private var controls: [String: Control] = [:]

    /// Controls apply to a single session and are never redelivered on a
    /// different connection. Record final receipts alongside Move receipts.
    public func control(_ session: SessionId, action: FerrexRemoteCoreFfi.Action) {
        guard moving == nil, let client, let you, controls.count < 32 else { return }
        let key = IntentKey(controller: you, id: UUID().uuidString.lowercased())
        let wait = IntentWaitHandle(context: client.context, key: key, intent: .control(session: session, action: action), submittedUs: now())
        guard let frame = wait.frame(context: client.context) else { return }
        controls[key.id] = Control(key: key, context: client.context, wait: wait)
        send(frame)
    }

    private func consumeControl(_ id: String, status: Status?) {
        guard let command = controls[id] else { return }
        let result = command.wait.consume(context: command.context, key: command.key, device: state, nowUs: now(), status: status)
        guard result.outcome != nil else { return }
        controls[id] = nil
        state = result.state
        if boot != nil { send(.state(state)) }
    }

    private var moving: Move?
    private var socket: (any WatchPartySocket)?
    private var client: RemoteClient?
    private var clock: RemoteClockHandle?
    private var boot: String?
    private var connection: UInt64 = 0
    private var reader: Task<Void, Never>?
    private var writer: Task<Void, Never>?
    private var outbound: AsyncStream<String>.Continuation?
    private var lastPong: UInt64 = 0
    private var lastPing: UInt64 = 0
    private var rtt: UInt64?
    private var backoff: UInt64 = 250_000
    private var retryAt: UInt64 = 0
    private var idleSince: UInt64?

    public init(now: @escaping @MainActor () -> UInt64, identity: @escaping @MainActor () -> NativeSessionIdentity?,
         dial: @escaping Dial) {
        self.now = now
        self.identity = identity
        self.dial = dial
    }

    public func estimate(_ time: UInt64) -> RemoteClockEstimate? {
        guard let client else { return nil }
        return clock?.estimate(context: client.context, clientUs: time)
    }

    /// Map the dated output and the tick in one call on this connection's
    /// clock. This follower publishes health only, never a device timeline.
    public func sample(observedUS: UInt64, nowUS: UInt64, positionUS: UInt64, ratePPM: Int32) -> RemoteSampleEstimate? {
        clock?.sample(sampledUs: observedUS, nowUs: nowUS, requestedUs: observedUS, positionUs: positionUS,
                      ratePpm: ratePPM, publishedAnchorUs: 0, publishedPositionUs: 0, publishedRatePpm: 0, shared: false)
    }

    private static func controllerState() -> DeviceState {
        DeviceState(name: "Ferrex on iOS", acceptsRemoteStart: false, background: false,
                    volumePpm: 1_000_000, session: nil, lastIntents: [])
    }

    /// An ordinary handoff between other screens uses the same operation and
    /// deadline across confirmation and a reconnect. A phone is never silently
    /// upgraded to an externally launchable renderer.
    public func move(_ session: SessionId, to destination: DeviceKey) {
        guard moving == nil, let client, let you, destination.accountId == you.accountId else { return }
        let key = IntentKey(controller: you, id: UUID().uuidString.lowercased())
        let submitted = now()
        let intent = Intent.move(session: session, to: destination, replace: false)
        let wait = IntentWaitHandle(context: client.context, key: key, intent: intent, submittedUs: submitted)
        moving = Move(key: key, session: session, destination: destination, submitted: submitted,
                      context: client.context, wait: wait)
        moveStatus?(destination, .accepted)
        if let frame = wait.frame(context: client.context) { send(frame) }
    }

    public func confirmMove() {
        consume(nil)
        guard var operation = moving, operation.context == client?.context, you != nil else { return }
        let intent = Intent.move(session: operation.session, to: operation.destination, replace: true)
        operation.wait = IntentWaitHandle(context: operation.context, key: operation.key,
                                          intent: intent, submittedUs: operation.submitted)
        moving = operation
        moveStatus?(operation.destination, .accepted)
        if let frame = operation.wait.frame(context: operation.context) { send(frame) }
    }

    public func cancelMove() { consume(.failed(reason: .superseded)) }

    private func consume(_ status: Status?) {
        guard let operation = moving else { return }
        let result = operation.wait.consume(context: operation.context, key: operation.key, device: state,
                                            nowUs: now(), status: status)
        guard let outcome = result.outcome else {
            if let status { moveStatus?(operation.destination, status) }
            return
        }
        moving = nil
        state = result.state
        if boot != nil { send(.state(state)) }
        switch outcome {
        case .done: moveStatus?(operation.destination, .done)
        case .failed(let reason): moveStatus?(operation.destination, .failed(reason: reason))
        }
    }

    public func pump(needed: Bool) {
        let time = now()
        if let moving, time >= (moving.wait.deadlineUs(context: moving.context) ?? time) {
            consume(nil)
        }
        for (id, command) in controls where time >= (command.wait.deadlineUs(context: command.context) ?? time) {
            consumeControl(id, status: nil)
        }
        if !needed && moving == nil && controls.isEmpty {
            // Allow an ordered Leave or Cancel to drain before releasing the link.
            if idleSince == nil { idleSince = time }
            if let idleSince, time >= idleSince + 2_000_000 { close() }
            return
        }
        idleSince = nil
        if socket == nil {
            if time >= retryAt, let user = identity() { connect(user, time: time) }
            return
        }
        if time > lastPong + 8_000_000 {
            lost(connection)
        } else if boot != nil && time >= lastPing + 1_000_000 {
            ping()
        }
    }

    public var connected: Bool { socket != nil }
    public func reset() {
        close()
        moving = nil
        state = Self.controllerState()
        run = UUID().uuidString.lowercased()
        idleSince = nil
        retryAt = 0
        backoff = 250_000
    }

    private func ping() {
        lastPing = now()
        send(.ping(c0: lastPing, rttUs: rtt))
    }

    public func send(_ frame: ClientFrame) {
        guard let outbound, let data = try? RemoteClient.encode(frame),
              case .enqueued = outbound.yield(String(decoding: data, as: UTF8.self)) else {
            // A dropped control is an uncertain connection. Never replay it
            // against a later room revision.
            socket?.close()
            return
        }
    }

    private func connect(_ user: NativeSessionIdentity, time: UInt64) {
        guard let account = UUID(uuidString: user.account) else { return }
        connection &+= 1
        let token = connection
        let channel: any WatchPartySocket
        do {
            channel = try dial(NativeWebSocketRequest(path: "/api/v1/remote", maximumMessageBytes: Int(remoteMessageLimit())))
        } catch {
            lost(token)
            return
        }
        let context = RemoteContext(server: user.server, account: account.uuidString.lowercased(),
                                    epoch: user.authority.epoch, connection: token)
        let key = DeviceKey(accountId: context.account, clientDeviceId: user.deviceID.uuidString.lowercased())
        let remote = RemoteClient(context: context, device: key)
        client = remote
        socket = channel
        lastPong = time
        let (stream, sink) = AsyncStream<String>.makeStream(bufferingPolicy: .bufferingOldest(64))
        outbound = sink
        writer = Task { @MainActor [weak self] in
            do {
                for await message in stream {
                    guard !Task.isCancelled, self?.connection == token else { return }
                    try await channel.send(.text(message))
                }
            } catch { self?.lost(token) }
        }
        reader = Task { @MainActor [weak self] in
            do {
                while !Task.isCancelled {
                    let data: Data
                    switch try await channel.receive() {
                    case .text(let value): data = Data(value.utf8)
                    case .binary(let bytes): data = bytes
                    }
                    guard let self, self.connection == token, !Task.isCancelled else { return }
                    if let update = try remote.receive(data, from: context) {
                        self.accept(update, from: context)
                    }
                }
            } catch { self?.lost(token) }
        }
        // Participation is opt-in. This endpoint does not accept arbitrary
        // remote launches, queue replacements or external volume commands.
        send(.hello(Hello(protocol: remoteProtocol(), partyVersion: groupControllerProtocol(), run: run, roles: [.controller], platform: "ios",
                          caps: Caps(video: true, audio: false), state: state)))
    }

    private func accept(_ update: RemoteUpdate, from context: RemoteContext) {
        switch update {
        case let .welcome(key, bootId, _, version):
            you = key
            boot = bootId
            clock = RemoteClockHandle(context: context, boot: bootId)
            backoff = 250_000
            ping()
            // A party that ends with the restart says so itself, right after this.
            server?(.answered(boot: bootId))
            receive?(.welcome(boot: bootId, version: version))
            roster?(key, [])
            if var operation = moving {
                guard operation.key.controller == key, operation.wait.reconnect(context: context),
                      let frame = operation.wait.frame(context: context) else {
                    moving = nil
                    moveStatus?(operation.destination, .failed(reason: .deviceOffline))
                    return
                }
                operation.context = context
                moving = operation
                send(frame)
            }
        case let .pong(c0, s1, s2):
            let time = now()
            guard let boot, c0 <= time, s1 <= s2,
                  clock?.observe(context: context, boot: boot, c0: c0, s1: s1, s2: s2, c3: time) == true else { return }
            lastPong = time
            rtt = time - c0 - min(time - c0, s2 - s1)
        case let .party(event): receive?(.received(event: event))
        case .error(let code):
            if code == .serverRestarting { server?(.restarting) }
            lost(context.connection)
        case let .rosterChanged(bootId, revision, total):
            guard let client, let you, bootId == boot else { return }
            var devices: [Device] = []
            while UInt64(devices.count) < total {
                guard let page = client.page(boot: bootId, revision: revision, offset: UInt64(devices.count)),
                      page.total == total, !page.devices.isEmpty else { return }
                devices.append(contentsOf: page.devices)
            }
            if let moving, devices.contains(where: {
                $0.key == moving.destination && $0.state.session?.id == moving.session &&
                $0.state.session?.rendering == .loading
            }) {
                moving.wait.loading(context: context, key: moving.key, nowUs: now())
            }
            roster?(you, devices)
        case let .intentStatus(id, status):
            if moving?.key.id == id { consume(status) }
            else { consumeControl(id, status: status) }
        case .command: break
        }
    }

    private func lost(_ token: UInt64) {
        guard token == connection else { return }
        close()
        retryAt = now() + backoff
        backoff = min(5_000_000, backoff * 2)
    }

    private func close() {
        let established = boot != nil
        connection &+= 1
        reader?.cancel()
        writer?.cancel()
        outbound?.finish()
        socket?.close()
        client?.close()
        clock?.invalidate()
        reader = nil
        writer = nil
        outbound = nil
        socket = nil
        client = nil
        clock = nil
        boot = nil
        for id in Array(controls.keys) { consumeControl(id, status: .failed(reason: .deviceOffline)) }
        rtt = nil
        you = nil
        if established {
            roster?(nil, [])
            receive?(.disconnected)
        }
    }
}

@MainActor
public protocol WatchPartySocket: AnyObject {
    func send(_ message: NativeWebSocketMessage) async throws
    func receive() async throws -> NativeWebSocketMessage
    func close()
}

#if os(iOS)
extension NativeWebSocket: WatchPartySocket {}
#endif
