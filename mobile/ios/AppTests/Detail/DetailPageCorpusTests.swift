import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi

final class DetailPageCorpusTests: XCTestCase {
    /// Every detail-page trace replays through `DetailPageHandle`, the shared
    /// controller the detail slice renders.
    func testDetailPageCorpusReplaysThroughTheRealHandle() throws {
        let traces = try PresentationCorpus.fixtures("detail-page").filter { $0.json["kind"] as? String == "trace" }
        XCTAssertFalse(traces.isEmpty, "The corpus has detail-page traces")
        for trace in traces {
            let handle = DetailPageHandle()
            try replayTrace(trace, step: handle.step)
        }
    }
}
