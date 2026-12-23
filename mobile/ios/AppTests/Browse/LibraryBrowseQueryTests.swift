import XCTest
@testable import FerrexClient

/// The sort and filter draft rules (LIB-04, LIB-06): partial input never
/// becomes a query, bounds are refused, and capability gating is exact.
final class LibraryBrowseQueryTests: XCTestCase {
    func testParentalClassificationIsIndependentOfScoreAndRequiresSupport() throws {
        let base = LibraryBrowseQuery(ratingRange: BrowseScalarRange(min: 70, max: 100))
        var query = base
        query.contentRatings = [" pg ", "PG", "TV-14"]
        let canonical = try XCTUnwrap(query.canonical())
        XCTAssertEqual(canonical.contentRatings, ["PG", "TV-14"])
        XCTAssertEqual(canonical.activeFilterCount, 2)
        XCTAssertNotEqual(canonical.identityKey, base.identityKey)
        XCTAssertFalse(LibraryIndexCapabilities(sorts: [.title], filters: [.mediaType, .rating]).supports(canonical))
        let data = try JSONEncoder().encode(canonical)
        XCTAssertEqual(try JSONDecoder().decode(LibraryBrowseQuery.self, from: data), canonical)
    }

    func testIncompleteYearRangeNeverBecomesAQuery() {
        let base = LibraryBrowseQuery()
        var inputs = LibraryBrowseDraftInputs().editing(.yearMin, "1990")
        var result = inputs.parse(over: base)
        XCTAssertNil(result.query)
        XCTAssertEqual(result.message(for: .yearMax), "Enter both bounds, or clear both for Any")
        XCTAssertNil(result.message(for: .yearMin))

        inputs = inputs.editing(.yearMax, " 1999 ")
        result = inputs.parse(over: base)
        XCTAssertEqual(result.errors, [])
        XCTAssertEqual(result.query?.yearRange, BrowseScalarRange(min: 1990, max: 1999))
    }

    func testRatingTakesOneDecimalUpToTen() {
        func parsed(_ low: String, _ high: String) -> BrowseDraftInputResult {
            LibraryBrowseDraftInputs().editing(.ratingMin, low).editing(.ratingMax, high).parse(over: LibraryBrowseQuery())
        }
        XCTAssertEqual(parsed("7.5", "10").query?.ratingRange, BrowseScalarRange(min: 75, max: 100))
        XCTAssertEqual(parsed("0", "9.9").query?.ratingRange, BrowseScalarRange(min: 0, max: 99))
        let message = "Enter 0.0 to 10.0 with at most one decimal place"
        XCTAssertEqual(parsed("7.55", "8").message(for: .ratingMin), message)
        XCTAssertEqual(parsed("7", "10.5").message(for: .ratingMax), message)
        XCTAssertEqual(parsed(".5", "8").message(for: .ratingMin), message)
        XCTAssertEqual(parsed("7.", "8").message(for: .ratingMin), message)
    }

    func testReversedRangeMarksBothBoundsAndWholeNumbersAreBounded() {
        let reversed = LibraryBrowseDraftInputs().editing(.yearMin, "2010").editing(.yearMax, "2000")
            .parse(over: LibraryBrowseQuery())
        XCTAssertNil(reversed.query)
        XCTAssertEqual(reversed.message(for: .yearMin), "From must not exceed To")
        XCTAssertEqual(reversed.message(for: .yearMax), "To must not be below From")
        XCTAssertEqual(reversed.errors.map(\.field), [.yearMin, .yearMax])

        let large = LibraryBrowseDraftInputs().editing(.resolutionMin, "720").editing(.resolutionMax, "70000")
            .parse(over: LibraryBrowseQuery())
        XCTAssertEqual(large.message(for: .resolutionMax), "Enter a whole number from 0 to 65535")
        let signed = LibraryBrowseDraftInputs().editing(.yearMin, "-1").editing(.yearMax, "2000")
            .parse(over: LibraryBrowseQuery())
        XCTAssertEqual(signed.message(for: .yearMin), "Enter a whole number from 0 to 9999")
    }

    func testRecentlyWatchedNeedsDaysFromOneTo36500() {
        var inputs = LibraryBrowseDraftInputs()
        inputs.watch = .recentlyWatched
        XCTAssertEqual(inputs.parse(over: LibraryBrowseQuery()).message(for: .recentDays), "Enter days from 1 to 36500")
        XCTAssertEqual(inputs.editing(.recentDays, "0").parse(over: LibraryBrowseQuery()).message(for: .recentDays),
                       "Enter days from 1 to 36500")
        XCTAssertEqual(inputs.editing(.recentDays, "30").parse(over: LibraryBrowseQuery()).query?.watchStatus,
                       .recentlyWatched(days: 30))
        inputs.watch = .inProgress
        XCTAssertEqual(inputs.parse(over: LibraryBrowseQuery()).query?.watchStatus, .inProgress)
    }

