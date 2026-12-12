#if os(iOS)
import CryptoKit
import Foundation
import SQLite3

/// App-private SQLite rollback journal. Each call is one transaction on its
/// own connection. No lock survives a suspension point or a network exchange.
/// BEGIN IMMEDIATE also serializes two owners opening the same directory.
struct JournalStore: Sendable {
    let directory: URL
    static let maxPayloadBytes = 2 * 1_024 * 1_024
    private static let maxRecordBytes = 4 * maxPayloadBytes
    private static let maxPendingBytes = 64 * 1_024 * 1_024

    @discardableResult
    func enqueue(_ operation: JournalOperation, in scope: WriteScope,
                 excludingPending families: [String] = []) throws -> JournalRecord {
        try operation.validate()
        return try transaction { db in
            if let existing = try record(operation.id, in: scope, db: db) {
                guard existing.operation == operation else { throw JournalError.reusedID }
                return existing
            }
            if !families.isEmpty,
               try latest(operation.stream, among: families, pendingOnly: true, in: scope, db: db) != nil {
                throw JournalError.busy
            }
            if let id = operation.previous {
                guard let previous = try record(id, in: scope, db: db),
                      previous.operation.stream == operation.stream,
                      previous.operation.family == operation.family else { throw JournalError.invalidOperation }
            }
            let record = JournalRecord(operation: operation)
            let bytes = try encode(record)
            let size = try db.integer("SELECT COALESCE(SUM(length(record)), 0) FROM writes WHERE settled = 0")
            guard size + bytes.count <= Self.maxPendingBytes else { throw JournalError.full }
            try db.run("""
                INSERT INTO writes (scope, id, family, stream, predecessor, settled, due, record, digest)
                VALUES (?, ?, ?, ?, ?, 0, 0, ?, ?)
                """, [.blob(scope.partition), .text(operation.id.uuidString), .text(operation.family),
                      .text(operation.stream), .text(operation.previous?.uuidString ?? ""),
                      .blob(bytes), .blob(digest(bytes, scope))])
            return record
        }
    }

    func record(_ id: UUID, in scope: WriteScope) throws -> JournalRecord? {
        try transaction { try record(id, in: scope, db: $0) }
    }

    func pending(_ family: String, in scope: WriteScope) throws -> [JournalRecord] {
        try transaction { db in
            try records(db, scope, "AND family = ? AND settled = 0 ORDER BY seq", [.text(family)])
        }
    }

    /// Return the outstanding user action or its most recent outcome.
    /// Playback in the same stream stays ordered but is a separate producer.
    func latest(_ stream: String, among families: [String], in scope: WriteScope) throws -> JournalRecord? {
        try transaction { try latest(stream, among: families, pendingOnly: false, in: scope, db: $0) }
    }

    private func latest(_ stream: String, among families: [String], pendingOnly: Bool,
                        in scope: WriteScope, db: Database) throws -> JournalRecord? {
        guard !families.isEmpty else { throw JournalError.invalidOperation }
        let placeholders = Array(repeating: "?", count: families.count).joined(separator: ",")
        let clause = "AND stream = ? AND family IN (" + placeholders + ")" +
            (pendingOnly ? " AND settled = 0" : "") + " ORDER BY (settled = 0) DESC, seq DESC LIMIT 1"
        return try records(db, scope, clause, [.text(stream)] + families.map(Database.Argument.text)).first
    }

    /// The oldest ready head, or the first one to wake. A deferred head
    /// blocks only its own stream. No newer operation can overtake it.
    func head(in scope: WriteScope, now: Date, families: [String]? = nil) throws -> JournalRecord? {
        try transaction { db in
            // Filter by family after finding each stream's head. After a
            // downgrade this leaves unknown operations and their successors
            // untouched while other streams continue to recover.
            var clause = "AND seq IN (SELECT MIN(seq) FROM writes WHERE scope = ? AND settled = 0 GROUP BY stream)"
            var arguments = [Database.Argument.blob(scope.partition)]
            if let families {
                guard !families.isEmpty else { return nil }
                let parameters = Array(repeating: "?", count: families.count).joined(separator: ",")
                clause += " AND family IN (" + parameters + ")"
                arguments += families.map(Database.Argument.text)
            }
            clause += " ORDER BY CASE WHEN due <= ? THEN 0 ELSE due END, seq LIMIT 1"
            arguments.append(.real(now.timeIntervalSince1970))
            return try records(db, scope, clause, arguments).first
        }
    }

