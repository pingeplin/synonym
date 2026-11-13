// Draws the Finder badge of a read-only item (grey disc, white padlock) into an .iconset folder.
// Usage: swift scripts/make-lock-badge.swift /tmp/LockBadge.iconset
//        iconutil -c icns /tmp/LockBadge.iconset -o App/Resources/LockBadge.icns
import AppKit
let out = CommandLine.arguments[1]
func render(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!.cgContext
    let s = CGFloat(px) / 1024
    ctx.scaleBy(x: s, y: s)
    ctx.translateBy(x: 0, y: 1024); ctx.scaleBy(x: 1, y: -1)
    let white = CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 1)
    ctx.setFillColor(white)
    ctx.fillEllipse(in: CGRect(x: 32, y: 32, width: 960, height: 960))
    ctx.setFillColor(CGColor(srgbRed: 0x55/255, green: 0x5A/255, blue: 0x61/255, alpha: 1))
    ctx.fillEllipse(in: CGRect(x: 80, y: 80, width: 864, height: 864))
    ctx.setStrokeColor(white); ctx.setLineWidth(72); ctx.setLineCap(.butt)
    ctx.move(to: CGPoint(x: 392, y: 500)); ctx.addLine(to: CGPoint(x: 392, y: 400))
    ctx.addArc(center: CGPoint(x: 512, y: 400), radius: 120, startAngle: .pi, endAngle: 0, clockwise: false)
    ctx.addLine(to: CGPoint(x: 632, y: 500)); ctx.strokePath()
    ctx.setFillColor(white)
    ctx.addPath(CGPath(roundedRect: CGRect(x: 312, y: 470, width: 400, height: 290), cornerWidth: 56, cornerHeight: 56, transform: nil))
    ctx.fillPath()
    return rep.representation(using: .png, properties: [:])!
}
try? FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)
for (name, px) in [("16x16", 16), ("16x16@2x", 32), ("32x32", 32), ("32x32@2x", 64), ("128x128", 128), ("128x128@2x", 256),
                   ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    try! render(px).write(to: URL(fileURLWithPath: "\(out)/icon_\(name).png"))
}
