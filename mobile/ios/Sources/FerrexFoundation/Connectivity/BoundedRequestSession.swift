// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation

/// `DirectConnectionHost`'s request session. Its delegate refuses redirects
/// and collects each answer in memory, up to the byte limit of its request.
///
/// An answer over the limit is refused (`DirectConnectionHost.Failure.tooLarge`)
/// as soon as that is known, and its task is cancelled, so the rest of it is
/// never downloaded:
/// - from its `Content-Length`, as soon as its headers arrive. (URLSession
///   holds an untyped answer's headers back until it has sniffed the first
///   bytes of its body; the server types its answers.) Only an answer that
///   carries a body without a content coding is judged this way: the
///   length on a HEAD, 1xx, 204 or 304 answer describes a body it does not
///   carry, and on a coded answer it counts the coded bytes, not the ones
///   delivered.
/// - while streaming, once the bytes delivered pass the limit, whatever the
///   header said: it can be absent, understate the body or count coded bytes.
///
/// While the server is away, a proxy in front of it answers in its place, and
/// so does the direct route's own bridge. That is no answer (`.unavailable`).
final class BoundedRequestSession: @unchecked Sendable {
    private let session: URLSession
    private let transfers: BoundedTransfers

    init(configuration: URLSessionConfiguration) {
        let transfers = BoundedTransfers()
        self.transfers = transfers
        session = URLSession(configuration: configuration, delegate: transfers, delegateQueue: nil)
    }

    /// Cancels every transfer; the session starts no more.
    func invalidateAndCancel() {
        transfers.close()
        session.invalidateAndCancel()
    }

    /// The answer to `request`: status, headers (names lowercased) and body.
    /// An answer over `limit` bytes (nil: no limit) throws `.tooLarge`, and one
    /// that is not HTTP or not the server's throws `.unavailable`. Anything
    /// else that ends the transfer throws its own error, a `URLError`:
    /// cancelling the calling task cancels the transfer
    /// (`URLError.cancelled`), as does invalidating the session, which also
    /// refuses requests that come after it.
    func load(_ request: URLRequest, limit: Int?) async throws -> NativeExchange {
        let id = UUID()
        let judgesLength = request.httpMethod?.uppercased() != "HEAD"
        let session = self.session
        let transfers = self.transfers
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<NativeExchange, any Error>) in
                transfers.start(id, request, in: session, limit: limit, judgesLength: judgesLength,
                                continuation: continuation)
                // A cancellation that came before `start` had nothing to cancel.
                if Task.isCancelled { transfers.cancel(id) }
            }
        } onCancel: {
            transfers.cancel(id)
        }
    }
}

/// The in-flight transfers of one session, by task. Delegate callbacks arrive
/// on the session's serial queue; `start`, `cancel` and `close` from callers.
private final class BoundedTransfers: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private final class Transfer {
        let id: UUID
        let task: URLSessionDataTask
        let limit: Int?
        let judgesLength: Bool
        let continuation: CheckedContinuation<NativeExchange, any Error>
        var status: Int?
        var headers: [String: String] = [:]
        var body = Data()

        init(id: UUID, task: URLSessionDataTask, limit: Int?, judgesLength: Bool,
             continuation: CheckedContinuation<NativeExchange, any Error>) {
            self.id = id
            self.task = task
            self.limit = limit
            self.judgesLength = judgesLength
            self.continuation = continuation
        }
    }

    private let lock = NSLock()
    private var transfers: [ObjectIdentifier: Transfer] = [:]
    private var closed = false

    /// Creates, registers and resumes the task under one lock, so neither a
    /// callback nor an invalidation can come between them: `close` runs either
    /// before the task exists or once it is running. (`resume` does not call
    /// the delegate synchronously.) After `close` no task is created (the
    /// session may already be invalid).
    func start(_ id: UUID, _ request: URLRequest, in session: URLSession, limit: Int?, judgesLength: Bool,
               continuation: CheckedContinuation<NativeExchange, any Error>) {
        let started = lock.withLock { () -> Bool in
            guard !closed else { return false }
            let task = session.dataTask(with: request)
            transfers[ObjectIdentifier(task)] = Transfer(id: id, task: task, limit: limit, judgesLength: judgesLength,
                                                         continuation: continuation)
            task.resume()
            return true
        }
        if !started { continuation.resume(throwing: URLError(.cancelled)) }
    }

    func close() { lock.withLock { closed = true } }

    /// The task's completion (`URLError.cancelled`) ends the transfer.
    func cancel(_ id: UUID) {
        lock.withLock { transfers.values.first { $0.id == id }?.task }?.cancel()
    }

    /// The body length an answer announces, or -1 when it announces none that
    /// will be delivered.
    private static func announcedLength(of response: HTTPURLResponse) -> Int64 {
        let status = response.statusCode
        guard !(100..<200).contains(status), status != 204, status != 304 else { return -1 }
        if let coding = response.value(forHTTPHeaderField: "Content-Encoding"),
           coding.trimmingCharacters(in: .whitespaces).lowercased() != "identity" {
            return -1
        }
        let field = response.value(forHTTPHeaderField: "Content-Length")
            .flatMap { Int64($0.trimmingCharacters(in: .whitespaces)) } ?? -1
        return max(response.expectedContentLength, field)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void) {
        let key = ObjectIdentifier(dataTask)
        let refusal = lock.withLock { () -> (Transfer, DirectConnectionHost.Failure)? in
            guard let transfer = transfers[key] else { return nil }
            guard let http = response as? HTTPURLResponse else {
                transfers[key] = nil
                return (transfer, .unavailable)
            }
            // Our server names its run in every answer, also where it refuses.
            if (502...504).contains(http.statusCode), http.value(forHTTPHeaderField: "X-Ferrex-Boot") == nil {
                transfers[key] = nil
                return (transfer, .unavailable)
            }
            if let limit = transfer.limit, transfer.judgesLength, Self.announcedLength(of: http) > Int64(limit) {
                transfers[key] = nil
                return (transfer, .tooLarge)
            }
            var fields: [String: String] = [:]
            for (name, value) in http.allHeaderFields {
                if let name = name as? String { fields[name.lowercased()] = "\(value)" }
            }
            transfer.status = http.statusCode
            transfer.headers = fields
            return nil
        }
        guard let refusal else {
            completionHandler(.allow)
            return
        }
        completionHandler(.cancel)
        refusal.0.continuation.resume(throwing: refusal.1)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        let key = ObjectIdentifier(dataTask)
        let refused = lock.withLock { () -> Transfer? in
            guard let transfer = transfers[key] else { return nil }
            if let limit = transfer.limit, data.count > limit - transfer.body.count {
                transfers[key] = nil
                transfer.body = Data()
                return transfer
            }
            transfer.body.append(data)
            return nil
        }
        guard let refused else { return }
        dataTask.cancel()
        refused.continuation.resume(throwing: DirectConnectionHost.Failure.tooLarge)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let transfer = lock.withLock({ transfers.removeValue(forKey: ObjectIdentifier(task)) }) else { return }
        if let error {
            transfer.continuation.resume(throwing: error)
        } else if let status = transfer.status {
            transfer.continuation.resume(returning: NativeExchange(body: transfer.body, status: status,
                                                                   headers: transfer.headers))
        } else {
            transfer.continuation.resume(throwing: DirectConnectionHost.Failure.unavailable)
        }
    }
}
#endif
