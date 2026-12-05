import Foundation

/// A text field of the sort and filter editor.
public enum BrowseInputField: String, Hashable, Sendable, CaseIterable {
    case yearMin, yearMax, ratingMin, ratingMax, resolutionMin, resolutionMax, recentDays, search

    var group: BrowseFilterField {
        switch self {
        case .yearMin, .yearMax: .year
        case .ratingMin, .ratingMax: .rating
        case .resolutionMin, .resolutionMax: .resolution
        case .recentDays: .watchStatus
        case .search: .search
        }
    }
}

/// The watch-status choice the editor offers.
public enum BrowseWatchChoice: String, Hashable, Sendable, Codable, CaseIterable {
    case any, unwatched, inProgress, completed, recentlyWatched

    var label: String {
        switch self {
        case .any: "Any"
        case .unwatched: "Unwatched"
        case .inProgress: "In progress"
        case .completed: "Watched"
        case .recentlyWatched: "Recently watched"
        }
    }
}

/// One field's validation message.
public struct BrowseInputError: Hashable, Sendable {
    public let field: BrowseInputField
    public let message: String
}

/// The outcome of parsing the editor's text: a complete query, or the fields
/// that keep it from being one, in the order they were found.
public struct BrowseDraftInputResult: Hashable, Sendable {
    public let query: LibraryBrowseQuery?
    public let errors: [BrowseInputError]

    public func message(for field: BrowseInputField) -> String? {
        errors.first { $0.field == field }?.message
    }
}

/// The editor's raw text beside the valid typed draft (Android
/// `LibraryBrowseDraftInputs`): incomplete text is never a query.
public struct LibraryBrowseDraftInputs: Hashable, Sendable, Codable {
    public var yearMin = ""
    public var yearMax = ""
    public var ratingMin = ""
    public var ratingMax = ""
    public var resolutionMin = ""
    public var resolutionMax = ""
    public var watch = BrowseWatchChoice.any
    public var recentDays = ""
    public var search = ""

    public init() {}

    public func value(_ field: BrowseInputField) -> String {
        switch field {
        case .yearMin: yearMin
        case .yearMax: yearMax
        case .ratingMin: ratingMin
        case .ratingMax: ratingMax
        case .resolutionMin: resolutionMin
        case .resolutionMax: resolutionMax
        case .recentDays: recentDays
        case .search: search
        }
    }

    public func editing(_ field: BrowseInputField, _ value: String) -> LibraryBrowseDraftInputs {
        var next = self
        switch field {
        case .yearMin: next.yearMin = value
        case .yearMax: next.yearMax = value
        case .ratingMin: next.ratingMin = value
        case .ratingMax: next.ratingMax = value
        case .resolutionMin: next.resolutionMin = value
        case .resolutionMax: next.resolutionMax = value
        case .recentDays: next.recentDays = value
        case .search: next.search = value
        }
        return next
    }

    var withinStoredBounds: Bool {
        BrowseInputField.allCases.allSatisfy { value($0).count <= 8192 }
    }

    /// Typed sort and genre edits never overwrite an unrelated, partly typed range.
    public func mergingTypedChanges(from previous: LibraryBrowseQuery, to next: LibraryBrowseQuery) -> LibraryBrowseDraftInputs {
        let formatted = LibraryBrowseDraftInputs(next)
        var merged = self
        if previous.yearRange != next.yearRange {
            merged.yearMin = formatted.yearMin
            merged.yearMax = formatted.yearMax
        }
        if previous.ratingRange != next.ratingRange {
            merged.ratingMin = formatted.ratingMin
            merged.ratingMax = formatted.ratingMax
        }
        if previous.resolutionRange != next.resolutionRange {
            merged.resolutionMin = formatted.resolutionMin
            merged.resolutionMax = formatted.resolutionMax
        }
        if previous.watchStatus != next.watchStatus {
            merged.watch = formatted.watch
            merged.recentDays = formatted.recentDays
        }
        if previous.search != next.search {
            merged.search = formatted.search
        }
        return merged
    }

