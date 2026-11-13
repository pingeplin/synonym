import AppKit
import SwiftUI

/// The "≃" mark on a 24-point grid: the tilde is the NAS, the bar is this Mac.
struct MarkGeometry {
    static let grid: CGFloat = 24
    static let lineWidth: CGFloat = 2.5

    let tilde: CGPath
    let tildeDash: [CGFloat]
    let strokes: [CGPath]
    let dot: CGRect?

    init(_ variant: MarkVariant) {
        let tilde = CGMutablePath()
        tilde.move(to: CGPoint(x: 4, y: 10.5))
        tilde.addCurve(to: CGPoint(x: 12, y: 9), control1: CGPoint(x: 5.8, y: 7.5), control2: CGPoint(x: 8.4, y: 6.9))
        tilde.addCurve(to: CGPoint(x: 20, y: 7.5), control1: CGPoint(x: 15.6, y: 11.1), control2: CGPoint(x: 18.2, y: 10.5))
        self.tilde = tilde
        tildeDash = variant == .notReady ? [0.01, 5.7] : []

        func bar(_ start: CGFloat, _ end: CGFloat) -> CGPath {
            Self.line(from: CGPoint(x: start, y: 17), to: CGPoint(x: end, y: 17))
        }
        switch variant {
        case .connected, .notReady: strokes = [bar(4, 20)]
        case .offline: strokes = [bar(4, 20), Self.line(from: CGPoint(x: 16, y: 3.5), to: CGPoint(x: 8, y: 21.5))]
        case .attention: strokes = [bar(4, 12.5)]
        case .paused: strokes = [bar(4, 10), bar(14, 20)]
        }
        dot = variant == .attention ? CGRect(x: 15.9, y: 14.4, width: 5.2, height: 5.2) : nil
    }

    func draw(in context: CGContext, color: CGColor) {
        context.setStrokeColor(color)
        context.setFillColor(color)
        context.setLineWidth(Self.lineWidth)
        context.setLineCap(.round)
        context.setLineJoin(.round)
        context.saveGState()
        context.setLineDash(phase: 0, lengths: tildeDash)
        context.addPath(tilde)
        context.strokePath()
        context.restoreGState()
        for stroke in strokes {
            context.addPath(stroke)
            context.strokePath()
        }
        if let dot {
            context.fillEllipse(in: dot)
        }
    }

    private static func line(from start: CGPoint, to end: CGPoint) -> CGPath {
        let path = CGMutablePath()
        path.move(to: start)
        path.addLine(to: end)
        return path
    }
}

enum MarkImage {
    /// A template image: the system tints it for the menu bar, SwiftUI tints it with `foregroundStyle`.
    static func template(_ variant: MarkVariant, side: CGFloat = 18) -> NSImage {
        let image = NSImage(size: NSSize(width: side, height: side), flipped: true) { _ in
            guard let context = NSGraphicsContext.current?.cgContext else { return false }
            context.scaleBy(x: side / MarkGeometry.grid, y: side / MarkGeometry.grid)
            MarkGeometry(variant).draw(in: context, color: .black)
            return true
        }
        image.isTemplate = true
        return image
    }
}

/// The mark in the current foreground style.
struct MarkView: View {
    let variant: MarkVariant
    var side: CGFloat = 18

    var body: some View {
        Image(nsImage: MarkImage.template(variant, side: side))
            .renderingMode(.template)
            .accessibilityHidden(true)
    }
}
