import Foundation
import SwiftUI
import UIKit
import XCTest
@testable import FerrexFoundation
@testable import FerrexClient

/// FerrexApp hosts these tests. Exercise the app’s merged URL registration and
/// SwiftUI forms with controlled session state, without sharing data or using the network.
@MainActor
final class PhoneEntryPointTests: XCTestCase {
    func testRegisteredURLPrefillsTheTVOnlyAfterLoginAndNeverGrantsConsent() async throws {
        let app = Bundle.main
        let registrations = try XCTUnwrap(app.object(forInfoDictionaryKey: "CFBundleURLTypes") as? [[String: Any]])
        let matching = registrations.filter { ($0["CFBundleURLSchemes"] as? [String])?.contains("ferrex") == true }
        XCTAssertEqual(matching.count, 1)
        let entry = try XCTUnwrap(matching.first)
        let identifier = try XCTUnwrap(app.bundleIdentifier)
        XCTAssertEqual(entry["CFBundleURLName"] as? String, identifier + ".links")

        let fixture = LinkFixture()
        let device = FakeDeviceSignIn()
        fixture.runtime.deviceSignIn = device
        let grant = fixture.phone.initial
        try await fixture.phone.enablePINSignIn(for: grant)
        fixture.phone.deviceGrant = nil
        fixture.runtime.publish(.signedOut(server: grant.server, reason: .noSession))
        let url = try XCTUnwrap(URL(string: fixture.tv))
        fixture.links.receive(url.absoluteString)
        XCTAssertEqual(fixture.links.notice, .needsLogin)
        XCTAssertNil(fixture.panels.panel)
        XCTAssertNotNil(fixture.session.pinProfile)
        XCTAssertEqual(fixture.session.deviceNameDraft, device.proposedDeviceName)
        present(Color.clear.modifier(IncomingLinkFeedback(links: fixture.links)))
        present(SessionSignInView(model: fixture.session, server: grant.server))

        fixture.ready()
        guard case .tv(let review) = fixture.panels.panel else { return XCTFail("No TV prefill") }
        present(TVApprovalView(approval: review, setup: fixture.panels.openPINSetup))
        XCTAssertEqual(review.suggestedCode?.value, "ABCD2345")
        XCTAssertEqual(review.step, .input)
        fixture.panels.panel = nil
        XCTAssertNil(review.suggestedCode)

        let invite = try XCTUnwrap(URL(string: fixture.invite()))
        fixture.links.receive(invite.absoluteString)
        guard case .setup(let setup) = fixture.panels.panel else { return XCTFail("No invitation") }
        present(TVSetupView(model: setup))
        await Task.yield()
        XCTAssertEqual(setup.step, .confirm)
        fixture.panels.background()
        XCTAssertEqual(setup.step, .closed)
        XCTAssertEqual(fixture.phone.setups, 0)
        XCTAssertEqual(fixture.phone.approvalRequests, 0)
        XCTAssertEqual(fixture.phone.logins, 0)
        XCTAssertTrue(fixture.runtime.calls.isEmpty)
        XCTAssertTrue(device.logins.isEmpty)
    }

    func testAccountFormsDoNotRememberRenameOrExportOnPresentation() async throws {
        let phone = TestPhone()
        let panels = ClientIntegrations(phone: phone)
        panels.openPINSetup()
        guard case .pin(let pin) = panels.panel else { return XCTFail("No PIN setup") }
        for _ in 0..<200 where pin.busy { await Task.yield() }
        XCTAssertEqual(pin.step, .password)
        present(PINSetupView(model: pin))
        panels.background()
        let device = AccountDevice(id: phone.initial.deviceSessionID.deviceWireID, name: "Desk", platform: "ios")
        let row = AccountDeviceRow(device: device, identifier: String(device.id.suffix(12)), isCurrent: true, currentKnown: true)
        present(AccountDeviceRename(row: row, enabled: true) { _ in XCTFail("Unrequested rename") })
        let source = SettingsFakeDiagnostics()
        let account = AccountSettingsModel(dependencies: .init(diagnostics: source))
        present(SettingsDiagnosticsView(model: account))
        await Task.yield()
        XCTAssertEqual(phone.remembered, 0)
        XCTAssertEqual(phone.enrolled, 0)
        XCTAssertEqual(source.exports, 0)
        XCTAssertNil(account.diagnosticsExport)
    }

    /// Exercise the live SwiftUI sheet and UIKit's cancellation callback
    /// without selecting an activity or handing the file to another app.
    func testCancellingSystemShareDismissesTheSheetAndRetiresTheArchive() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let source = PhoneDiagnostics(temporaryDirectory: directory)
        let model = AccountSettingsModel(dependencies: .init(diagnostics: source))
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        let host = UIHostingController(rootView: NavigationStack { SettingsDiagnosticsView(model: model) })
        window.rootViewController = host
        window.isHidden = false
        defer {
            model.closeDiagnostics()
            host.dismiss(animated: false)
            window.isHidden = true
            try? FileManager.default.removeItem(at: directory)
        }
        host.view.layoutIfNeeded()
        await model.exportDiagnostics()
        let archive = try XCTUnwrap(model.diagnosticsExport)
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while ContinuousClock.now < deadline,
              activity(in: host.presentedViewController)?.viewIfLoaded?.window == nil ||
                host.presentedViewController?.isBeingPresented == true {
            try await Task.sleep(for: .milliseconds(20))
        }
        let controller = try XCTUnwrap(activity(in: host.presentedViewController))
        let cancel = try XCTUnwrap(controller.completionWithItemsHandler)
        XCTAssertTrue(FileManager.default.fileExists(atPath: archive.url.path))
        cancel(nil, false, nil, nil)
        let closing = ContinuousClock.now.advanced(by: .seconds(5))
        while host.presentedViewController != nil, ContinuousClock.now < closing {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertNil(host.presentedViewController)
        XCTAssertNil(model.diagnosticsExport)
        XCTAssertEqual(model.diagnosticsPanel.exportStatus, .idle)
        XCTAssertFalse(FileManager.default.fileExists(atPath: archive.url.path))
    }

    private func activity(in controller: UIViewController?) -> UIActivityViewController? {
        guard let controller else { return nil }
        if let share = controller as? UIActivityViewController { return share }
        for child in controller.children {
            if let share = activity(in: child) { return share }
        }
        return nil
    }

    private func present<Content: View>(_ content: Content, file: StaticString = #filePath, line: UInt = #line) {
        let host = UIHostingController(rootView: NavigationStack { content }.dynamicTypeSize(.accessibility1))
        let compact = CGSize(width: 320, height: 568)
        host.view.frame = CGRect(origin: .zero, size: compact)
        host.view.layoutIfNeeded()
        XCTAssertGreaterThan(host.sizeThatFits(in: compact).height, 0, file: file, line: line)
    }
}
