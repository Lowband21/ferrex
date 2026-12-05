import Foundation
import FerrexDesign

/// The app's name, version and build, from its Info.plist. Development builds
/// carry a placeholder version; `build.py release` injects the landing queue's
/// version and code. A missing or unexpanded value reads as not set.
public struct AppBuildInfo: Equatable, Sendable {
    public let displayName: String
    public let version: String?
    public let build: String?

    public init(displayName: String = "Ferrex", version: String?, build: String?) {
        self.displayName = Self.cleaned(displayName) ?? "Ferrex"
        self.version = Self.cleaned(version)
        self.build = Self.cleaned(build)
    }

    public init(infoDictionary: [String: Any]?) {
        let info = infoDictionary ?? [:]
        self.init(displayName: info["CFBundleDisplayName"] as? String ?? info["CFBundleName"] as? String ?? "Ferrex",
                  version: info["CFBundleShortVersionString"] as? String,
                  build: info["CFBundleVersion"] as? String)
    }

    /// This app's bundle.
    public static var main: AppBuildInfo { AppBuildInfo(infoDictionary: Bundle.main.infoDictionary) }

    /// "Version 0.47.0 (360)", or an explicit unknown state.
    public var versionText: String {
        guard let version else { return "Version not set in this build" }
        return build.map { "Version \(version) (\($0))" } ?? "Version \(version)"
    }

    private static func cleaned(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty,
              !trimmed.contains("$(") else { return nil }
        return trimmed
    }
}

/// One open-source component's notice, as the About page shows it.
public struct ThirdPartyNotice: Identifiable, Equatable, Sendable {
    public struct Reference: Equatable, Sendable {
        public let title: String
        public let url: URL
    }

    public let id: String
    public let name: String
    /// SPDX expression.
    public let license: String
    /// What it does in Ferrex and which release is included.
    public let summary: String
    public let notice: String
    public let links: [Reference]
    /// The full license text, when the license asks for it to accompany the work.
    public let licenseText: String?
}

extension ThirdPartyNotice {
    /// Ferrex itself.
    public static let ferrex = ThirdPartyNotice(
        id: "ferrex", name: "Ferrex", license: "MIT OR Apache-2.0",
        summary: "This app and its shared Rust core.",
        notice: "Ferrex is dual-licensed under the MIT License and the Apache License, Version 2.0, at your option.",
        links: [
            Reference(title: "Source code", url: URL(string: "https://github.com/Lowband21/ferrex")!),
            Reference(title: "MIT License", url: URL(string: "https://opensource.org/license/mit")!),
            Reference(title: "Apache License 2.0", url: URL(string: "https://www.apache.org/licenses/LICENSE-2.0")!),
        ],
        licenseText: nil)

    /// VideoLAN VLCKit, pinned in Package.swift (see Dependencies/VLCKit.md).
    public static let vlcKit = ThirdPartyNotice(
        id: "vlckit", name: "VLCKit", license: "LGPL-2.1-or-later",
        summary: "Plays local formats, subtitles and tracks that AVPlayer does not. Ferrex includes the unmodified "
            + "upstream VideoLAN VLCKit 4.0 prerelease (VLCKit-4.0-20261203-1741) as a dynamic framework.",
        notice: """
            VLCKit is free software; you can redistribute it and/or modify it under the terms of the GNU Lesser \
            General Public License as published by the Free Software Foundation; either version 2.1 of the License, \
            or (at your option) any later version.

            VLCKit is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the \
            implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU Lesser General \
            Public License for more details.

            The corresponding source code is available from VideoLAN. Ferrex adopted the upstream package at \
            revision b6c74182c7b73b497b0072ac6730a290508881ec, whose build recipe declares libVLC 18011914a. \
            Copyright notices are in the upstream COPYING file and source.
            """,
        links: [
            Reference(title: "Source code", url: URL(string: "https://code.videolan.org/videolan/VLCKit")!),
            Reference(title: "Upstream package at this revision",
                 url: URL(string: "https://github.com/videolan/vlckit/blob/b6c74182c7b73b497b0072ac6730a290508881ec/Package.swift")!),
            Reference(title: "VLCKit license (COPYING)",
                 url: URL(string: "https://github.com/videolan/vlckit/blob/b6c74182c7b73b497b0072ac6730a290508881ec/COPYING")!),
            Reference(title: "Included framework archive",
                 url: URL(string: "https://download.videolan.org/cocoapods/unstable/VLCKit-4.0-20261203-1741.zip")!),
        ],
        licenseText: SettingsLicenseTexts.lgpl21)

    /// Google FlatBuffers, pinned in Package.swift.
    public static let flatBuffers = ThirdPartyNotice(
        id: "flatbuffers", name: "FlatBuffers", license: "Apache-2.0",
        summary: "Reads Ferrex server data. google/flatbuffers v25.12.19 "
            + "(revision 7e163021e59cca4f8e1e35a7c828b5c6b7915953).",
        notice: """
            Copyright Google Inc.

            Licensed under the Apache License, Version 2.0 (the "License"); you may not use this file except in \
            compliance with the License. You may obtain a copy of the License at \
            http://www.apache.org/licenses/LICENSE-2.0

            Unless required by applicable law or agreed to in writing, software distributed under the License is \
            distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or \
            implied. See the License for the specific language governing permissions and limitations under the License.
            """,
        links: [
            Reference(title: "Source code", url: URL(string: "https://github.com/google/flatbuffers")!),
            Reference(title: "Apache License 2.0", url: URL(string: "https://www.apache.org/licenses/LICENSE-2.0")!),
        ],
        licenseText: nil)

    /// The Inter typeface, listed only while FerrexDesign bundles it.
    public static let inter = ThirdPartyNotice(
        id: "inter", name: "Inter", license: "OFL-1.1",
        summary: "The app's typeface.",
        notice: """
            Copyright 2020 The Inter Project Authors (https://github.com/rsms/inter).

            This Font Software is licensed under the SIL Open Font License, Version 1.1.
            """,
        links: [
            Reference(title: "Source", url: URL(string: "https://github.com/rsms/inter")!),
            Reference(title: "SIL Open Font License 1.1", url: URL(string: "https://openfontlicense.org")!),
        ],
        licenseText: nil)

    /// The Rust crates linked into the native core.
    ///
    /// Seam U7: a per-crate license inventory needs generating at build time;
    /// until release tooling bundles one, this entry says so instead of listing
    /// licenses by hand.
    public static let rustComponents = ThirdPartyNotice(
        id: "rust-components", name: "Rust components", license: "Various",
        summary: "Open-source Rust crates linked into Ferrex's native core.",
        notice: "Each crate keeps its own license. A per-crate license inventory is not included in this build.",
        links: [],
        licenseText: nil)

    /// The notices for what this build ships, given FerrexDesign's font manifest.
    public static func bundled(fontFiles: [String]) -> [ThirdPartyNotice] {
        var notices: [ThirdPartyNotice] = [.vlcKit, .flatBuffers]
        if fontFiles.contains(where: { $0.lowercased().hasPrefix("inter") }) { notices.append(.inter) }
        notices.append(.rustComponents)
        return notices
    }

    /// The notices for this build.
    public static func bundled() -> [ThirdPartyNotice] {
        bundled(fontFiles: (try? FerrexBundledFonts.manifest()) ?? [])
    }
}
