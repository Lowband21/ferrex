import Foundation
import XCTest
@testable import FerrexFoundation

final class SeekableMediaInputStreamTests: XCTestCase {
    private final class Bytes: MediaByteSource, @unchecked Sendable {
        let data = Data((0..<251).map(UInt8.init))
        let lock = NSLock()
        var revoked = false
        func read(offset: UInt64, count: Int) throws -> Data {
            try lock.withLock {
                guard !revoked else { throw LocalMediaError.revoked }
                guard offset < data.count else { return Data() }
                // A cache hit can be a view into a validated block with a
                // nonzero startIndex. The decoder must receive that slice.
                return data[Int(offset)..<min(Int(offset) + count, data.count)]
            }
        }
        func invalidate() { lock.withLock { revoked = true } }
    }
    func testRealBytesForwardBackwardEndAndRevocation() {
        let stream = SeekableMediaInputStream(source: Bytes())
        stream.open()
        var buffer = [UInt8](repeating: 0, count: 16)
        XCTAssertEqual(stream.read(&buffer, maxLength: 16), 16)
        XCTAssertEqual(buffer, Array(0..<16))
        XCTAssertTrue(stream.setProperty(NSNumber(value: 245), forKey: .fileCurrentOffsetKey))
        XCTAssertEqual(stream.read(&buffer, maxLength: 16), 6)
        XCTAssertEqual(Array(buffer.prefix(6)), Array(245...250))
        XCTAssertEqual(stream.read(&buffer, maxLength: 16), 0)
        XCTAssertEqual(stream.streamStatus, .atEnd)
        XCTAssertEqual(stream.read(&buffer, maxLength: 16), 0, "EOF remains EOF until a seek; it is not a decoder error")
        XCTAssertTrue(stream.setProperty(NSNumber(value: 3), forKey: .fileCurrentOffsetKey))
        XCTAssertEqual(stream.read(&buffer, maxLength: 16), 16)
        XCTAssertEqual(buffer, Array(3..<19))
        stream.close()
        XCTAssertFalse(stream.setProperty(NSNumber(value: 0), forKey: .fileCurrentOffsetKey))
        XCTAssertEqual(stream.read(&buffer, maxLength: 16), -1)
    }
    func testCloseWhileDecoderReadIsPendingCannotReturnStaleBytes() {
        final class Pending: MediaByteSource, @unchecked Sendable {
            let entered = DispatchSemaphore(value: 0)
            let released = DispatchSemaphore(value: 0)
            func read(offset: UInt64, count: Int) throws -> Data {
                entered.signal()
                _ = released.wait(timeout: .now() + 5)
                return Data([42]) // Deliberately badly behaved source.
            }
            func invalidate() { released.signal() }
        }
        let source = Pending()
        let stream = SeekableMediaInputStream(source: source)
        stream.open()
        let finished = expectation(description: "decoder read rejected after close")
        let reader = stream.reader
        DispatchQueue.global().async {
            var byte: UInt8 = 0
            XCTAssertEqual(reader.read(&byte, maxLength: 1), -1)
            XCTAssertEqual(byte, 0)
            finished.fulfill()
        }
        XCTAssertEqual(source.entered.wait(timeout: .now() + 5), .success)
        stream.close()
        wait(for: [finished], timeout: 5)
    }
}
