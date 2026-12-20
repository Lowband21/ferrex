#if os(Linux)
import Foundation
import FoundationNetworking
import XCTest
@testable import FerrexFoundation

/// Real loopback HTTP checks, supplemental to Apple URLSession acceptance.
final class ScopedMediaByteSourceTests: XCTestCase {
    private var server: Process!
    private var port = 0
    private var release: Pipe!
    private let media = UUID()
    override func setUpWithError() throws {
        let pipe = Pipe()
        server = Process()
        release = Pipe()
        server.standardInput = release
        server.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        server.arguments = ["python3", "-u", "-c", #"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import re,time,sys,threading
arrived=threading.Event()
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
  size=3*1024*1024
  if mode=='reserve':
   size=64*1024*1024
   block=first//1048576
   # One delayed range. Let it through only when five more blocks
   # have been requested. The decoder cannot advance past it.
   if block==22 and not arrived.wait(3):
    self.send_error(503);return
   if block==27: arrived.set()
  if mode=='overlap':
   size=12*1024**3
   block=first//1048576
   if first and self.headers.get('If-Range')!='"fixed"':
    self.send_error(412);return
   # Range one cannot complete until the next request is in flight.
   if block==1 and not arrived.wait(2):
    self.send_error(503);return
   if block==2:
    if first%1048576: # This range is already in flight. No second fetch.
     self.send_error(409);return
    arrived.set()
   if block in (3,4): time.sleep(3)
   if block==9*1024+1 and first%1048576==0: last=first+4095
  last=min(last,size-1)
  if mode=='replacement' and first:
   if self.headers.get('If-Range')!='"fixed"':
    self.send_error(412);return
   if first>=2*1024*1024:
    # A same-sized replacement no longer satisfies the old strong tag.
    self.send_response(200)
    self.send_header('Content-Length',str(size))
    self.send_header('ETag','"replacement"')
    self.end_headers()
    try: self.wfile.write(bytes([222])*size)
    except (BrokenPipeError,ConnectionResetError):pass
    return
  self.send_response(200 if mode=='full' else 206)
  self.send_header('Content-Range',f'bytes {first}-{last}/{size}')
  self.send_header('Content-Length',str(last-first+1))
  self.send_header('ETag','"changed"' if mode=='changed' and first else '"fixed"')
  self.end_headers()
  try:
   if mode in ('overlap','reserve'):
    if mode=='overlap' and block==2:
     self.wfile.write(bytes(4096)+bytes([2])*(last-first+1-4096))
     return
    self.wfile.write(bytes([block%251])*(last-first+1))
    return
   if mode == 'cut':
    self.wfile.write(bytes.fromhex('1a45dfa3')+bytes(4092))
    self.wfile.flush()
    return
   if mode == 'sniff':
    if first != 0 or last != 1024*1024-1: return
    self.wfile.write(bytes.fromhex('1a45dfa3')+bytes(4092))
    self.wfile.flush()
    sys.stdin.buffer.read(1)
    self.wfile.write(bytes([42])*(last+1-4096))
   else: self.wfile.write(bytes(i%251 for i in range(first,last+1)))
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

    func testSequentialRangesOverlapButASeekDoesNotQueueBehindOldReads() throws {
        let fence = Fence()
        let source = try ScopedMediaByteSource(lease: lease("overlap"), validUntil: .now.advanced(by: .seconds(60)),
                                               authorization: { fence.valid })
        defer { source.invalidate() }
        let block: UInt64 = 1_048_576
        XCTAssertEqual(try source.read(offset: 0, count: 4096), Data(repeating: 0, count: 4096))
        XCTAssertEqual(try source.read(offset: 4096, count: 8), Data(repeating: 0, count: 8))
        XCTAssertEqual(try source.read(offset: block, count: 8), Data(repeating: 1, count: 8))
        XCTAssertEqual(try source.read(offset: block * 2 + 4092, count: 8), Data([0, 0, 0, 0, 2, 2, 2, 2]))
        let far: UInt64 = 9 * 1024
        let start = ContinuousClock.now
        XCTAssertEqual(try source.read(offset: block * far, count: 8), Data(repeating: UInt8(far % 251), count: 8))
        XCTAssertLessThan(start.duration(to: .now), .seconds(2))
        _ = try source.read(offset: block * far + 8, count: 8)
        // A valid capped response for the next block stops before
        // the requested offset. The decoder still gets its exact byte.
        let skipped = block * (far + 1) + 8192
        XCTAssertEqual(try source.read(offset: skipped, count: 8), Data(repeating: UInt8((far + 1) % 251), count: 8))
        _ = try source.read(offset: skipped + 8, count: 8)
        fence.revoke()
        XCTAssertThrowsError(try source.read(offset: skipped + block, count: 8)) {
            XCTAssertEqual($0 as? LocalMediaError, .revoked)
        }
    }

    func testSustainedReadsBuildAReserveAndSurviveMemoryPressure() throws {
        let source = try ScopedMediaByteSource(lease: lease("reserve"), validUntil: .now.advanced(by: .seconds(60)),
                                               authorization: { true })
        defer { source.invalidate() }
        for index in 0..<32 {
            let data = try source.read(offset: UInt64(index) * 1_048_576, count: 1_048_576)
            XCTAssertEqual(data.count, 1_048_576)
            XCTAssertEqual(data.first, UInt8(index))
            XCTAssertEqual(data.last, UInt8(index))
            if index == 22 { source.conserveMemory() }
            Thread.sleep(forTimeInterval: 0.040)
        }
    }

    func testReadAheadCannotServeAChangedObject() throws {
        let source = try ScopedMediaByteSource(lease: lease("changed"), validUntil: .now.advanced(by: .seconds(60)),
                                               authorization: { true })
        defer { source.invalidate() }
        _ = try source.read(offset: 0, count: 8)
        _ = try source.read(offset: 8, count: 8)
        XCTAssertThrowsError(try source.read(offset: 1_048_576, count: 8)) {
            XCTAssertEqual($0 as? LocalMediaError, .unreachable)
        }
    }

    /// The server can answer If-Range with the full object when a replacement
    /// has the same length. Never join those bytes to a prior generation.
    func testLaterRangesRequireTheSameStrongValidatorAndKeepItOutOfMeasurements() throws {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(sink: { input.accept($0) })
        let source = try ScopedMediaByteSource(lease: lease("replacement"), validUntil: .now.advanced(by: .seconds(60)),
                                               diagnostics: probes, authorization: { true })
        defer { source.invalidate() }
        let block = 1_048_576
        XCTAssertEqual(try source.read(offset: 0, count: 4), Data([0, 1, 2, 3]))
        let initial = input.events
        XCTAssertEqual(initial.map(\.phase), [.rangeHeaders, .firstMediaData, .firstRangeBody])
        // The second range only succeeds if it carries the original tag.
        let next = try source.read(offset: UInt64(block), count: 4)
        XCTAssertEqual(next, Data((block..<(block + 4)).map { UInt8($0 % 251) }))
        XCTAssertThrowsError(try source.read(offset: UInt64(2 * block), count: 4)) {
            XCTAssertEqual($0 as? LocalMediaError, .unreachable)
        }
        XCTAssertEqual(input.events, initial)
        let encoded = String(decoding: try JSONEncoder().encode(input.events), as: UTF8.self)
        for token in ["fixed", "replacement", "If-Range", "ETag"] { XCTAssertFalse(encoded.contains(token)) }
    }

    func testSniffWaitsForTheWholeBoundedRangeAndReusesItWithoutExposingMedia() throws {
        let first = expectation(description: "accepted the first 4 KiB")
        let finished = expectation(description: "preflight complete")
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { event in
            input.accept(event)
            if event.phase == .firstMediaData { first.fulfill() }
        })
        let source = try ScopedMediaByteSource(lease: lease("sniff"), validUntil: .now.advanced(by: .seconds(60)),
                                               diagnostics: probes, authorization: { true })
        defer { source.invalidate() }
        Task.detached {
            defer { finished.fulfill() }
            do {
                let result = try await LocalMediaContainer.sniff(source, diagnostics: probes)
                XCTAssertEqual(result, .matroska)
            } catch { XCTFail("synthetic sniff failed") }
        }
        wait(for: [first], timeout: 3)
        XCTAssertEqual(input.events.map(\.phase), [.rangeHeaders, .firstMediaData])
        input.advance(by: .milliseconds(400))
        release.fileHandleForWriting.write(Data([1]))
        wait(for: [finished], timeout: 3)
        XCTAssertEqual(input.events.map(\.phase), [.rangeHeaders, .firstMediaData, .firstRangeBody, .preflight])
        XCTAssertEqual(input.events.map(\.elapsedMS), [0, 0, 400, 400])
        XCTAssertEqual(input.events.compactMap(\.rangeBody), [.oneMiB])
        XCTAssertEqual(try source.read(offset: 4096, count: 8), Data(repeating: 42, count: 8))
        XCTAssertEqual(input.events.count, 4)
        let encoded = String(decoding: try JSONEncoder().encode(input.events), as: UTF8.self)
        for forbidden in [media.uuidString.lowercased(), "sniff", "127.0.0.1", "http", "Cookie", "fp1.", "fixed"] {
            XCTAssertFalse(encoded.contains(forbidden))
        }
    }

    func testCancellingSniffInterruptsBodyWaitAndInvalidatesOnlyItsOwnSource() throws {
        let first = expectation(description: "first bytes")
        let finished = expectation(description: "waiter cancelled")
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(sink: { event in
            input.accept(event)
            if event.phase == .firstMediaData { first.fulfill() }
        })
        let source = try ScopedMediaByteSource(lease: lease("sniff"), validUntil: .now.advanced(by: .seconds(60)),
                                               diagnostics: probes, authorization: { true })
        defer { source.invalidate() }
        let task = Task.detached {
            defer { finished.fulfill() }
            do {
                _ = try await LocalMediaContainer.sniff(source, diagnostics: probes)
                XCTFail("cancelled preflight succeeded")
            } catch { XCTAssertTrue(error is CancellationError || (error as? LocalMediaError) == .revoked) }
        }
        wait(for: [first], timeout: 3)
        task.cancel()
        wait(for: [finished], timeout: 1)
        XCTAssertEqual(input.events.suffix(2).map(\.outcome), [.cancelled, .cancelled])
        XCTAssertThrowsError(try source.read(offset: 0, count: 1))
        let replacement = try ScopedMediaByteSource(lease: lease("good"), validUntil: .now.advanced(by: .seconds(60)),
                                                    authorization: { true })
        defer { replacement.invalidate() }
        XCTAssertEqual(try replacement.read(offset: 0, count: 4), Data(0..<4))
    }

    func testRangeRefusalTruncationAndUnrecognizedContainerRemainDistinct() throws {
        for mode in ["full", "redirect", "cut", "good"] {
            let input = DiagnosticInput()
            let probes = PlaybackDiagnostics(sink: { input.accept($0) })
            let source = try ScopedMediaByteSource(lease: lease(mode), validUntil: .now.advanced(by: .seconds(60)),
                                                   diagnostics: probes, authorization: { true })
            defer { source.invalidate() }
            let finished = expectation(description: "failed preflight")
            Task.detached {
                defer { finished.fulfill() }
                do {
                    _ = try await LocalMediaContainer.sniff(source, diagnostics: probes)
                    XCTFail("invalid media passed preflight")
                } catch {
                    XCTAssertEqual(error as? LocalMediaError, mode == "good" ? .invalidResponse : .unreachable)
                }
            }
            wait(for: [finished], timeout: 3)
            let events = input.events
            let body = try XCTUnwrap(events.first { $0.phase == .firstRangeBody })
            XCTAssertEqual(body.outcome, mode == "good" ? .completed : .failed)
            XCTAssertEqual(body.rangeBody, mode == "good" ? .oneMiB : nil)
            XCTAssertEqual(events.last?.phase, .preflight)
            XCTAssertEqual(events.last?.outcome, .failed)
            if mode == "full" || mode == "redirect" {
                XCTAssertEqual(events.map(\.phase), [.firstRangeBody, .preflight])
            } else {
                XCTAssertEqual(events.first?.phase, .rangeHeaders)
            }
            let encoded = String(decoding: try JSONEncoder().encode(events), as: UTF8.self)
            for value in [media.uuidString.lowercased(), "stolen", "127.0.0.1", "http", "Cookie", "fp1."] {
                XCTAssertFalse(encoded.contains(value))
            }
        }
    }

    func testAuthorityWithdrawnAfterHeadersPreventsLateDataMilestone() throws {
        let fence = Fence()
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(sink: { event in
            input.accept(event)
            if event.phase == .rangeHeaders { fence.revoke() }
        })
        let source = try ScopedMediaByteSource(lease: lease("good"), validUntil: .now.advanced(by: .seconds(60)),
                                               diagnostics: probes, authorization: { fence.valid })
        defer { source.invalidate() }
        XCTAssertThrowsError(try source.read(offset: 0, count: 4096)) {
            XCTAssertEqual($0 as? LocalMediaError, .revoked)
        }
        XCTAssertEqual(input.events.map(\.phase), [.rangeHeaders, .firstRangeBody])
        XCTAssertEqual(input.events.map(\.outcome), [.completed, .cancelled])
        XCTAssertTrue(input.events.allSatisfy { $0.rangeBody == nil })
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
    private final class Fence: @unchecked Sendable {
        private let lock = NSLock()
        private var current = true
        var valid: Bool { lock.withLock { current } }
        func revoke() { lock.withLock { current = false } }
    }

    func testOwnerFenceDeniesCachedBytesBeforeTransportTeardown() throws {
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
