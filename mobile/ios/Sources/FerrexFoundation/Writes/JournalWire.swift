#if os(iOS)
import Foundation

extension UUID {
    var journalID: String { uuidString.lowercased() }
    var isJournalID: Bool { self != Self.zero }
    private static let zero = UUID(uuid: (0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))
}

enum JournalWire {
    private struct Answer<Value: Decodable>: Decodable {
        let status: String
        let data: Value
        let error: String?
    }

    static func answer<T: Decodable>(_ type: T.Type, _ response: NativeResponse) throws -> T {
        let packet = try response.decodeJSON(Answer<T>.self)
        guard response.isSuccess, packet.status == "success", packet.error == nil else {
            throw NativeRequestError.undecodable
        }
        return packet.data
    }

    static func validID(_ value: String) -> Bool {
        guard let id = UUID(uuidString: value), id.journalID == value else { return false }
        return id.isJournalID
    }
}
#endif
