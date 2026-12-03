import SwiftUI

struct AboutTab: View {
    @ObservedObject var updates: UpdateModel

    var body: some View {
        SettingsPage(title: SettingsTab.about.title) {
            HStack(spacing: 14) {
                AboutIcon()
                VStack(alignment: .leading, spacing: 2) {
                    Text("Synonym").font(.system(size: 24, weight: .medium, design: .serif))
                    Text("版本 \(updates.currentVersion)")
                        .monospacedDigit()
                        .foregroundStyle(Palette.secondaryText)
                }
                Spacer(minLength: 0)
                if updates.state != .unavailable {
                    Button("檢查更新", action: updates.check)
                        .buttonStyle(.synonymSecondary)
                        .disabled(!updates.canCheck)
                }
            }
            .padding(.vertical, 16)
            UpdateStatusView(updates: updates)
            Divider().overlay(Palette.divider)
            Text("非官方的 Synology Drive 用戶端，macOS 專用。與 Synology Inc. 沒有關係。")
                .foregroundStyle(Palette.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 12)
        }
    }
}

private struct UpdateStatusView: View {
    @ObservedObject var updates: UpdateModel

    var body: some View {
        if let text = updates.state.statusText {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Text(text)
                        .foregroundStyle(updates.state.isFailure ? Palette.error : Palette.secondaryText)
                        .monospacedDigit()
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    actions
                }
                if updates.isWaitingForTransfers {
                    Text("等目前的傳輸結束後再安裝。")
                        .foregroundStyle(Palette.secondaryText)
                }
                if let fraction = updates.state.progress {
                    ProgressBar(fraction: fraction)
                }
            }
            .padding(.bottom, 16)
        }
    }

    @ViewBuilder
    private var actions: some View {
        switch updates.state {
        case .available(let release):
            notesLink(release)
            Button("下載更新", action: updates.download).buttonStyle(.synonymPrimary)
        case .downloading, .checking:
            Button("取消", action: updates.cancel).buttonStyle(.synonymSecondary)
        case .readyToInstall:
            Button("安裝並重新啟動", action: updates.installAndRelaunch)
                .buttonStyle(.synonymPrimary)
                .disabled(updates.isWaitingForTransfers)
        default:
            EmptyView()
        }
    }

    @ViewBuilder
    private func notesLink(_ release: UpdateRelease) -> some View {
        if let page = release.page {
            Link("版本說明", destination: page).foregroundStyle(Palette.text)
        }
    }
}

extension UpdateState {
    var statusText: String? {
        switch self {
        case .unavailable: "開發版不會檢查更新。"
        case .idle: nil
        case .checking: "正在檢查更新…"
        case .upToDate: "Synonym 已是最新版本。"
        case .available(let release): "有新版本 \(release.version)。"
        case .downloading(let release, let fraction): "正在下載 \(release.version)\(Self.percent(fraction))"
        case .extracting(let release, _): "正在準備 \(release.version)"
        case .readyToInstall(let release): "\(release.version) 已下載。Synonym 會關閉，安裝後再開啟。"
        case .installing(let release): "正在安裝 \(release.version)…"
        case .installed(let version): "已更新到 \(version)。"
        case .failed(let message): "無法更新：\(message)"
        }
    }

    var isFailure: Bool {
        if case .failed = self { true } else { false }
    }

    /// The bar is shown only while the size of the step is known.
    var progress: Double? {
        switch self {
        case .downloading(_, let fraction), .extracting(_, let fraction): fraction
        default: nil
        }
    }

    private static func percent(_ fraction: Double?) -> String {
        fraction.map { "（\(Int(($0 * 100).rounded(.down)))%）" } ?? ""
    }
}
