import AppKit
import SwiftUI

// Colours follow NetKit/UI/Theme.swift in the GlassNet iOS app: indigo accent, deep navy base, and the same
// good / warn / bad / secondary-text values in light and dark.
enum Theme {
    static let accent = Color.adaptive(light: 0x4F39F6, dark: 0x7C86FF)
    static let base = Color.adaptive(light: 0xF2F1FB, dark: 0x05060F)
    static let good = Color.adaptive(light: 0x059669, dark: 0x4ADE80)
    static let warn = Color.adaptive(light: 0xD97706, dark: 0xFBBF24)
    static let bad = Color.adaptive(light: 0xDC2626, dark: 0xFB4B55)
    static let secondary = Color.adaptive(light: 0x4A5565, dark: 0x99A1AF)
}

extension Color {
    static func adaptive(light: UInt32, dark: UInt32) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            let hex = isDark ? dark : light
            return NSColor(
                srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
                green: CGFloat((hex >> 8) & 0xFF) / 255,
                blue: CGFloat(hex & 0xFF) / 255,
                alpha: 1)
        })
    }
}

/// A frosted card on the navy base: material blur with a hairline edge, not a flat system grey box.
struct FrostedCard<Content: View>: View {
    @ViewBuilder var content: Content
    var body: some View {
        content
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(.ultraThinMaterial)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .stroke(Color.primary.opacity(0.08), lineWidth: 1)
            )
    }
}
