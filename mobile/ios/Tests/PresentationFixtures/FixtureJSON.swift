import Foundation
import CoreFoundation

enum FixtureError: Error { case invalid(String) }
protocol FixtureDecodable { static func fixture(_ value: Any) throws -> Self }
func decode<T: FixtureDecodable>(_ value: Any) throws -> T { try T.fixture(value) }
func object(_ value: Any) throws -> [String: Any] {
    guard let result = value as? [String: Any] else { throw FixtureError.invalid("Expected object") }
    return result
}
func field(_ json: [String: Any], _ key: String) throws -> Any {
    guard let value = json[key] else { throw FixtureError.invalid("Missing field: \(key)") }
    return value
}
func variant(_ value: Any) throws -> (String, [String: Any]) {
    if let tag = value as? String { return (tag, [:]) }
    let json = try object(value)
    guard json.count == 1, let (tag, payload) = json.first else { throw FixtureError.invalid("Expected enum") }
    return (tag, try object(payload))
}
extension String: FixtureDecodable {
    static func fixture(_ value: Any) throws -> String {
        guard let result = value as? String else { throw FixtureError.invalid("Expected string") }
        return result
    }
}
extension Bool: FixtureDecodable {
    static func fixture(_ value: Any) throws -> Bool {
        guard let number = value as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else {
            throw FixtureError.invalid("Expected boolean")
        }
        return number.boolValue
    }
}
func integer<T: FixedWidthInteger>(_ value: Any) throws -> T {
    guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
          let result = T(number.stringValue) else { throw FixtureError.invalid("Expected exact integer") }
    return result
}
extension UInt64: FixtureDecodable { static func fixture(_ value: Any) throws -> Self { try integer(value) } }
extension UInt32: FixtureDecodable { static func fixture(_ value: Any) throws -> Self { try integer(value) } }
extension UInt16: FixtureDecodable { static func fixture(_ value: Any) throws -> Self { try integer(value) } }
extension UInt8: FixtureDecodable { static func fixture(_ value: Any) throws -> Self { try integer(value) } }
extension Int64: FixtureDecodable { static func fixture(_ value: Any) throws -> Self { try integer(value) } }
extension Int32: FixtureDecodable { static func fixture(_ value: Any) throws -> Self { try integer(value) } }
extension Double: FixtureDecodable {
    static func fixture(_ value: Any) throws -> Self {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else {
            throw FixtureError.invalid("Expected number")
        }
        return number.doubleValue
    }
}
extension Optional: FixtureDecodable where Wrapped: FixtureDecodable {
    static func fixture(_ value: Any) throws -> Self { value is NSNull ? nil : try Wrapped.fixture(value) }
}
extension Array: FixtureDecodable where Element: FixtureDecodable {
    static func fixture(_ value: Any) throws -> Self {
        guard let array = value as? [Any] else { throw FixtureError.invalid("Expected array") }
        return try array.map(Element.fixture)
    }
}
extension Data: FixtureDecodable {
    static func fixture(_ value: Any) throws -> Self { Data(try [UInt8].fixture(value)) }
}