    /// Compare and swap both before dispatch and after the reply. A second
    /// worker, cancellation, or a process restart can never erase a receipt.
    @discardableResult
    func replace(_ current: JournalRecord, in scope: WriteScope,
                 changing: (inout JournalRecord) throws -> Void) throws -> JournalRecord {
        try transaction { db in
            guard !current.status.settled, let saved = try record(current.operation.id, in: scope, db: db),
                  saved == current else { throw JournalError.superseded }
            var next = saved
            try changing(&next)
            next.version = UUID()
            if next.status.settled {
                next.retryAt = nil
                next.checkpoint = nil
            }
            let bytes = try encode(next)
            // seq is the immutable admission order. A positive settled
            // value is the acknowledgement order in this partition and
            // family. Deferred titles can finish in any order.
            let order = next.status.settled ? try db.integer("""
                SELECT COALESCE(MAX(settled), 0) + 1 FROM writes WHERE scope = ? AND family = ?
                """, [.blob(scope.partition), .text(next.operation.family)]) : 0
            try db.run("""
                UPDATE writes SET settled = ?, due = ?, record = ?, digest = ?
                WHERE scope = ? AND id = ?
                """, [.integer(Int64(order)), .real(next.retryAt?.timeIntervalSince1970 ?? 0),
                      .blob(bytes), .blob(digest(bytes, scope)), .blob(scope.partition), .text(next.operation.id.uuidString)])
            if next.status.settled {
                // Keep recent receipts, including this one, plus any pending
                // predecessor. Reserve one slot for the newest admission so
                // an active player can still chain its next observation
                // while an older backlog drains.
                try db.run("""
                    WITH history AS (
                        SELECT seq, settled FROM writes WHERE scope = ? AND family = ? AND settled > 0
                    ), retained AS (
                        SELECT seq FROM history
                        ORDER BY (seq = (SELECT MAX(seq) FROM history)) DESC, settled DESC, seq DESC LIMIT 128
                    )
                    DELETE FROM writes WHERE seq IN (SELECT seq FROM history EXCEPT SELECT seq FROM retained)
                    AND id NOT IN (SELECT predecessor FROM writes WHERE scope = ? AND settled = 0)
                    """, [.blob(scope.partition), .text(next.operation.family), .blob(scope.partition)])
            }
            return next
        }
    }

    private func record(_ id: UUID, in scope: WriteScope, db: Database) throws -> JournalRecord? {
        try records(db, scope, "AND id = ?", [.text(id.uuidString)]).first
    }

    private func digest(_ bytes: Data, _ scope: WriteScope) -> Data {
        var hash = SHA256()
        hash.update(data: scope.partition)
        hash.update(data: bytes)
        return Data(hash.finalize())
    }

    private func encode(_ record: JournalRecord) throws -> Data {
        let encoder = PropertyListEncoder()
        encoder.outputFormat = .binary
        let bytes = try encoder.encode(record)
        guard bytes.count <= Self.maxRecordBytes else { throw JournalError.full }
        return bytes
    }

    private func records(_ db: Database, _ scope: WriteScope, _ clause: String,
                         _ args: [Database.Argument]) throws -> [JournalRecord] {
        var results = [JournalRecord]()
        try db.run("""
            SELECT record, digest, id, family, stream, predecessor, settled, due FROM writes WHERE scope = ?
            """ + " " + clause, [.blob(scope.partition)] + args) { row in
            let count = Int(sqlite3_column_bytes(row, 0))
            guard (1...Self.maxRecordBytes).contains(count), let pointer = sqlite3_column_blob(row, 0),
                  sqlite3_column_bytes(row, 1) == 32, let seal = sqlite3_column_blob(row, 1) else {
                throw JournalError.corrupt
            }
            let bytes = Data(bytes: pointer, count: count)
            guard digest(bytes, scope) == Data(bytes: seal, count: 32),
                  let record = try? PropertyListDecoder().decode(JournalRecord.self, from: bytes),
                  record.operation.id.uuidString == String(cString: sqlite3_column_text(row, 2)),
                  record.operation.family == String(cString: sqlite3_column_text(row, 3)),
                  record.operation.stream == String(cString: sqlite3_column_text(row, 4)),
                  (record.operation.previous?.uuidString ?? "") == String(cString: sqlite3_column_text(row, 5)),
                  sqlite3_column_int64(row, 6) >= 0,
                  record.status.settled == (sqlite3_column_int64(row, 6) > 0),
                  (record.retryAt?.timeIntervalSince1970 ?? 0) == sqlite3_column_double(row, 7),
                  (0...30).contains(record.failures) else { throw JournalError.corrupt }
            try record.operation.validate()
            results.append(record)
        }
        return results
    }

