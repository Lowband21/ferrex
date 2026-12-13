import Foundation

/// Classic ZIP with stored entries. The snapshot supplies four fixed names
/// and bounded data. Zero flags, no attributes, comment, path metadata or
/// filesystem timestamps. A reader can inspect the files without a Ferrex app.
enum DiagnosticArchive {
    enum Failure: Error { case invalidArchive }

    static func make(_ files: [(String, Data)]) throws -> Data {
        var output = Data()
        var directory = Data()
        guard files.count == 4 else { throw Failure.invalidArchive }
        for (name, bytes) in files {
            try Task.checkCancellation()
            let path = Data(name.utf8)
            // 3,600 measurements of at most 512 bytes each, plus framing.
            let limit = name == "logs/playback-log.txt" ? 2 * 1_024 * 1_024 : 256 * 1_024
            guard path.count < 128, bytes.count < limit else { throw Failure.invalidArchive }
            let checksum = crc32(bytes)
            let size = UInt32(bytes.count)
            let offset = UInt32(output.count)
            // Fields common to the local header and central directory.
            var header = Data()
            header.short(20) // version needed
            header.short(0) // flags
            header.short(0) // stored
            header.short(0) // midnight
            header.short(33) // 1980-01-01
            header.word(checksum)
            header.word(size)
            header.word(size)
            header.short(UInt16(path.count))
            header.short(0) // extra data length

            output.word(0x04034b50)
            output.append(header)
            output.append(path)
            output.append(bytes)

            directory.word(0x02014b50)
            directory.short(20) // version made by
            directory.append(header)
            directory.short(0) // comment length
            directory.short(0) // disk
            directory.short(0) // internal attributes
            directory.word(0) // external attributes
            directory.word(offset)
            directory.append(path)
        }
        let start = UInt32(output.count)
        output.append(directory)
        output.word(0x06054b50)
        output.short(0)
        output.short(0)
        output.short(UInt16(files.count))
        output.short(UInt16(files.count))
        output.word(UInt32(directory.count))
        output.word(start)
        output.short(0)
        return output
    }

    private static let table = (0..<256).map { number in
        var value = UInt32(number)
        for _ in 0..<8 {
            value = (value >> 1) ^ ((value & 1) == 0 ? 0 : 0xedb88320)
        }
        return value
    }

    private static func crc32(_ data: Data) -> UInt32 {
        ~data.reduce(UInt32.max) { value, byte in
            (value >> 8) ^ table[Int((value ^ UInt32(byte)) & 0xff)]
        }
    }
}

private extension Data {
    mutating func short(_ value: UInt16) {
        Swift.withUnsafeBytes(of: value.littleEndian) { append(contentsOf: $0) }
    }

    mutating func word(_ value: UInt32) {
        Swift.withUnsafeBytes(of: value.littleEndian) { append(contentsOf: $0) }
    }
}
