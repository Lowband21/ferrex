import XCTest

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
}
