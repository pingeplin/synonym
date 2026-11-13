import SwiftUI

/// The first row of the popover: status sign, title, and a trailing control.
struct MenuStatusRow<Trailing: View>: View {
    let tone: StatusTone
    let title: String
    @ViewBuilder let trailing: Trailing

    var body: some View {
        HStack(spacing: 8) {
            StatusSign(tone: tone)
            Text(title)
                .fontWeight(.semibold)
                .lineLimit(1)
            Spacer(minLength: 0)
            trailing
                // The control is taller than the text line. The negative padding keeps the row at text height.
                .padding(.vertical, -2)
                .padding(.trailing, -4)
        }
    }
}
