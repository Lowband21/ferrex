import Foundation
import UIKit
import XCTest
import zlib
import FerrexFoundation
@testable import FerrexClient
@testable import FerrexDesign

final class LookTests: XCTestCase {
    private func read(_ data: String) throws -> Look { try LookSample.answer(data).decodeEnvelope() }

    func testOnlyColorsThatCanBeReadCountAndTheAlphaIsLast() throws {
        let look = try read("""
        {"chosen":{"colors":{"seed":"#B9A7E8FF"},"wallpaper":7,"wallpaper_shows":50.0},
         "colors":{"color.accent":"#B9A7E8FF","color.wash.focus":"#b9a7e833","color.browse.card":"#1234567",
                   "color.browse.canvas":"110F19FF","color.browse.text":"#+5C6C8FF","color.browse.muted":"#GG0000FF",
                   "color.browse.line":12,"color.browse.track":null,"color.browse.panel":{"red":1},
                   "color.from.a.newer.server":"#01020304"},
         "picture":"\(LookSample.first)"}
        """)
        XCTAssertEqual(look.colors, ["color.accent": FerrexARGB(0xFFB9_A7E8), "color.wash.focus": FerrexARGB(0x33B9_A7E8),
                                     "color.from.a.newer.server": FerrexARGB(0x0401_0203)])
        XCTAssertEqual(look.picture, LookSample.first)
        let palette = FerrexPalette(look.colors)
        XCTAssertEqual(palette[.accent], FerrexARGB(0xFFB9_A7E8))
        XCTAssertEqual(palette[.selectionWash], FerrexARGB(0x1FB9_A7E8), "What comes from a token follows it")
        for role in FerrexColorRole.allCases where ![.accent, .selectionWash, .focusWash].contains(role) {
            XCTAssertEqual(palette[role], FerrexPalette.shipped[role], "\(role) stays as it was shipped")
        }
    }

