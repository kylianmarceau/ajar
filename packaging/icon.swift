// Draws Ajar's icon, a laptop left slightly open with its light spilling out, and
// saves it at every size macOS wants. Usage: swift icon.swift Ajar.iconset
import AppKit

func colour(_ hex: UInt32, _ alpha: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: alpha)
}

func draw() {
    let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 186, yRadius: 186)
    NSGradient(starting: colour(0x3A3F7A), ending: colour(0x12132B))!.draw(in: tile, angle: -90)
    tile.addClip()

    let hinge = NSPoint(x: 262, y: 404), length: CGFloat = 480, open: CGFloat = 26, thickness: CGFloat = 54
    let lift = open * .pi / 180

    // The light: strongest inside the gap, fading out past the edge of the lid.
    let reach: CGFloat = 1000
    let light = NSBezierPath()
    light.move(to: hinge)
    light.line(to: NSPoint(x: hinge.x + reach, y: hinge.y))
    light.line(to: NSPoint(x: hinge.x + reach * cos(lift), y: hinge.y + reach * sin(lift)))
    light.close()
    NSGraphicsContext.saveGraphicsState()
    light.addClip()
    NSGradient(colorsAndLocations: (colour(0xFFF3C4), 0), (colour(0xFFCB57), 0.55), (colour(0xFF9A3D, 0), 1))!
        .draw(fromCenter: hinge, radius: 0, toCenter: hinge, radius: 640, options: [])
    NSGraphicsContext.restoreGraphicsState()

    // The base and the lid, joined at the hinge.
    for (angle, shade) in [(CGFloat(0), UInt32(0xC9CCE0)), (open, 0xFFFFFF)] {
        let bar = NSBezierPath(roundedRect: NSRect(x: -thickness / 2, y: -thickness / 2, width: length + thickness, height: thickness), xRadius: thickness / 2, yRadius: thickness / 2)
        var place = AffineTransform(translationByX: hinge.x, byY: hinge.y)
        place.rotate(byDegrees: angle)
        bar.transform(using: place)
        colour(shade).setFill()
        bar.fill()
    }
}

let folder = URL(fileURLWithPath: CommandLine.arguments[1])
try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
for (points, scale) in [(16, 1), (16, 2), (32, 1), (32, 2), (128, 1), (128, 2), (256, 1), (256, 2), (512, 1), (512, 2)] {
    let pixels = points * scale
    let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
    NSGraphicsContext.current!.cgContext.scaleBy(x: CGFloat(pixels) / 1024, y: CGFloat(pixels) / 1024)
    draw()
    let name = "icon_\(points)x\(points)\(scale == 2 ? "@2x" : "").png"
    try image.representation(using: .png, properties: [:])!.write(to: folder.appendingPathComponent(name))
}
