import SwiftUI

/// A value text with an up and a down button; a button is off at its end of the range.
struct GeneralStepper: View {
    let text: String
    let subject: String
    let value: Int
    let range: ClosedRange<Int>
    let step: Int
    let onChange: (Int) -> Void

    private let shape = RoundedRectangle(cornerRadius: 6)

    var body: some View {
        HStack(spacing: 8) {
            Text(text).monospacedDigit()
            VStack(spacing: 0) {
                half(.up, label: "增加\(subject)", target: value + step)
                Rectangle().fill(Palette.secondaryBorder).frame(height: 1)
                half(.down, label: "減少\(subject)", target: value - step)
            }
            .frame(width: 20)
            .background(Palette.secondaryFill, in: shape)
            .clipShape(shape)
            .overlay(shape.strokeBorder(Palette.secondaryBorder))
        }
    }

    private func half(_ direction: GeneralChevron.Direction, label: String, target: Int) -> some View {
        Button { onChange(clamp(target)) } label: {
            GeneralChevron(direction: direction)
                .stroke(Palette.text, style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
                .frame(width: 6, height: 3)
                .frame(width: 20, height: 13)
                .contentShape(Rectangle())
        }
        .buttonStyle(GeneralStepperButtonStyle())
        .disabled(clamp(target) == value)
        .accessibilityLabel(label)
    }

    private func clamp(_ target: Int) -> Int {
        min(max(target, range.lowerBound), range.upperBound)
    }
}

struct GeneralChevron: Shape {
    enum Direction {
        case up, down
    }

    let direction: Direction

    func path(in rect: CGRect) -> Path {
        let tip = direction == .up ? rect.minY : rect.maxY
        let base = direction == .up ? rect.maxY : rect.minY
        var path = Path()
        path.move(to: CGPoint(x: rect.minX, y: base))
        path.addLine(to: CGPoint(x: rect.midX, y: tip))
        path.addLine(to: CGPoint(x: rect.maxX, y: base))
        return path
    }
}

private struct GeneralStepperButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Palette.hover : .clear)
            .opacity(isEnabled ? 1 : 0.4)
    }
}
