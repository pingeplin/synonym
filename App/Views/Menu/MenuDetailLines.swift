import SwiftUI

/// The connection route and traffic lines below the title.
struct MenuDetailLines: View {
    let lines: [String]

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(lines, id: \.self) { line in
                Text(line)
            }
        }
        .monospacedDigit()
        .foregroundStyle(Palette.secondaryText)
    }
}
