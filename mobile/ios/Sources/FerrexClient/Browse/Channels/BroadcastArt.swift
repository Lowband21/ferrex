import SwiftUI

/// Programme art is drawn locally. No URL from the guide crosses into the
/// image loader. The stable UTF-16 seed agrees with desktop and Android.
struct BroadcastArt: View {
    let programme: Broadcast.Airing

    var body: some View {
        let seed = programme.title.utf16.reduce(UInt32.zero) { $0 &* 31 &+ UInt32($1) }
        Canvas { context, bounds in
            guard bounds.width > 0, bounds.height > 0 else { return }
            let art = BroadcastPrint(context: context, size: bounds, genre: programme.genre, seed: Int(seed))
            art.draw(programme.genre)
        }
        .aspectRatio(16 / 9, contentMode: .fit)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityHidden(true)
    }
}

private struct BroadcastPrint {
    var context: GraphicsContext
    let w, x: CGFloat
    let seed: Int
    let sky, mist, light, night: Color

    init(context: GraphicsContext, size: CGSize, genre: String, seed: Int) {
        self.context = context
        self.seed = seed
        let k = size.height / 180
        w = size.width / k
        x = w * (0.55 + CGFloat(seed % 23) / 100)
        let palettes = [
            [0x261d48, 0xd05c7c, 0xffcc89, 0x171833],
            [0x114454, 0x63bfaf, 0xffe8a0, 0x0d2836],
            [0x172758, 0x578cd6, 0xffad75, 0x121e38],
            [0x513042, 0xec7759, 0xffdd85, 0x311e37],
            [0x29205a, 0x888be0, 0xf4cccc, 0x19183c],
            [0x244854, 0x91bfd5, 0xffe1b2, 0x172733]
        ]
        let offset = ["film", "series", "news", "sport"].firstIndex(of: genre) ?? 4
        let shades = palettes[(offset + (seed % 3) * 2) % 6].map { rgb in
            Color(red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255, blue: Double(rgb & 255) / 255)
        }
        (sky, mist, light, night) = (shades[0], shades[1], shades[2], shades[3])
        self.context.scaleBy(x: k, y: k)
    }

    func draw(_ genre: String) {
        let ground = Path(CGRect(x: 0, y: 0, width: w, height: 180))
        context.fill(ground, with: .linearGradient(Gradient(colors: [sky, mist]), startPoint: .zero, endPoint: CGPoint(x: 0, y: 140)))
        switch genre {
        case "series": coast()
        case "news": city()
        case "film": cinema()
        case "sport": track()
        default:
            disc(light, x, 89, 35)
            for n in 0..<13 { ring(n % 3 == 1 ? light.opacity(0.65) : sky, x, 89, 45 + CGFloat(n * 13), 4) }
            shape(night.opacity(0.68), [(0, 34), (x, 89), (0, 156)])
        }
    }

    private func shape(_ ink: Color, _ points: [(CGFloat, CGFloat)]) {
        var path = Path()
        path.move(to: CGPoint(x: points[0].0, y: points[0].1))
        for p in points.dropFirst() { path.addLine(to: CGPoint(x: p.0, y: p.1)) }
        path.closeSubpath()
        context.fill(path, with: .color(ink))
    }

    private func box(_ ink: Color, _ left: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat) {
        context.fill(Path(CGRect(x: left, y: y, width: width, height: height)), with: .color(ink))
    }

    private func circle(_ x: CGFloat, _ y: CGFloat, _ radius: CGFloat) -> Path {
        Path(ellipseIn: CGRect(x: x - radius, y: y - radius, width: 2 * radius, height: 2 * radius))
    }

    private func disc(_ color: Color, _ x: CGFloat, _ y: CGFloat, _ r: CGFloat) {
        context.fill(circle(x, y, r), with: .color(color))
    }

    private func ring(_ color: Color, _ x: CGFloat, _ y: CGFloat, _ r: CGFloat, _ line: CGFloat) {
        context.stroke(circle(x, y, r), with: .color(color), lineWidth: line)
    }

