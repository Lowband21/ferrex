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

    public func pump(needed: Bool) {
        let time = now()
        if !needed {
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
        let state = DeviceState(name: "Ferrex on iOS", acceptsRemoteStart: false, background: false,
                                volumePpm: 1_000_000, session: nil, lastIntents: [])
        send(.hello(Hello(protocol: remoteProtocol(), partyVersion: 2, run: run, roles: [.controller], platform: "ios",
                          caps: Caps(video: true, audio: false), state: state)))
    }

    private func accept(_ update: RemoteUpdate, from context: RemoteContext) {
        switch update {
        case let .welcome(_, bootId, _, version):
            boot = bootId
            clock = RemoteClockHandle(context: context, boot: bootId)
            backoff = 250_000
            ping()
            receive?(.welcome(boot: bootId, version: version))
        case let .pong(c0, s1, s2):
            let time = now()
            guard let boot, c0 <= time, s1 <= s2,
                  clock?.observe(context: context, boot: boot, c0: c0, s1: s1, s2: s2, c3: time) == true else { return }
            lastPong = time
            rtt = time - c0 - min(time - c0, s2 - s1)
        case let .party(event): receive?(.received(event: event))
        case .error: lost(context.connection)
        case .command, .intentStatus, .rosterChanged: break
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
        rtt = nil
        if established { receive?(.disconnected) }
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
