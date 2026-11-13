import SwiftUI

/// The column of a pane below the page title.
struct AccountPaneColumn<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            content
        }
        .padding(.top, 14)
    }
}

/// The buttons of a pane, at the right.
struct AccountPaneActions<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        HStack(spacing: 8) {
            Spacer(minLength: 0)
            content
        }
        .padding(.top, 4)
    }
}

/// The heading of a pane that asks the user for a decision.
struct AccountPaneHeading: View {
    let title: String

    var body: some View {
        HStack(spacing: 8) {
            StatusSign(tone: .warning)
            Text(title).fontWeight(.semibold)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// A failure message with the error sign.
struct AccountErrorMessage: View {
    let message: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "exclamationmark.circle")
            Text(message).fixedSize(horizontal: false, vertical: true)
        }
        .foregroundStyle(Palette.error)
    }
}
