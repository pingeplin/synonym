import SwiftUI

/// One tab's page in the Settings window: a title, a status at the right, then the content.
struct SettingsPage<Status: View, Content: View>: View {
    let title: String
    @ViewBuilder let status: Status
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(title).font(.system(size: 15, weight: .semibold))
                Spacer()
                status
            }
            .padding(.bottom, 10)
            Divider().overlay(Palette.divider)
            content
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 18)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

extension SettingsPage where Status == EmptyView {
    init(title: String, @ViewBuilder content: () -> Content) {
        self.init(title: title, status: { EmptyView() }, content: content)
    }
}

/// One row of a settings page: a title and a note at the left, a control at the right.
struct SettingsRow<Control: View>: View {
    let title: String
    var note: String?
    var isLast = false
    @ViewBuilder let control: Control

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 16) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).fontWeight(.medium)
                    if let note {
                        Text(note)
                            .font(.system(size: 12))
                            .foregroundStyle(Palette.secondaryText)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 0)
                control
            }
            .padding(.vertical, 12)
            if !isLast {
                Divider().overlay(Palette.divider)
            }
        }
    }
}
