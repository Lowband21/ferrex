import Foundation
import UIKit
import XCTest
@testable import FerrexClient

final class SettingsPreferenceStoreTests: XCTestCase {
    private static let layout = AccountPreferenceKey<String>("browse.layout", default: "posters")
    private static let counter = DevicePreferenceKey<Int>("test.counter", default: 7)

    /// A value written through one store is read by a new store on the same
    /// suite (a relaunch), and unknown keys read as their defaults.
    @MainActor
    func testDevicePreferencesPersistAcrossStoreInstances() {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        XCTAssertEqual(store.value(Self.counter), 7)
        XCTAssertEqual(store.value(SettingsPreferenceKeys.playerOrientation), PlayerOrientationPreference())
        let portrait = PlayerOrientationPreference(locked: true, orientation: .portrait)
        store.set(portrait, for: SettingsPreferenceKeys.playerOrientation)
        store.set(42, for: Self.counter)

        let relaunched = UserDefaultsPreferenceStore(suiteName: suite)
        XCTAssertEqual(relaunched.value(SettingsPreferenceKeys.playerOrientation), portrait)
        XCTAssertEqual(relaunched.value(Self.counter), 42)
        relaunched.reset(Self.counter)
        XCTAssertEqual(UserDefaultsPreferenceStore(suiteName: suite).value(Self.counter), 7)
    }

    /// Account preferences belong to one account on one server: two accounts
    /// on one server, one account on two servers and the device never share a
    /// value, and length framing keeps ("a", "bc") apart from ("ab", "c").
    @MainActor
    func testAccountPreferencesAreScopedPerServerAndAccount() {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let alice = AccountPreferenceScope(server: "https://media.example", account: "alice")
        let bob = AccountPreferenceScope(server: "https://media.example", account: "bob")
        let aliceElsewhere = AccountPreferenceScope(server: "https://other.example", account: "alice")
        let framedA = AccountPreferenceScope(server: "a", account: "bc")
        let framedB = AccountPreferenceScope(server: "ab", account: "c")

        store.set("wide", for: Self.layout, in: alice)
        store.set("grid", for: Self.layout, in: framedA)
        XCTAssertEqual(store.value(Self.layout, in: alice), "wide")
        XCTAssertEqual(store.value(Self.layout, in: bob), "posters")
        XCTAssertEqual(store.value(Self.layout, in: aliceElsewhere), "posters")
        XCTAssertEqual(store.value(Self.layout, in: framedA), "grid")
        XCTAssertEqual(store.value(Self.layout, in: framedB), "posters")
        XCTAssertNotEqual(framedA.storageDigest, framedB.storageDigest)
        XCTAssertEqual(store.value(Self.counter), 7, "Account writes never reach device preferences")

        store.set("posters-small", for: Self.layout, in: bob)
        let relaunched = UserDefaultsPreferenceStore(suiteName: suite)
        XCTAssertEqual(relaunched.value(Self.layout, in: alice), "wide")
        XCTAssertEqual(relaunched.value(Self.layout, in: bob), "posters-small")
        relaunched.reset(Self.layout, in: bob)
        XCTAssertEqual(relaunched.value(Self.layout, in: bob), "posters")
        XCTAssertEqual(relaunched.value(Self.layout, in: alice), "wide")
    }

    /// Forgetting one account keeps the device's and every other account's
    /// preferences, and storage never holds a raw server or account identity.
    @MainActor
    func testRemovingOneAccountKeepsTheRestAndStoresOnlyDigests() throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let alice = AccountPreferenceScope(server: "https://media.example", account: "alice-0001")
        let bob = AccountPreferenceScope(server: "https://media.example", account: "bob-0002")
        store.set("wide", for: Self.layout, in: alice)
        store.set("wide", for: Self.layout, in: bob)
        store.set(1, for: Self.counter)

        let keys = try XCTUnwrap(UserDefaults(suiteName: suite)).dictionaryRepresentation().keys
        let stored = keys.filter { $0.hasPrefix(UserDefaultsPreferenceStore.keyPrefix) }
        XCTAssertEqual(stored.count, 3)
        for key in stored {
            XCTAssertFalse(key.contains("alice") || key.contains("bob") || key.contains("media.example"), key)
        }
        XCTAssertEqual(alice.storageDigest.count, 64)

        store.removeAll(in: alice)
        XCTAssertEqual(store.value(Self.layout, in: alice), "posters")
        XCTAssertEqual(store.value(Self.layout, in: bob), "wide")
        XCTAssertEqual(store.value(Self.counter), 1)
    }

    /// A value that no longer decodes reads as the key's default.
    @MainActor
    func testUnreadableValuesReadAsTheirDefault() throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defaults.set(Data("not json".utf8), forKey: UserDefaultsPreferenceStore.storageKey(device: "test.counter"))
        XCTAssertEqual(store.value(Self.counter), 7)
        defaults.set(Data(#"{"value":{"locked":false,"orientation":"upsideDown"}}"#.utf8),
                     forKey: UserDefaultsPreferenceStore.storageKey(device: "player.orientation"))
        XCTAssertEqual(store.value(SettingsPreferenceKeys.playerOrientation),
                       PlayerOrientationPreference(locked: false, orientation: .landscapeRight),
                       "An unknown orientation reads as landscape and keeps the lock, as on Android")
    }

    /// Android's lock semantics: locked to landscape by default; the player's
    /// lock keeps its current orientation; settings choices keep the
    /// landscape side and unlocking remembers the last locked orientation.
    func testPlayerOrientationChoicesKeepAndroidLockSemantics() {
        let initial = PlayerOrientationPreference()
        XCTAssertTrue(initial.locked)
        XCTAssertEqual(initial.orientation, .landscapeRight)
        XCTAssertEqual(initial.choice, .landscape)
        XCTAssertEqual(initial.supportedInterfaceOrientations, .landscapeRight)

        let lockedLeft = initial.withLock(false, current: .portrait).withLock(true, current: .landscapeLeft)
        XCTAssertEqual(lockedLeft, PlayerOrientationPreference(locked: true, orientation: .landscapeLeft))
        let unlocked = lockedLeft.choosing(.followDevice)
        XCTAssertEqual(unlocked, PlayerOrientationPreference(locked: false, orientation: .landscapeLeft))
        XCTAssertEqual(unlocked.choice, .followDevice)
        XCTAssertEqual(unlocked.supportedInterfaceOrientations, .allButUpsideDown)
        XCTAssertEqual(unlocked.choosing(.landscape).orientation, .landscapeLeft)
        let portrait = unlocked.choosing(.portrait)
        XCTAssertEqual(portrait.choice, .portrait)
        XCTAssertEqual(portrait.choosing(.landscape), PlayerOrientationPreference(locked: true, orientation: .landscapeRight))
    }
}
