import AppKit
import SwiftUI

/// Draws a SwiftUI view into PNG files, one for each appearance, without showing a window.
@MainActor
struct ScreenRenderer {
    enum Scheme: String, CaseIterable {
        case light, dark

        var appearance: NSAppearance? {
            NSAppearance(named: self == .light ? .aqua : .darkAqua)
        }
    }

    struct Failure: Error, CustomStringConvertible {
        let description: String
    }

    static let scale = 2

    let directory: URL

    init(directory: URL) throws {
        self.directory = directory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        _ = NSApplication.shared
    }

    /// Writes `<name>-light.png` and `<name>-dark.png`. The same view instance is drawn twice.
    @discardableResult
    func render(_ view: some View, name: String) async throws -> [Scheme: Data] {
        let host = NSHostingView(rootView: view.background(Color(nsColor: .windowBackgroundColor)))
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: host.fittingSize),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.close() }

        var files: [Scheme: Data] = [:]
        for scheme in Scheme.allCases {
            window.appearance = scheme.appearance
            try await settle(host, in: window)
            let png = try capture(host)
            try png.write(to: directory.appendingPathComponent("\(name)-\(scheme.rawValue).png"))
            files[scheme] = png
        }
        guard !window.isVisible, !NSApplication.shared.isActive, Self.onScreenWindowCount() == 0 else {
            throw Failure(description: "the render showed a window or activated the test runner")
        }
        return files
    }

    /// The windows of this process that the window server shows now.
    private static func onScreenWindowCount() -> Int {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[CFString: Any]] ?? []
        let pid = ProcessInfo.processInfo.processIdentifier
        return windows.filter { ($0[kCGWindowOwnerPID] as? Int32) == pid }.count
    }

    private func settle(_ host: NSView, in window: NSWindow) async throws {
        for _ in 0..<3 {
            try await Task.sleep(nanoseconds: 20_000_000)
            window.setContentSize(host.fittingSize)
            host.layoutSubtreeIfNeeded()
        }
    }

    private func capture(_ host: NSView) throws -> Data {
        let size = host.bounds.size
        guard size.width >= 1, size.height >= 1 else {
            throw Failure(description: "the view has no size")
        }
        guard let bitmap = NSBitmapImageRep(
            bitmapDataPlanes: nil,
            pixelsWide: Int(size.width) * Self.scale,
            pixelsHigh: Int(size.height) * Self.scale,
            bitsPerSample: 8,
            samplesPerPixel: 4,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: .deviceRGB,
            bytesPerRow: 0,
            bitsPerPixel: 0
        ) else {
            throw Failure(description: "no bitmap for \(size)")
        }
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        guard Self.hasContent(bitmap) else {
            throw Failure(description: "the render has one colour only")
        }
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw Failure(description: "no PNG data")
        }
        return png
    }

    private static func hasContent(_ bitmap: NSBitmapImageRep) -> Bool {
        guard let data = bitmap.bitmapData else { return false }
        let bytesPerPixel = bitmap.bitsPerPixel / 8
        let first = UnsafeRawBufferPointer(start: data, count: bytesPerPixel)
        for row in 0..<bitmap.pixelsHigh {
            let line = data + row * bitmap.bytesPerRow
            for column in 0..<bitmap.pixelsWide {
                let pixel = UnsafeRawBufferPointer(start: line + column * bytesPerPixel, count: bytesPerPixel)
                if !pixel.elementsEqual(first) {
                    return true
                }
            }
        }
        return false
    }
}
