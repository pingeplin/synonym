import SwiftUI

/// The filled button: one per screen, for the main action.
struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(Palette.primaryLabel)
            .padding(.horizontal, 14)
            .frame(height: 28)
            .background(Palette.primaryFill, in: RoundedRectangle(cornerRadius: 7))
            .opacity(isEnabled ? (configuration.isPressed ? 0.8 : 1) : 0.4)
            .contentShape(RoundedRectangle(cornerRadius: 7))
    }
}

/// The outlined button, for every other action.
struct SecondaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 12)
            .frame(height: 28)
            .background(Palette.secondaryFill, in: RoundedRectangle(cornerRadius: 7))
            .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Palette.secondaryBorder))
            .opacity(isEnabled ? (configuration.isPressed ? 0.7 : 1) : 0.4)
            .contentShape(RoundedRectangle(cornerRadius: 7))
    }
}

/// The small outlined button at the end of a list row.
struct CompactButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 10)
            .frame(height: 24)
            .background(Palette.secondaryFill, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Palette.secondaryBorder))
            .opacity(isEnabled ? (configuration.isPressed ? 0.7 : 1) : 0.4)
            .contentShape(RoundedRectangle(cornerRadius: 6))
    }
}

extension ButtonStyle where Self == PrimaryButtonStyle {
    static var synonymPrimary: PrimaryButtonStyle { PrimaryButtonStyle() }
}

extension ButtonStyle where Self == SecondaryButtonStyle {
    static var synonymSecondary: SecondaryButtonStyle { SecondaryButtonStyle() }
}

extension ButtonStyle where Self == CompactButtonStyle {
    static var synonymCompact: CompactButtonStyle { CompactButtonStyle() }
}

/// The 8-point status sign beside a status title.
struct StatusSign: View {
    let tone: StatusTone

    var body: some View {
        switch tone {
        case .ok: Circle().fill(Palette.ok).frame(width: 8, height: 8)
        case .error: Circle().fill(Palette.error).frame(width: 8, height: 8)
        case .idle: Circle().strokeBorder(Palette.secondaryText, lineWidth: 2).frame(width: 8, height: 8)
        case .busy: ProgressView().controlSize(.mini).frame(width: 10, height: 10)
        case .warning:
            Image(systemName: "triangle.fill").font(.system(size: 9)).foregroundStyle(Palette.warning)
        case .paused:
            HStack(spacing: 2) {
                Rectangle().frame(width: 2, height: 8)
                Rectangle().frame(width: 2, height: 8)
            }
            .foregroundStyle(Palette.secondaryText)
            .frame(width: 10, height: 10)
        }
    }
}

extension StatusTone {
    var titleColor: Color {
        switch self {
        case .ok, .idle, .busy, .paused: Palette.text
        case .warning: Palette.warning
        case .error: Palette.error
        }
    }
}