    func testAnAccountWithoutAChoiceAndAPictureWithoutAName() throws {
        let look = try read(#"{"chosen":null,"colors":{},"picture":"\#(LookSample.second)"}"#)
        XCTAssertEqual(look, Look(picture: LookSample.second))
        XCTAssertEqual(FerrexPalette(look.colors), .shipped)
        let names = ["", "3f0c", "../../../../../../../../etc/passwd", LookSample.first.uppercased(), LookSample.first + "0"]
        for picture in names.map({ "\"\($0)\"" }) + ["null", "7", "[]"] {
            XCTAssertNil(try read(#"{"colors":{},"picture":\#(picture)}"#).picture, picture)
        }
        XCTAssertNil(try read(#"{"colors":{}}"#).picture)
        for data in ["null", "[]", "{}", #"{"colors":[]}"#, ##"{"colors":"#85C6C8FF"}"##] {
            XCTAssertThrowsError(try read(data), "\(data) is no look")
        }
    }

    @MainActor
    func testTheFilesHoldOneLookAndOnePictureForEachAccount() throws {
        let files = LookSample.files()
        defer { try? FileManager.default.removeItem(at: files.directory) }
        XCTAssertNil(files.last)
        let anna = LookFiles.folder(server: "https://one.example", account: "anna")
        XCTAssertNotEqual(anna, LookFiles.folder(server: "https://two.example", account: "anna"))
        XCTAssertNotEqual(anna, LookFiles.folder(server: "https://one.example", account: "ben"))
        files.remember(last: anna)
        XCTAssertEqual(files.last, anna)
        XCTAssertNil(files.look(in: anna))

        files.add(Data([1]), as: LookSample.first, in: anna)
        let first = Look(colors: ["color.accent": FerrexARGB(0x80B9_A7E8)], picture: LookSample.first)
        files.keep(first, in: anna)
        XCTAssertEqual(files.look(in: anna), first)
        files.add(Data([2]), as: LookSample.second, in: anna)
        XCTAssertEqual(files.picture(LookSample.first, in: anna), Data([1]), "It stays until the new one is in use")
        files.keep(Look(picture: LookSample.second), in: anna)
        XCTAssertNil(files.picture(LookSample.first, in: anna))
        XCTAssertEqual(files.picture(LookSample.second, in: anna), Data([2]))
        XCTAssertEqual(try FileManager.default.subpathsOfDirectory(atPath: files.directory.path).sorted(),
                       [anna, "\(anna)/\(LookSample.second).picture", "\(anna)/look.json", "last"].sorted())
        XCTAssertEqual(try files.directory.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)

        // There was no room for the picture that this look names.
        files.keep(first, in: anna)
        XCTAssertEqual(files.look(in: anna), Look(colors: first.colors, picture: LookSample.second))
        XCTAssertEqual(files.picture(LookSample.second, in: anna), Data([2]))
    }

    @MainActor
    func testWhatCannotBeReadCountsAsMissing() throws {
        let files = LookSample.files()
        defer { try? FileManager.default.removeItem(at: files.directory) }
        let folder = LookFiles.folder(server: "https://one.example", account: "anna")
        for name in ["", "nobody", "../" + String(repeating: "0", count: 61), folder.uppercased(), folder + "\n"] {
            files.remember(last: name)
            XCTAssertNil(files.last, name)
        }
        files.keep(Look(picture: LookSample.first), in: folder)
        let look = files.directory.appending(path: "\(folder)/look.json")
        let garbage = [Data(), Data([0, 255, 7]), Data("{".utf8), Data(#"{"colors":7}"#.utf8), Data(repeating: 32, count: 1 << 20)]
        for bytes in garbage {
            try bytes.write(to: look)
            XCTAssertNil(files.look(in: folder))
        }
        files.add(Data(count: LookFiles.largestPicture + 1), as: LookSample.first, in: folder)
        XCTAssertNil(files.picture(LookSample.first, in: folder))
    }
}

/// Looks as a server answers them, and a place to keep them.
enum LookSample {
    static let first = "3f0c9d2be1a84756a0b1c2d3e4f50617"
    static let second = "00112233445566778899aabbccddeeff"

    /// Every color is red and as light as it was shipped. What does not follow the look stands out from it.
    static let red: FerrexPalette = {
        var tokens: [String: FerrexARGB] = [:]
        for role in FerrexColorRole.allCases {
            _ = role.resolve { name, shipped in
                let light = max((shipped >> 16) & 0xFF, (shipped >> 8) & 0xFF, shipped & 0xFF)
                let rest = light / 4
                tokens[name] = FerrexARGB((shipped & 0xFF00_0000) | (light << 16) | (rest << 8) | rest)
                return FerrexARGB(shipped)
            }
        }
        return FerrexPalette(tokens)
    }()

    static func answer(_ data: String) -> NativeResponse {
        NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(data)}"#.utf8))
    }

    static func answer(accent: String, picture: String) -> NativeResponse {
        answer(#"{"chosen":null,"colors":{"color.accent":"\#(accent)"},"picture":"\#(picture)"}"#)
    }

    static func files() -> LookFiles {
        LookFiles(directory: FileManager.default.temporaryDirectory
            .appending(path: "LookTests-\(UUID().uuidString)", directoryHint: .isDirectory))
    }

    static func image(_ color: UIColor) throws -> FerrexDecodedImage {
        FerrexDecodedImage(cgImage: try XCTUnwrap(UIImage(data: picture(color))?.cgImage))
    }

    /// A picture of the server's size: soft bands across it, so that every place looks a little different.
    static func picture(_ color: UIColor = .purple) -> Data {
        let size = CGSize(width: 1536, height: 1024)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: size, format: format).pngData { context in
            let colors = (0..<8).map { $0.isMultiple(of: 2) ? color.cgColor : UIColor.black.cgColor }
            guard let bands = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors as CFArray, locations: nil)
            else { return }
            context.cgContext.drawLinearGradient(bands, start: .zero, end: CGPoint(x: size.width, y: size.height), options: [])
        }
    }
}

/// A picture as the server writes it: a grain so fine that every pixel counts, and no color space.
enum LookGrain {
    static let width = 1536
    static let height = 1024
    /// Each row begins at another place in the same tones.
    private static let tones: [UInt8] = (0..<(width + 64) * 3).map { place in
        let grain = (place &* 2_654_435_761) >> 13
        return UInt8([22, 29, 38][place % 3] + grain % 4)
    }

    static func color(x: Int, y: Int) -> [Int] {
        (0..<3).map { Int(tones[(x + y % 64) * 3 + $0]) }
    }

    static func file() -> Data {
        var rows: [UInt8] = []
        for y in 0..<height {
            rows.append(0)
            rows += tones[(y % 64 * 3)...].prefix(width * 3)
        }
        var length = compressBound(uLong(rows.count))
        var packed = [UInt8](repeating: 0, count: Int(length))
        compress(&packed, &length, rows, uLong(rows.count))
        func number(_ value: Int) -> [UInt8] { [24, 16, 8, 0].map { UInt8(truncatingIfNeeded: value >> $0) } }
        func part(_ name: String, _ bytes: [UInt8]) -> [UInt8] {
            let named = Array(name.utf8) + bytes
            return number(bytes.count) + named + number(Int(crc32(0, named, uInt(named.count))))
        }
        let start: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        return Data(start + part("IHDR", number(width) + number(height) + [8, 2, 0, 0, 0])
            + part("IDAT", Array(packed.prefix(Int(length)))) + part("IEND", []))
    }
}
