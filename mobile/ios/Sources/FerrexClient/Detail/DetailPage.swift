import SwiftUI
import FerrexPresentationCore

/// The page for a movie, series, season or episode frame (the shell's entry
/// point for `Surface.detail(item:)`).
///
/// Built on the shared `DetailPageHandle` and the series, season and episode
/// helpers over UniFFI (never re-implemented here; see `DetailPagePlanner`).
/// Its dependencies come from the environment as protocols
/// (`EnvironmentValues.ferrexDetail`, `DetailEnvironment`):
/// - records: `DetailRecordSource`. Typed session state and the authorized
///   request seam have landed (U2, `NativeSession`); the record wire format
///   waits on the detail family's DTO decision (U4) and the client data layer
///   (slice 8), so only fakes and fixtures conform today;
/// - watch state and writes: `DetailWatchSource` (U4, U18 before writes ship);
/// - artwork: `DetailImageSource` (slice 8 image pipeline);
/// - playback: `DetailPlaybackRequesting`, the typed `DetailPlayRequest` seam
///   for the player slice (slice 10);
/// - navigation: `DetailNavigating` (the shell; series navigation needs
///   `NavEvent.seriesNavigate` on the shell model).
/// Until integration supplies them, the page is the explicit unavailable state.
struct DetailPage: View {
    let item: ItemKey
    @Environment(\.ferrexDetail) private var environment

    var body: some View {
        if let environment {
            DetailPageHost(item: item, environment: environment)
                .id(item)
        } else {
            UnavailableSurface(title: "Details", symbol: "film")
        }
    }
}
