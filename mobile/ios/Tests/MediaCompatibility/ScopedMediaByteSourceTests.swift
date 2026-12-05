#if os(Linux)
import Foundation
import FoundationNetworking
import XCTest
@testable import FerrexFoundation

/// Real loopback HTTP checks, supplemental to Apple URLSession acceptance.
final class ScopedMediaByteSourceTests: XCTestCase {
    private var server: Process!
    private var port = 0
    private let media = UUID()
    override func setUpWithError() throws {
        let pipe = Pipe()
        server = Process()
        server.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        server.arguments = ["python3", "-u", "-c", #"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import re,time
class Handler(BaseHTTPRequestHandler):
 def log_message(self,*args): pass
 def do_GET(self):
  if 'ferrex_playback_v1=fp1.' not in self.headers.get('Cookie',''):
   self.send_error(403);return
  mode=self.path.split('/')[2]
  if mode=='redirect':
   self.send_response(302);self.send_header('Location','http://127.0.0.1:1/stolen');self.end_headers();return
  if mode=='slow': time.sleep(3)
  first,last=map(int,re.fullmatch(r'bytes=(\d+)-(\d+)',self.headers['Range']).groups())
  size=3*1024*1024;last=min(last,size-1)
  self.send_response(200 if mode=='full' else 206)
  self.send_header('Content-Range',f'bytes {first}-{last}/{size}')
  self.send_header('Content-Length',str(last-first+1))
  self.send_header('ETag','"changed"' if mode=='changed' and first else '"fixed"')
  self.end_headers()
  try:self.wfile.write(bytes(i%251 for i in range(first,last+1)))
  except (BrokenPipeError,ConnectionResetError):pass
server=ThreadingHTTPServer(('127.0.0.1',0),Handler)
print(server.server_port,flush=True)
server.serve_forever()
"""#]
        server.standardOutput = pipe
        server.standardError = FileHandle.nullDevice
        try server.run()
        var line = Data()
        while let byte = try pipe.fileHandleForReading.read(upToCount: 1), !byte.isEmpty, byte != Data([10]) { line.append(byte) }
        port = try XCTUnwrap(Int(String(decoding: line, as: UTF8.self)))
    }
    override func tearDown() { server?.terminate(); server?.waitUntilExit() }
    private func lease(_ mode: String, seconds: Int = 60) throws -> PlaybackCookieLease {
        let token = "fp1.\(media.uuidString.lowercased()).\(UUID().uuidString.lowercased())." + String(repeating: "A", count: 43)
        let json = try JSONSerialization.data(withJSONObject: ["access_token": token, "expires_in": seconds,
            "transport": "cookie_v1", "cookie_name": "ferrex_playback_v1"])
        let ticket = try JSONDecoder().decode(PlaybackCookieTicket.self, from: json)
        let url = try XCTUnwrap(URL(string: "http://127.0.0.1:\(port)/__ferrex_connect/\(mode)/api/v1/stream/\(media.uuidString.lowercased())"))
        return try PlaybackCookieLease(ticket: ticket, mediaID: media, url: url, requestStartedAt: Date(), elapsed: .zero)
    }
    func testBoundedRangeSeekCookieAndRenewal() throws {
        let source = try ScopedMediaByteSource(lease: lease("good"), validUntil: ContinuousClock.now.advanced(by: .seconds(60)), authorization: { true })
        defer { source.invalidate() }
        XCTAssertEqual(try source.read(offset: 0, count: 8), Data(0..<8))
        XCTAssertEqual(try source.read(offset: 2_000_000, count: 4), Data((2_000_000..<2_000_004).map { UInt8($0 % 251) }))
        XCTAssertEqual(try source.read(offset: 3, count: 2), Data([3, 4]))
        try source.renew(lease: lease("good"), validUntil: ContinuousClock.now.advanced(by: .seconds(60)))
        XCTAssertThrowsError(try source.renew(lease: lease("other"), validUntil: ContinuousClock.now.advanced(by: .seconds(60))))
        source.invalidate()
        XCTAssertThrowsError(try source.read(offset: 3, count: 2))
    }
    func testNoFullResponseRedirectOrChangedObjectCanEnterDecoder() throws {
        for mode in ["full", "redirect"] {
            let source = try ScopedMediaByteSource(lease: lease(mode), validUntil: ContinuousClock.now.advanced(by: .seconds(60)), authorization: { true })
            defer { source.invalidate() }
            XCTAssertThrowsError(try source.read(offset: 0, count: 8), mode)
        }
        let source = try ScopedMediaByteSource(lease: lease("changed"), validUntil: ContinuousClock.now.advanced(by: .seconds(60)), authorization: { true })
        defer { source.invalidate() }
        XCTAssertEqual(try source.read(offset: 0, count: 4), Data([0, 1, 2, 3]))
        XCTAssertThrowsError(try source.read(offset: 2_000_000, count: 4))
    }
    func testOwnerFenceDeniesCachedBytesBeforeTransportTeardown() throws {
        final class Fence: @unchecked Sendable {
            private let lock = NSLock()
            private var current = true
            var valid: Bool { lock.withLock { current } }
            func revoke() { lock.withLock { current = false } }
        }
        let fence = Fence()
        let source = try ScopedMediaByteSource(lease: lease("good"), validUntil: ContinuousClock.now.advanced(by: .seconds(60)), authorization: { fence.valid })
        defer { source.invalidate() }
        XCTAssertEqual(try source.read(offset: 0, count: 4), Data([0, 1, 2, 3]))
        fence.revoke()
        // The owner revokes its lifetime first. Even before the engine hook
        // closes this source, cached bytes and renewal must already be denied.
        XCTAssertThrowsError(try source.read(offset: 1, count: 2))
        XCTAssertThrowsError(try source.renew(lease: lease("good"), validUntil: ContinuousClock.now.advanced(by: .seconds(60))))
    }
    func testInvalidationCancelsAnInFlightRealHTTPRead() throws {
        let source = try ScopedMediaByteSource(lease: lease("slow"), validUntil: ContinuousClock.now.advanced(by: .seconds(60)), authorization: { true })
        let completed = expectation(description: "read cancelled")
        DispatchQueue.global().async {
            do { _ = try source.read(offset: 0, count: 4); XCTFail("revoked read returned bytes") }
            catch { /* Expected cancellation from the real HTTP operation. */ }
            completed.fulfill()
        }
        Thread.sleep(forTimeInterval: 0.1)
        source.invalidate()
        wait(for: [completed], timeout: 1)
    }
}
#endif
