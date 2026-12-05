import SwiftUI
import FerrexPresentationCore

/// The page for a movie, series, season or episode frame.
///
/// Detail slice seam: built on `DetailPageHandle` and `detailPageView(facts:)`
/// (the shared Rust projection, never re-implemented here). Until the client
/// data layer can supply facts (U2 typed session and authorized requests, U4
/// DTO decision), the page is fed from the detail-page corpus or a
/// protocol-typed fake declared in this directory.
struct DetailPage: View {
    let item: ItemKey

    var body: some View {
        UnavailableSurface(title: "Details", symbol: "film")
    }
}