    private func transaction<T>(_ body: (Database) throws -> T) throws -> T {
        let manager = FileManager.default
        try manager.createDirectory(at: directory, withIntermediateDirectories: true,
                                    attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
        var folder = directory
        var resources = URLResourceValues()
        resources.isExcludedFromBackup = true
        try folder.setResourceValues(resources)
        let db = try Database(directory: folder)
        try db.run("PRAGMA synchronous = FULL")
        try db.run("PRAGMA fullfsync = ON")
        try db.run("BEGIN IMMEDIATE")
        do {
            switch try db.integer("PRAGMA user_version") {
            case 0:
                try db.run("""
                    CREATE TABLE writes (
                        seq INTEGER PRIMARY KEY, scope BLOB NOT NULL, id TEXT NOT NULL, family TEXT NOT NULL,
                        stream TEXT NOT NULL, predecessor TEXT NOT NULL, settled INTEGER NOT NULL, due REAL NOT NULL,
                        record BLOB NOT NULL, digest BLOB NOT NULL, UNIQUE(scope, id)
                    )
                    """)
                try db.run("CREATE INDEX pending_streams ON writes(scope, settled, stream, seq)")
                try db.run("CREATE INDEX receipts ON writes(scope, family, settled)")
                try db.run("PRAGMA user_version = 1")
            case 1: break
            default: throw JournalError.corrupt
            }
            let value = try body(db)
            try db.run("COMMIT")
            return value
        } catch {
            try? db.run("ROLLBACK")
            throw error
        }
    }
}

private final class Database {
    enum Argument { case text(String), integer(Int64), real(Double), blob(Data) }
    private let handle: OpaquePointer

    init(directory: URL) throws {
        // NOFOLLOW checks ancestor components too. App container paths
        // can start with an alias such as /var. Resolve only the container,
        // keeping the journal directory and database protected from links.
        guard let container = realpath(directory.deletingLastPathComponent().path, nil) else {
            throw JournalError.unavailable
        }
        defer { free(container) }
        let path = String(cString: container) + "/" + directory.lastPathComponent + "/operations.sqlite"
        var db: OpaquePointer?
        let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_NOFOLLOW
        guard sqlite3_open_v2(path, &db, flags, nil) == SQLITE_OK, let db else {
            sqlite3_close(db)
            throw JournalError.unavailable
        }
        handle = db
        sqlite3_busy_timeout(db, 1_000)
    }

    deinit { sqlite3_close(handle) }

    func integer(_ sql: String, _ args: [Argument] = []) throws -> Int {
        var value: Int?
        try run(sql, args) { value = Int(sqlite3_column_int64($0, 0)) }
        guard let value else { throw JournalError.corrupt }
        return value
    }

    func run(_ sql: String, _ args: [Argument] = [], row: (OpaquePointer) throws -> Void = { _ in }) throws {
        var statement: OpaquePointer?
        guard sqlite3_prepare_v2(handle, sql, -1, &statement, nil) == SQLITE_OK, let statement else {
            throw JournalError.unavailable
        }
        defer { sqlite3_finalize(statement) }
        let copy = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        for (index, value) in args.enumerated() {
            let i = Int32(index + 1)
            let code: Int32
            switch value {
            case .integer(let number): code = sqlite3_bind_int64(statement, i, number)
            case .real(let number): code = sqlite3_bind_double(statement, i, number)
            case .text(let text): code = sqlite3_bind_text(statement, i, text, -1, copy)
            case .blob(let data):
                code = data.withUnsafeBytes { sqlite3_bind_blob(statement, i, $0.baseAddress, Int32($0.count), copy) }
            }
            guard code == SQLITE_OK else { throw JournalError.unavailable }
        }
        while true {
            switch sqlite3_step(statement) {
            case SQLITE_ROW: try row(statement)
            case SQLITE_DONE: return
            case SQLITE_FULL: throw JournalError.full
            case SQLITE_CORRUPT, SQLITE_NOTADB: throw JournalError.corrupt
            default: throw JournalError.unavailable
            }
        }
    }
}
#endif