    /// The query these buffers describe over `base`, or the fields still incomplete.
    public func parse(over base: LibraryBrowseQuery) -> BrowseDraftInputResult {
        var errors: [BrowseInputError] = []
        func fail(_ field: BrowseInputField, _ message: String) {
            if let index = errors.firstIndex(where: { $0.field == field }) {
                errors[index] = BrowseInputError(field: field, message: message)
            } else {
                errors.append(BrowseInputError(field: field, message: message))
            }
        }
        func number(_ raw: String, _ field: BrowseInputField, _ maximum: Int, rating: Bool = false) -> Int? {
            let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            var parsed: Int?
            if rating {
                let parts = text.split(separator: ".", omittingEmptySubsequences: false)
                if parts.count <= 2, let whole = parts.first, Self.digits(whole),
                   parts.count == 1 || (parts[1].count == 1 && Self.digits(parts[1])),
                   let units = Int(whole), units <= 10 {
                    parsed = units * 10 + (parts.count == 2 ? Int(parts[1]) ?? 0 : 0)
                }
            } else if Self.digits(Substring(text)) {
                parsed = Int(text)
            }
            guard let value = parsed, (0...maximum).contains(value) else {
                fail(field, rating ? "Enter 0.0 to 10.0 with at most one decimal place"
                                   : "Enter a whole number from 0 to \(maximum)")
                return nil
            }
            return value
        }
        func range(_ minText: String, _ maxText: String, _ minField: BrowseInputField, _ maxField: BrowseInputField,
                   _ maximum: Int, rating: Bool = false) -> BrowseScalarRange? {
            let minBlank = minText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            let maxBlank = maxText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            if minBlank && maxBlank { return nil }
            if minBlank { fail(minField, "Enter both bounds, or clear both for Any") }
            if maxBlank { fail(maxField, "Enter both bounds, or clear both for Any") }
            let lowValue = minBlank ? nil : number(minText, minField, maximum, rating: rating)
            let highValue = maxBlank ? nil : number(maxText, maxField, maximum, rating: rating)
            guard let low = lowValue, let high = highValue else { return nil }
            if low > high {
                fail(minField, "From must not exceed To")
                fail(maxField, "To must not be below From")
                return nil
            }
            return BrowseScalarRange(min: low, max: high)
        }
        let year = range(yearMin, yearMax, .yearMin, .yearMax, 9999)
        let rating = range(ratingMin, ratingMax, .ratingMin, .ratingMax, 100, rating: true)
        let resolution = range(resolutionMin, resolutionMax, .resolutionMin, .resolutionMax, 65535)
        var status: BrowseWatchStatus?
        switch watch {
        case .any: status = nil
        case .unwatched: status = .unwatched
        case .inProgress: status = .inProgress
        case .completed: status = .completed
        case .recentlyWatched:
            let days = number(recentDays, .recentDays, 36500)
            if let days, days > 0 {
                status = .recentlyWatched(days: days)
            } else {
                fail(.recentDays, "Enter days from 1 to 36500")
            }
        }
        if search.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count > 512 {
            fail(.search, "Use at most 512 UTF-8 bytes")
        }
        guard errors.isEmpty else { return BrowseDraftInputResult(query: nil, errors: errors) }
        var query = base
        query.yearRange = year
        query.ratingRange = rating
        query.resolutionRange = resolution
        query.watchStatus = status
        query.search = search
        guard let canonical = query.canonical() else {
            return BrowseDraftInputResult(query: nil, errors: [BrowseInputError(field: .search, message: "Browse filter bounds are invalid")])
        }
        return BrowseDraftInputResult(query: canonical, errors: [])
    }

    /// The buffers that show `query` exactly.
    public init(_ query: LibraryBrowseQuery) {
        func rating(_ value: Int) -> String { "\(value / 10).\(value % 10)" }
        yearMin = query.yearRange.map { String($0.min) } ?? ""
        yearMax = query.yearRange.map { String($0.max) } ?? ""
        ratingMin = query.ratingRange.map { rating($0.min) } ?? ""
        ratingMax = query.ratingRange.map { rating($0.max) } ?? ""
        resolutionMin = query.resolutionRange.map { String($0.min) } ?? ""
        resolutionMax = query.resolutionRange.map { String($0.max) } ?? ""
        switch query.watchStatus {
        case nil: watch = .any
        case .unwatched: watch = .unwatched
        case .inProgress: watch = .inProgress
        case .completed: watch = .completed
        case .recentlyWatched(let days):
            watch = .recentlyWatched
            recentDays = String(days)
        }
        search = query.search ?? ""
    }

    private static func digits(_ text: Substring) -> Bool {
        !text.isEmpty && text.unicodeScalars.allSatisfy { ("0"..."9").contains($0) }
    }
}
