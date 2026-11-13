import SwiftUI

/// The 36 × 20 switch of the design. The label is for assistive technology only.
struct GeneralSwitchStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Circle()
            .fill(configuration.isOn ? Palette.primaryLabel : Palette.surface)
            .frame(width: 16, height: 16)
            .padding(2)
            .frame(width: 36, height: 20, alignment: configuration.isOn ? .trailing : .leading)
            .background(configuration.isOn ? Palette.primaryFill : Palette.secondaryBorder, in: Capsule())
            .contentShape(Capsule())
            .onTapGesture { configuration.isOn.toggle() }
            .animation(.easeOut(duration: 0.15), value: configuration.isOn)
            .accessibilityRepresentation {
                Toggle(isOn: configuration.$isOn) { configuration.label }
            }
    }
}
