import SwiftUI

/// A list on the grounds of the look. The system's own list is black and gray in every look,
/// and a modifier on it reaches its ground but not its rows.
///
/// A row with a ground of its own keeps it.
public struct FerrexList<Rows: View>: View {
    private let rows: Rows

    public init(@ViewBuilder rows: () -> Rows) {
        self.rows = rows()
    }

    public var body: some View {
        List { rows.listRowBackground(Color.ferrex(.drawer)) }
            .scrollContentBackground(.hidden)
            .background(Color.ferrex(.canvas))
    }
}

/// A form on the grounds of the look, like `FerrexList`.
public struct FerrexForm<Rows: View>: View {
    private let rows: Rows

    public init(@ViewBuilder rows: () -> Rows) {
        self.rows = rows()
    }

    public var body: some View {
        Form { rows.listRowBackground(Color.ferrex(.drawer)) }
            .scrollContentBackground(.hidden)
            .background(Color.ferrex(.canvas))
    }
}
