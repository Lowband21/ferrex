import Foundation
import XCTest
import FerrexDesign
@testable import FerrexClient

final class SettingsAboutTests: XCTestCase {
    /// VLCKit's notice states its LGPL-2.1-or-later license, links the
    /// corresponding source and the pinned upstream revision, and carries the
    /// full license text.
    func testVLCKitNoticeCarriesTheLGPLAndItsSource() throws {
        let notice = ThirdPartyNotice.vlcKit
        XCTAssertEqual(notice.license, "LGPL-2.1-or-later")
        XCTAssertTrue(notice.notice.contains("GNU Lesser General Public License"))
        XCTAssertTrue(notice.notice.contains("version 2.1 of the License, or (at your option) any later version"))
        let links = notice.links.map(\.url.absoluteString)
        XCTAssertTrue(links.contains("https://code.videolan.org/videolan/VLCKit"))
        XCTAssertTrue(links.contains(
            "https://github.com/videolan/vlckit/blob/b6c74182c7b73b497b0072ac6730a290508881ec/COPYING"))
        XCTAssertTrue(links.contains("https://download.videolan.org/cocoapods/unstable/VLCKit-4.0-20261203-1741.zip"))
        let text = try XCTUnwrap(notice.licenseText)
        XCTAssertTrue(text.hasPrefix("GNU LESSER GENERAL PUBLIC LICENSE\n\nVersion 2.1, February 1999"))
        XCTAssertTrue(text.contains("TERMS AND CONDITIONS FOR COPYING, DISTRIBUTION AND MODIFICATION"))
        XCTAssertTrue(text.contains("END OF TERMS AND CONDITIONS"))
        XCTAssertGreaterThan(text.count, 20_000)
    }

    /// The notices list what this build ships: VLCKit, FlatBuffers, the Rust
    /// components seam, and Inter only while FerrexDesign bundles it.
    func testNoticesFollowWhatTheBuildBundles() throws {
        XCTAssertEqual(ThirdPartyNotice.bundled(fontFiles: []).map(\.id), ["vlckit", "flatbuffers", "rust-components"])
        XCTAssertEqual(ThirdPartyNotice.bundled(fontFiles: ["Inter.ttf"]).map(\.id),
                       ["vlckit", "flatbuffers", "inter", "rust-components"])
        let fonts = try FerrexBundledFonts.manifest()
        XCTAssertEqual(ThirdPartyNotice.bundled(), ThirdPartyNotice.bundled(fontFiles: fonts))
        XCTAssertEqual(ThirdPartyNotice.flatBuffers.license, "Apache-2.0")
        XCTAssertTrue(ThirdPartyNotice.flatBuffers.summary.contains("7e163021e59cca4f8e1e35a7c828b5c6b7915953"))
        XCTAssertEqual(ThirdPartyNotice.ferrex.license, "MIT OR Apache-2.0")
        XCTAssertNil(ThirdPartyNotice.rustComponents.licenseText)
    }

    /// The version comes from the Info.plist; a missing, blank or unexpanded
    /// value reads as not set, never as an invented number.
    func testVersionTextComesOnlyFromTheInfoPlist() {
        let released = AppBuildInfo(infoDictionary: ["CFBundleDisplayName": "Ferrex",
                                                     "CFBundleShortVersionString": "0.47.0", "CFBundleVersion": "360"])
        XCTAssertEqual(released.versionText, "Version 0.47.0 (360)")
        XCTAssertEqual(AppBuildInfo(infoDictionary: ["CFBundleShortVersionString": "0.47.0"]).versionText, "Version 0.47.0")
        let unset = AppBuildInfo(infoDictionary: ["CFBundleShortVersionString": " ", "CFBundleVersion": "360"])
        XCTAssertNil(unset.version)
        XCTAssertEqual(unset.versionText, "Version not set in this build")
        XCTAssertNil(AppBuildInfo(infoDictionary: ["CFBundleShortVersionString": "$(MARKETING_VERSION)"]).version)
        XCTAssertEqual(AppBuildInfo(infoDictionary: nil).displayName, "Ferrex")
        XCTAssertEqual(AppBuildInfo(infoDictionary: nil).versionText, "Version not set in this build")
    }

    /// Server labels show an HTTPS server's host and never a connection link.
    func testServerLabelsShowHostsOnly() {
        XCTAssertEqual(SettingsServerLabel.text(for: "https://media.example"), "media.example")
        XCTAssertEqual(SettingsServerLabel.text(for: "https://media.example:443"), "media.example")
        XCTAssertEqual(SettingsServerLabel.text(for: "https://media.example:8443"), "media.example:8443")
        XCTAssertEqual(SettingsServerLabel.text(for: "ferrex://server/0195f1c2-7a00-7000-8000-0000000000aa/node"),
                       "Direct connection")
        XCTAssertNil(SettingsServerLabel.text(for: nil))
        XCTAssertNil(SettingsServerLabel.text(for: ""))
    }
}
