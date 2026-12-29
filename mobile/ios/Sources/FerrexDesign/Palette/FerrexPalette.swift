/// The colors of every role: the shipped ones, with those of a look over them.
public struct FerrexPalette: Equatable, Sendable {
    public static let shipped = FerrexPalette()

    private let colors: [FerrexARGB]

    /// `tokens` are colors by token name. Names that nothing here uses change nothing, and
    /// a role whose token is missing keeps its shipped color.
    public init(_ tokens: [String: FerrexARGB] = [:]) {
        colors = FerrexColorRole.allCases.map { role in
            role.resolve { name, shipped in tokens[name] ?? FerrexARGB(shipped) }
        }
    }

    public subscript(role: FerrexColorRole) -> FerrexARGB { colors[role.rawValue] }
}
