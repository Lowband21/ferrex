import SwiftUI
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient
@testable import FerrexDesign

/// The system draws lists and forms black and gray in every look, so they get grounds of their own.
final class LookSheetsTests: XCTestCase {
    @MainActor
    func testAFormAndAListInASheet() async throws {
        let panels = ClientIntegrations(phone: TestPhone())
        panels.openPINSetup()
        guard case .pin(let pin) = panels.panel else { return XCTFail("No PIN setup") }
        await sheet("PIN") { NavigationStack { PINSetupView(model: pin) } }

        let player = PlayerHarness()
        defer { player.controller.close() }
        player.controller.play(PlayerHarness.request(start: .fromBeginning))
        try await playerEventually { player.owner.plays.count == 1 }
        let display = PlayerDisplay()
        await sheet("Speed") {
            PlayerOptions(choice: .speed, controller: player.controller, display: display,
                          generation: player.controller.playbackGeneration)
        }
    }

    @MainActor
    func testTheEditorsOfAServer() async throws {
        let phone = try LookPhone.recorded()
        defer { phone.close() }
        phone.show()
        await phone.screen.settle(1)
        let features = try XCTUnwrap(phone.app.browse?.features)
        let session = try XCTUnwrap(features.session)
        // The system keeps the knobs of switches white, and the choices of an inline picker.
        let library = ManagementForm(source: features, session: session, target: .library(nil))
        await sheet("New library", hasWhite: true) { ManagementSheet(form: library, browser: nil) }

        let directory = try await features.channels(in: session)
        let channel = ChannelEditorModel(intent: .new(.personal), client: directory.client)
        channel.addSource(series: true, id: LibraryFixtures.id(0x201), title: "Seaside")
        channel.addSource(series: true, id: LibraryFixtures.id(0x202), title: "Hills")
        await sheet("Channel") { ChannelEditor(model: channel, features: features, directory: directory) }
        await sheet("Source", hasWhite: true) {
            NavigationStack { SourceSettings(model: channel, source: channel.sources[0]) }
        }
    }

    @MainActor
    func testARowOnAPage() async throws {
        let phone = LookPhone(runtime: FakeSessionRuntime(state: .ready(CorpusSession.identity())), server: CorpusDataFixture())
        defer { phone.close() }
        phone.show()
        try await phone.open(.top(.collections))
        await phone.screen.checkGrounds("Collections could not be loaded")
    }

    @MainActor
    private func sheet<Content: View>(_ name: String, hasWhite: Bool = false,
                                      @ViewBuilder content: @escaping () -> Content) async {
        let screen = LookScreen(LookSheet(content: content))
        defer { screen.close() }
        await screen.settle(1.2)
        await screen.checkGrounds(name, hasWhite: hasWhite)
    }
}
