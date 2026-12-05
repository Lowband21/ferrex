/// Colors the Android phone app hard-codes in components instead of reading a
/// shipped token. They are token gaps: each belongs in
/// `design/tokens/shipped.json`, and once it is there the role switches to
/// `FerrexTokens` and the literal leaves this file. Nothing else in the client
/// may carry a color literal.
enum FerrexUntokenedColors {
    /// `PhoneMediaColors.Line` (FerrexMobileMediaCards.kt).
    static let mediaLine = FerrexARGB(0xFF30_454B)
    /// `MobileMediaProgressBar` track (FerrexMobileMediaCards.kt).
    static let progressTrack = FerrexARGB(0xFF33_464B)
    /// `FerrexMobileWideMediaCard` surface (FerrexMobileMediaCards.kt).
    static let wideCardSurface = FerrexARGB(0xFF11_1B23)
    /// `FerrexMobileWideMediaCard` border (FerrexMobileMediaCards.kt).
    static let wideCardBorder = FerrexARGB(0xFF29_3C44)
    /// Navigation drawer scrim, `Color.Black.copy(alpha = .47f)` (PhoneNavigationShell.kt).
    static let drawerScrim = FerrexARGB(0xFF00_0000).withOpacity(0.47)
}
