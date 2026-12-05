import XCTest
import FerrexClient

final class AppHostTests: XCTestCase {
    /// Client tests run inside FerrexApp, whose Info.plist merges generated keys
    /// into the committed partial plist; an about screen reads this bundle.
    func testHostIsFerrexAppWithItsMergedInfoPlist() throws {
        XCTAssertEqual(Bundle.main.bundleURL.lastPathComponent, "FerrexApp.app")
        let info = try XCTUnwrap(Bundle.main.infoDictionary)
        XCTAssertEqual(info["CFBundleDisplayName"] as? String, "Ferrex")
        XCTAssertFalse((info["NSLocalNetworkUsageDescription"] as? String ?? "").isEmpty)
        XCTAssertEqual(info["UIUserInterfaceStyle"] as? String, "Dark")
        XCTAssertEqual((info["UILaunchScreen"] as? [String: Any])?["UIColorName"] as? String, "LaunchBackground")
    }

    /// The About page reads this host bundle: its name, and the version the
    /// build injected (development builds carry a placeholder version; release
    /// archives carry the landing queue's), never an unexpanded build setting.
    func testAboutReadsTheHostAppBundle() throws {
        let build = AppBuildInfo.main
        XCTAssertEqual(build.displayName, "Ferrex")
        let version = try XCTUnwrap(build.version)
        XCTAssertFalse(version.contains("$("), version)
        XCTAssertNotNil(build.build)
        XCTAssertTrue(build.versionText.hasPrefix("Version \(version) ("), build.versionText)
    }
}
