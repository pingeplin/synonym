import SwiftUI

/// The choice between a QuickConnect ID and an address.
struct ConnectionMethodPicker: View {
    @Binding var useQuickConnect: Bool

    var body: some View {
        HStack(spacing: 0) {
            segment("QuickConnect ID", selects: true)
            segment("位址", selects: false)
        }
        .padding(2)
        .background(Palette.track, in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("連線方式")
    }

    private func segment(_ title: String, selects value: Bool) -> some View {
        let isSelected = useQuickConnect == value
        let shape = RoundedRectangle(cornerRadius: 6)
        return Button { useQuickConnect = value } label: {
            Text(title)
                .fontWeight(isSelected ? .medium : .regular)
                .frame(maxWidth: .infinity)
                .frame(height: 24)
                .background(isSelected ? Palette.fieldFill : .clear, in: shape)
                .overlay(shape.strokeBorder(isSelected ? Palette.secondaryBorder : .clear))
                .contentShape(shape)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}
