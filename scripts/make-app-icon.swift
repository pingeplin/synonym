// Draws the app icon of the design (navy tile, sky tilde, light bar) into an .iconset folder.
// With "dev", it adds the amber DEV strip across the bottom-right corner (the Debug build's icon);
// below 64 px only the strip shows.
// Usage: swift scripts/make-app-icon.swift /tmp/AppIcon.iconset
//        iconutil -c icns /tmp/AppIcon.iconset -o App/Resources/AppIcon.icns
//        swift scripts/make-app-icon.swift /tmp/AppIcon-Dev.iconset dev
//        iconutil -c icns /tmp/AppIcon-Dev.iconset -o App/Resources/AppIcon-Dev.icns
import AppKit
let out = CommandLine.arguments[1]
let dev = CommandLine.arguments.dropFirst(2).first == "dev"
let navy = CGColor(srgbRed: 0x0F/255, green: 0x1D/255, blue: 0x40/255, alpha: 1)
func drawDevStrip(_ ctx: CGContext, tile: CGRect, px: Int) {
    let unit = tile.width / 100
    func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: tile.minX + x * unit, y: tile.minY + y * unit) }
    ctx.saveGState()
    ctx.addPath(CGPath(roundedRect: tile, cornerWidth: 185, cornerHeight: 185, transform: nil)); ctx.clip()
    ctx.addLines(between: [point(44, 100), point(100, 44), point(100, 62), point(62, 100)]); ctx.closePath()
    ctx.setFillColor(CGColor(srgbRed: 0xF5/255, green: 0xA5/255, blue: 0x24/255, alpha: 1)); ctx.fillPath()
    if px >= 64 {
        let font = NSFont.systemFont(ofSize: 8.5 * unit, weight: .heavy)
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: "DEV", attributes: [
            .font: font, .foregroundColor: NSColor(cgColor: navy)!]))
        let width = CTLineGetTypographicBounds(line, nil, nil, nil)
        let centre = point(76.5, 76.5)
        ctx.translateBy(x: centre.x, y: centre.y); ctx.rotate(by: -.pi / 4); ctx.scaleBy(x: 1, y: -1)
        ctx.textPosition = CGPoint(x: -width / 2, y: -font.capHeight / 2)
        CTLineDraw(line, ctx)
    }
    ctx.restoreGState()
}
func render(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!.cgContext
    let s = CGFloat(px) / 1024
    ctx.scaleBy(x: s, y: s)
    ctx.translateBy(x: 0, y: 1024); ctx.scaleBy(x: 1, y: -1)
    let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
    ctx.addPath(CGPath(roundedRect: tile, cornerWidth: 185, cornerHeight: 185, transform: nil))
    ctx.setFillColor(navy); ctx.fillPath()
    if dev { drawDevStrip(ctx, tile: tile, px: px) }
    let k: CGFloat = 536 / 24
    ctx.translateBy(x: 512 - 12 * k, y: 512 - 12.25 * k); ctx.scaleBy(x: k, y: k)
    ctx.setLineWidth(px <= 64 ? 2.9 : 2.3); ctx.setLineCap(.round); ctx.setLineJoin(.round)
    ctx.setStrokeColor(CGColor(srgbRed: 0x5C/255, green: 0xB8/255, blue: 1, alpha: 1))
    ctx.move(to: CGPoint(x: 4, y: 10.5))
    ctx.addCurve(to: CGPoint(x: 12, y: 9), control1: CGPoint(x: 5.8, y: 7.5), control2: CGPoint(x: 8.4, y: 6.9))
    ctx.addCurve(to: CGPoint(x: 20, y: 7.5), control1: CGPoint(x: 15.6, y: 11.1), control2: CGPoint(x: 18.2, y: 10.5))
    ctx.strokePath()
    ctx.setStrokeColor(CGColor(srgbRed: 0xF2/255, green: 0xF5/255, blue: 0xF9/255, alpha: 1))
    ctx.move(to: CGPoint(x: 4, y: 17)); ctx.addLine(to: CGPoint(x: 20, y: 17)); ctx.strokePath()
    return rep.representation(using: .png, properties: [:])!
}
try? FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)
for (name, px) in [("16x16", 16), ("16x16@2x", 32), ("32x32", 32), ("32x32@2x", 64), ("128x128", 128), ("128x128@2x", 256),
                   ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    try! render(px).write(to: URL(fileURLWithPath: "\(out)/icon_\(name).png"))
}
