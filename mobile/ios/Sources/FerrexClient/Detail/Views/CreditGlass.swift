import SwiftUI
import UIKit

/// Use the hero's decoded image as soft light behind the credits. Keep the
/// crop fixed as the drawer slides, without requesting another image size.
struct CreditLight: View {
    let image: UIImage
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        if !opaque && contrast == .standard {
            GeometryReader { frame in
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
                    .frame(width: frame.size.width, height: 720)
                    .clipped()
                    .blur(radius: 16, opaque: true)
                    .opacity(0.21)
                    .mask {
                        LinearGradient(colors: [.clear, .black, .black, .clear],
                                       startPoint: .top, endPoint: .bottom)
                    }
            }
            .clipped()
            .mask { LinearGradient(colors: [.black, .black, .black, .black, .clear],
                                   startPoint: .top, endPoint: .bottom) }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}

/// Only the backing transmits light. The photos, text and controls above
/// it keep their original contrast, even while the drawer retracts.
struct CreditGlass: View {
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        Self.surface(opaque: opaque || contrast == .increased)
            .overlay(alignment: .top) { Self.edge }
            .overlay(alignment: .bottom) { Self.foot }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }

    // The artwork is already diffused. Tint it once, without a second
    // blur or an offscreen copy of the scrolling content.
    @ViewBuilder
    static func surface(opaque: Bool) -> some View {
        if opaque {
            DetailPalette.raised
        } else {
            ZStack {
                LinearGradient(colors: [DetailPalette.raised.opacity(0.58), DetailPalette.canvas.opacity(0.38)],
                               startPoint: .topLeading, endPoint: .bottomTrailing)
                LinearGradient(stops: [
                    .init(color: .white.opacity(0.085), location: 0),
                    .init(color: .white.opacity(0.016), location: 0.35),
                    .init(color: .clear, location: 0.36),
                    .init(color: .clear, location: 0.68),
                    .init(color: .white.opacity(0.045), location: 0.81),
                    .init(color: .clear, location: 1)
                ], startPoint: .topLeading, endPoint: UnitPoint(x: 1, y: 0.38))
            }
        }
    }

    static var edge: some View {
        LinearGradient(colors: [.white.opacity(0.38), .white.opacity(0.82), DetailPalette.accent.opacity(0.36),
                                .white.opacity(0.16), .white.opacity(0.42)],
                       startPoint: .leading, endPoint: .trailing)
            .frame(height: 1)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }

    static var foot: some View {
        VStack(spacing: 0) {
            Color.black.opacity(0.38)
            edge.opacity(0.62)
        }
        .frame(height: 2)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Photos and monograms share one rim. The extra ring and arrow also
/// identify a selected person without depending on color.
struct CreditPortraitRim: View {
    let selected: Bool
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            Circle().strokeBorder(
                LinearGradient(colors: selected ? [.white, DetailPalette.accent, DetailPalette.accent]
                               : [.white.opacity(0.78), .white.opacity(0.15), .white.opacity(0.42)],
                               startPoint: .topLeading, endPoint: .bottomTrailing),
                lineWidth: selected ? 2.5 : (contrast == .increased ? 2 : 1)
            )
            if selected {
                Circle().strokeBorder(DetailPalette.canvas, lineWidth: 1.5).padding(2.5)
                Image(systemName: "chevron.down")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(DetailPalette.canvas)
                    .frame(width: 18, height: 18)
                    .background(DetailPalette.accent, in: Circle())
                    .overlay { Circle().strokeBorder(DetailPalette.canvas, lineWidth: 1.5) }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}
