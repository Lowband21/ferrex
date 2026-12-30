import FerrexConnectFfi
import SwiftUI

/// An index position has at most one selected scalar. Formatting is lazy,
/// independent of whether enough groups exist for an interactive cursor.
struct LibraryCardMetadata: Hashable, Sendable {
    var sort: CatalogCardSort?
    let facts: CatalogCardFacts

    func caption(wide: Bool, genres: [String]) -> LibraryCaption? {
        guard wide || sort != nil else { return nil }
        let lines = catalogCardCaption(sort: sort, facts: facts, wide: wide)
        let extra = [lines.technical].compactMap { $0 } + (wide ? Array(genres.prefix(2)) : [])
        return LibraryCaption(primary: lines.primary, secondary: extra.joined(separator: " · "))
    }
}

struct LibraryCaption {
    let primary: String
    let secondary: String

    var full: String { secondary.isEmpty ? primary : primary + " · " + secondary }

    /// Preserve the native one-line slot on a poster, including at larger type sizes.
    static func variants(_ text: String) -> [String] {
        let parts = text.components(separatedBy: " · ")
        return (1...parts.count).reversed().map { parts.prefix($0).joined(separator: " · ") }
    }
}

struct LibraryFactLine: View {
    let value: String

    var body: some View {
        let options = LibraryCaption.variants(value)
        ViewThatFits(in: .horizontal) {
            ForEach(options, id: \.self) { line in
                Text(line).fixedSize(horizontal: true, vertical: true)
            }
            Text(options.last ?? value).minimumScaleFactor(0.85).lineLimit(1)
        }
        .font(.caption)
        .foregroundStyle(BrowsePalette.muted)
    }
}

struct LibraryWideFacts: View {
    let caption: LibraryCaption

    var body: some View {
        ViewThatFits(in: .vertical) {
            if !caption.secondary.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    LibraryFactLine(value: caption.primary)
                    LibraryFactLine(value: caption.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            LibraryFactLine(value: caption.full)
        }
    }
}

/// The first two children are the title and the original, hidden caption.
/// Give the replacement (third child) the original caption height plus
/// unused space beside the artwork. The synopsis, badge and hint retain
/// their original line budgets even at accessibility sizes.
struct LibraryReadingLayout: Layout {
    let artHeight: CGFloat

    private func measure(_ views: Subviews, width: CGFloat?) -> (CGSize, CGFloat) {
        let proposal = ProposedViewSize(width: width, height: nil)
        let sizes = views.indices.filter { $0 != 2 }.map { views[$0].sizeThatFits(proposal) }
        let original = sizes.reduce(CGFloat(0)) { $0 + $1.height } + CGFloat(sizes.count - 1) * 4
        let height = max(artHeight, original)
        return (CGSize(width: sizes.map(\.width).max() ?? 0, height: height),
                sizes[1].height + height - original)
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        measure(subviews, width: proposal.width).0
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let budget = measure(subviews, width: bounds.width).1
        var y = bounds.minY
        for index in subviews.indices {
            let child = subviews[index]
            let slot = ProposedViewSize(width: bounds.width, height: index == 2 ? budget : nil)
            child.place(at: CGPoint(x: bounds.minX, y: y), anchor: .topLeading, proposal: slot)
            if index != 1 { y += child.sizeThatFits(slot).height + 4 }
        }
    }
}
