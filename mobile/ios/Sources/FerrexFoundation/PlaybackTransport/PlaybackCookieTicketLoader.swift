import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Ticket acquisition only. The identity adapter supplies a newly authorized
/// request on every invocation; this object never retains account credentials.
/// URLSession cancellation propagates from the owning task. Redirects, shared
/// cookies, credential persistence, HTTP caches and system proxies are disabled.
public enum PlaybackCookieTicketLoader {
    public static func load(authorizedRequest: URLRequest, streamURL: URL) async throws -> PlaybackCookieTicket {
        let request = try validatedRequest(authorizedRequest, streamURL: streamURL)
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        configuration.connectionProxyDictionary = [:]
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.timeoutIntervalForRequest = 15
        configuration.timeoutIntervalForResource = 20
        let session = URLSession(configuration: configuration, delegate: RefuseRedirects(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        do {
            let (data, response) = try await session.data(for: request)
            try Task.checkCancellation()
            guard let response = response as? HTTPURLResponse, response.statusCode == 200,
                  response.url == request.url, data.count <= 128 * 1024
            else { throw PlaybackTransportError.renewalFailed }
            let envelope = try JSONDecoder().decode(Envelope.self, from: data)
            guard envelope.status == "success", let ticket = envelope.data else { throw PlaybackTransportError.invalidTicket }
            return ticket
        } catch {
            // URLSession's error descriptions can contain the bridge capability.
            throw PlaybackTransportError.renewalFailed
        }
    }

    static func validatedRequest(_ supplied: URLRequest, streamURL: URL) throws -> URLRequest {
        guard let source = URLComponents(url: streamURL, resolvingAgainstBaseURL: false),
              let targetURL = supplied.url,
              let target = URLComponents(url: targetURL, resolvingAgainstBaseURL: false),
              source.scheme == "https" || (source.scheme == "http" && source.host == "127.0.0.1" && source.port != nil && source.path.hasPrefix("/__ferrex_connect/")),
              target.scheme == source.scheme, target.host == source.host, target.port == source.port,
              source.user == nil, source.password == nil, source.fragment == nil,
              target.user == nil, target.password == nil, target.fragment == nil,
              target.percentEncodedPath == source.percentEncodedPath + "/ticket",
              target.queryItems == [URLQueryItem(name: "transport", value: "cookie_v1")],
              supplied.httpMethod == "GET", supplied.httpBody == nil, supplied.httpBodyStream == nil,
              supplied.value(forHTTPHeaderField: "Cookie") == nil,
              supplied.value(forHTTPHeaderField: "Authorization")?.hasPrefix("Bearer ") == true
        else { throw PlaybackTransportError.invalidEndpoint }
        // Copy only the required authorization into a fresh request. In particular
        // reject inherited proxy credentials, Referer or nonstandard auth headers.
        var request = URLRequest(url: targetURL, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        request.httpMethod = "GET"
        request.setValue(supplied.value(forHTTPHeaderField: "Authorization"), forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        request.httpShouldHandleCookies = false
        return request
    }

    private struct Envelope: Decodable {
        let status: String
        let data: PlaybackCookieTicket?
    }

    private final class RefuseRedirects: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask,
                        willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest,
                        completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }
}
