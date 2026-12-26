# Local playback dependency

Ferrex uses AVPlayer first and VideoLAN VLCKit for local format, subtitle and
track coverage. The iOS deployment target remains 17.0 (including iPhone 12).

`Package.swift` pins the upstream 2026-12-03 XCFramework archive and its SHA-256.
SwiftPM downloads and verifies the archive during the Apple build. Keep the
expanded framework outside the source checkout. The archive supports iOS
15 and newer. Linux portable checks exclude this Apple binary explicitly.
Apple compilation must import VLCKit unconditionally inside `#if os(iOS)` so
missing linkage cannot silently turn the required engine into a stub.

Upstream package at adoption:
https://github.com/videolan/vlckit/blob/b6c74182c7b73b497b0072ac6730a290508881ec/Package.swift

Upstream source and licensing:
https://code.videolan.org/videolan/VLCKit
https://github.com/videolan/vlckit/blob/b6c74182c7b73b497b0072ac6730a290508881ec/COPYING

VLCKit is LGPL-2.1-or-later. Preserve the dynamic framework, upstream notices
and corresponding-source access in distribution. This is an upstream VLC 4
prerelease, not a claim of stable-release or physical HDR acceptance. Changing
the archive/checksum requires native decode, track, seek and revocation checks.
Device installation requires a separately signed build.

The pinned upstream build recipe declares libVLC `18011914a`. Its
`modules/video_output/apple/VLCSampleBufferDisplay.m` is the modern CoreMedia
output, including transfer/primaries/matrix and mastering/content-light metadata
attachments. The local engine requests `samplebufferdisplay` explicitly rather
than silently falling back to the legacy OpenGL display. Hosted acceptance
requires a rendering AVSampleBufferDisplayLayer. This source path and simulator
layer assertion do not establish physical iPhone HDR luminance, Dolby Vision
profile support, channel routing, thermal behavior or energy use.