    private func coast() {
        disc(light.opacity(0.09), x, 76, 58)
        disc(light, x, 76, 37)
        let peaks: [(CGFloat, CGFloat, Color)] = [
            (w * 0.26, 35, sky.opacity(0.45)), (w * 0.9, 56, sky.opacity(0.78)), (w * 0.12, 67, night)
        ]
        for (a, h, ink) in peaks {
            shape(ink, [(0, 120), (0, h + 33), (a - 68, h + 34), (a - 31, h + 19),
                        (a - 21, h + 24), (a, h), (a + 36, h + 33), (a + 44, h + 30),
                        (a + 92, h + 51), (w, h + 23), (w, 120)])
        }
        box(mist, 0, 112, w, 68)
        for i in 0..<15 {
            let y = 113 + CGFloat(i) * 4.6
            let length = 6 + CGFloat((i * 33 + 31) % 55)
            let left = x - length * 0.6 + CGFloat((i * 87) % 21) - 9
            box(light.opacity(0.84), left, y, length, 1.7)
            box(sky.opacity(Double(i) / 19), 0, y + 1.8, w, 1.5)
        }
        shape(sky, [(0, 104), (w * 0.32, 119), (0, 124)])
        shape(night, [(w, 85), (w * 0.84, 113), (w * 0.62, 129), (w, 138)])
        shape(night, [(0, 131), (w * 0.22, 158), (w * 0.74, 180), (0, 180)])
    }

    private func city() {
        disc(light, x, 66, 38)
        for (j, ink) in [mist, sky, night].enumerated() {
            var left: CGFloat = -4
            for i in 0..<24 {
                let n = (seed % 97 + i * 71 + j * 49 + i * i * 7) % 97
                let width = 10 + CGFloat(n % 18)
                let y = 43 + CGFloat(j * 28 + n % 59)
                box(ink, left, y, width, 180 - y)
                if n % 4 == 1 { box(ink, left + width / 2, y - 17, 1.4, 18) }
                for k in 1..<10 where (k + i * 3 + j) % 4 != 0 {
                    box(light.opacity(j == 2 ? 0.7 : 0.28), left + 4, y + CGFloat(k * 7), min(8, width - 8), 1.75)
                }
                left += width - 0.25
                if left > w { break }
            }
        }
    }

    private func cinema() {
        for i in 0..<28 {
            let y = CGFloat((i * 31 + i * i * 7 + 9) % 113)
            disc(light.opacity(0.53), CGFloat((i * 107 + 43) % 317), y, 0.6 + CGFloat(i % 3) * 0.34)
        }
        disc(light, x, 72, 43)
        for i in 0..<9 { box(mist, x - 47, 76 + CGFloat(i) * 4.75, 94, 1 + CGFloat(i) * 0.29) }
        shape(sky, [(0, 134), (w, 101), (w, 180), (0, 180)])
        shape(night, [(0, 112), (w, 149), (w, 180), (0, 180)])
        for n in 0..<2 {
            let a: CGFloat = n == 0 ? 23 : w - 47
            let rise: CGFloat = n == 0 ? -0.29 : 0.21
            shape(night, [(a, 0), (a + 26, 0), (a + 26 + rise * 180, 180), (a + rise * 180, 180)])
            for i in 0..<13 { box(mist, a + 6 + rise * CGFloat(i * 15), CGFloat(i * 15), 12, 8) }
        }
    }

    private func track() {
        for i in 0..<8 {
            let radius = 74 + CGFloat(i * 21)
            ring(i % 2 == 0 ? sky : night, w * 0.7, -23, radius, 22)
            ring(light.opacity(0.8), w * 0.7, -23, radius, 1.9)
        }
        var line = Path()
        line.move(to: CGPoint(x: x - 57, y: 0))
        line.addLine(to: CGPoint(x: x + 31, y: 180))
        context.stroke(line, with: .color(light.opacity(0.68)), lineWidth: 7)
        for (i, offset) in [17, -12, 71, -44].enumerated() {
            let p = x + CGFloat(offset)
            let y = 62 + CGFloat(i * 20)
            box(mist, p - 44, y - 1.5, 44, 3)
            disc(light, p, y, 6)
        }
    }
}
