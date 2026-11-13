import AppKit
import SwiftUI

/// The colours of the Synonym design, each with a light and a dark value.
enum Palette {
    static let text = Color(light: 0x0F1D40, dark: 0xF2F5F9)
    static let secondaryText = Color(light: 0x555A61, dark: 0xB4B8BE)
    static let surface = Color(light: 0xFAFBFD, dark: 0x1E1F22)
    static let sidebar = Color(light: 0xEDF0F5, dark: 0x18191C)
    static let selection = Color(light: 0xD8DEE7, dark: 0x33363C)
    static let hover = Color(light: 0xE3E8EF, dark: 0x33363C)
    static let border = Color(light: 0xCBD2DC, dark: 0x3A3C42)
    static let divider = Color(light: 0xD8DEE7, dark: 0x3A3C42)
    static let primaryFill = Color(light: 0x0F1D40, dark: 0x5CB8FF)
    static let primaryLabel = Color(light: 0xFFFFFF, dark: 0x0F1D40)
    static let secondaryFill = Color(light: 0xFFFFFF, dark: 0x2A2C30)
    static let secondaryBorder = Color(light: 0xC3CAD5, dark: 0x4A4D54)
    static let fieldFill = Color(light: 0xFFFFFF, dark: 0x2A2C30)
    static let track = Color(light: 0xE3E8EF, dark: 0x33363C)
    static let ok = Color(light: 0x1A7F45, dark: 0x6FDB93)
    static let warning = Color(light: 0x9A5B00, dark: 0xF2B94B)
    static let error = Color(light: 0xC4321F, dark: 0xFF8A75)
    static let okBackground = Color(light: 0xE4F3EA, dark: 0x1F3A2A)
    static let errorBackground = Color(light: 0xFBE9E6, dark: 0x44251F)
    static let sky = Color(light: 0x5CB8FF, dark: 0x5CB8FF)
}

extension Color {
    init(light: UInt32, dark: UInt32) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            return NSColor(rgb: isDark ? dark : light)
        })
    }
}

private extension NSColor {
    convenience init(rgb: UInt32) {
        self.init(
            srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255,
            green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255,
            alpha: 1
        )
    }
}