    func testSearchOverFiveHundredTwelveBytesIsRefused() {
        let long = String(repeating: "é", count: 257)
        let result = LibraryBrowseDraftInputs().editing(.search, long).parse(over: LibraryBrowseQuery())
        XCTAssertNil(result.query)
        XCTAssertEqual(result.message(for: .search), "Use at most 512 UTF-8 bytes")
        XCTAssertEqual(LibraryBrowseDraftInputs().editing(.search, "  heat ").parse(over: LibraryBrowseQuery()).query?.search,
                       "heat")
    }

    func testCanonicalNormalizesAndRefusesOutOfBoundsQueries() {
        let query = LibraryBrowseQuery(genres: [" Drama ", "drama", "ACTION"], search: "   ")
        let canonical = query.canonical()
        XCTAssertEqual(canonical?.genres, ["drama", "action"])
        XCTAssertNil(canonical?.search)
        XCTAssertNil(LibraryBrowseQuery(yearRange: BrowseScalarRange(min: 2000, max: 1990)).canonical())
        XCTAssertNil(LibraryBrowseQuery(ratingRange: BrowseScalarRange(min: 0, max: 101)).canonical())
        XCTAssertNil(LibraryBrowseQuery(watchStatus: .recentlyWatched(days: 0)).canonical())
        XCTAssertNil(LibraryBrowseQuery(genres: ["  "]).canonical())
    }

    func testChoosingAnotherSortPicksItsDefaultDirection() {
        let query = LibraryBrowseQuery(sort: .title, direction: .descending)
        XCTAssertEqual(query.withSelectedSort(.title).direction, .descending, "The same field keeps its stored direction")
        XCTAssertEqual(query.withSelectedSort(.rating).direction, .descending)
        XCTAssertEqual(query.withSelectedSort(.contentRating).direction, .ascending)
        XCTAssertEqual(BrowseSortField.dateAdded.directionLabel(.descending), "Most recently added")
        XCTAssertFalse(BrowseSortField.runtime.visible(for: .series))
        XCTAssertTrue(BrowseSortField.runtime.visible(for: .movies))
    }

    func testCapabilitiesGateEveryQueryExactly() {
        let query = LibraryBrowseQuery(sort: .rating, direction: .descending, genres: ["drama"])
        XCTAssertTrue(BrowseFixture.everything.supports(query))
        var partial = BrowseFixture.everything
        partial.availableFilterFields = [.mediaType, .year]
        XCTAssertFalse(partial.supports(query), "A genre filter needs genres_any")
        XCTAssertTrue(partial.supports(LibraryBrowseQuery(sort: .rating)))
        let nothing = LibraryIndexCapabilities(sorts: [], filters: [])
        XCTAssertFalse(nothing.supports(LibraryBrowseQuery()), "A server that offers no library read answers nothing")
    }

    func testRequiredFilterModesCountAppliedGroups() {
        let query = LibraryBrowseQuery(genres: ["drama"], yearRange: BrowseScalarRange(min: 1990, max: 1999),
                                       watchStatus: .unwatched, search: "heat")
        XCTAssertEqual(query.requiredFilterModes,
                       ["media_type", "genres_any", "year_range", "watch_status", "title_overview_search"])
        XCTAssertEqual(query.activeFilterCount, 4)
        XCTAssertEqual(LibraryBrowseQuery().activeFilterCount, 0)
    }

    func testInputsShowAQueryExactlyAndKeepPartlyTypedRanges() {
        let query = LibraryBrowseQuery(yearRange: BrowseScalarRange(min: 1990, max: 1999),
                                       ratingRange: BrowseScalarRange(min: 75, max: 100),
                                       watchStatus: .recentlyWatched(days: 14), search: "heat")
        let inputs = LibraryBrowseDraftInputs(query)
        XCTAssertEqual(inputs.ratingMin, "7.5")
        XCTAssertEqual(inputs.recentDays, "14")
        XCTAssertEqual(inputs.parse(over: query).query, query)

        let typing = LibraryBrowseDraftInputs().editing(.yearMin, "19")
        let resorted = query.withSelectedSort(.rating)
        let merged = typing.mergingTypedChanges(from: LibraryBrowseQuery(), to: LibraryBrowseQuery(sort: .rating))
        XCTAssertEqual(merged.yearMin, "19", "A sort change never overwrites a partly typed range")
        XCTAssertEqual(resorted.yearRange, query.yearRange)
    }

    func testIdentityKeyIsStableOrderFreeAndQuerySpecific() {
        let first = LibraryBrowseQuery(genres: ["drama", "action"])
        let second = LibraryBrowseQuery(genres: ["action", "drama"])
        XCTAssertEqual(first.identityKey, second.identityKey)
        XCTAssertEqual(first.identityKey.count, 64)
        XCTAssertNotEqual(first.identityKey, first.withSelectedSort(.rating).identityKey)
        XCTAssertNotEqual(LibraryBrowseQuery().identityKey, LibraryBrowseQuery(search: "heat").identityKey)
    }
}
