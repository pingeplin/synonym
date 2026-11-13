import SwiftUI

/// A text field of the account forms: a label above, an error below.
struct AccountField<Field: View>: View {
    let label: String
    var error: String?
    @ViewBuilder let field: Field

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(Palette.secondaryText)
            field
                .accessibilityLabel(label)
                .modifier(AccountFieldFrame())
            if let error {
                Text(error)
                    .font(.system(size: 11))
                    .foregroundStyle(Palette.error)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// The 28-point frame of a field, with a thick border when the field has the focus.
private struct AccountFieldFrame: ViewModifier {
    @Environment(\.isEnabled) private var isEnabled
    @FocusState private var isFocused: Bool

    func body(content: Content) -> some View {
        content
            .textFieldStyle(.plain)
            .focused($isFocused)
            .padding(.horizontal, 8)
            .frame(height: 28)
            .background(isEnabled ? Palette.fieldFill : Palette.sidebar, in: shape)
            .overlay(
                shape.strokeBorder(
                    isFocused ? Palette.text : Palette.secondaryBorder,
                    lineWidth: isFocused ? 2 : 1
                )
            )
    }

    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: 6)
    }
}
