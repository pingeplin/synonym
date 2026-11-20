// Draws the installer window background of the design (option C: the tilde of the mark runs from
// the app to the Applications shortcut and ends in an arrow) at 1x and 2x.
// The icon positions in scripts/dmg.settings.py match it: centres at (140, 120) and (500, 120).
// Usage: swift scripts/make-dmg-background.swift /tmp/bg
//        tiffutil -cathidpicheck /tmp/bg/background.png /tmp/bg/background@2x.png -out scripts/dmg-background.tiff
import AppKit
let out = CommandLine.arguments[1]
let size = CGSize(width: 640, height: 280)
let waveStart: CGFloat = 236, hump: CGFloat = 26, midline: CGFloat = 120
func render(scale: Int) -> Data {
    let (w, h) = (Int(size.width) * scale, Int(size.height) * scale)
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: w, pixelsHigh: h, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!.cgContext
    ctx.scaleBy(x: CGFloat(scale), y: CGFloat(scale))
    ctx.translateBy(x: 0, y: size.height); ctx.scaleBy(x: 1, y: -1)
    ctx.setFillColor(CGColor(srgbRed: 0xF2/255, green: 0xF5/255, blue: 0xF9/255, alpha: 1))
    ctx.fill(CGRect(origin: .zero, size: size))
    ctx.setStrokeColor(CGColor(srgbRed: 0x5C/255, green: 0xB8/255, blue: 1, alpha: 1))
    ctx.setLineWidth(4); ctx.setLineCap(.round); ctx.setLineJoin(.round)
    ctx.move(to: CGPoint(x: waveStart, y: midline))
    for i in 0..<5 {
        let x = waveStart + hump * CGFloat(i)
        ctx.addQuadCurve(to: CGPoint(x: x + hump, y: midline), control: CGPoint(x: x + hump / 2, y: midline + (i.isMultiple(of: 2) ? -14 : 14)))
    }
    ctx.addLine(to: CGPoint(x: 396, y: midline))
    ctx.strokePath()
    ctx.move(to: CGPoint(x: 386, y: midline - 10)); ctx.addLine(to: CGPoint(x: 398, y: midline)); ctx.addLine(to: CGPoint(x: 386, y: midline + 10))
    ctx.strokePath()
    rep.size = size
    return rep.representation(using: .png, properties: [:])!
}
try? FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)
try! render(scale: 1).write(to: URL(fileURLWithPath: "\(out)/background.png"))
try! render(scale: 2).write(to: URL(fileURLWithPath: "\(out)/background@2x.png"))
