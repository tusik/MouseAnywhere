// Render Finder assets at native resolution, even on headless build machines.
import AppKit

let output = URL(fileURLWithPath: CommandLine.arguments[1])
let version = CommandLine.arguments[2]
let ink = NSColor(srgbRed: 29/255, green: 33/255, blue: 28/255, alpha: 1)
let lime = NSColor(srgbRed: 189/255, green: 238/255, blue: 99/255, alpha: 1)
let muted = NSColor(srgbRed: 83/255, green: 94/255, blue: 79/255, alpha: 1)

func render(_ name: String, width: Int, height: Int, scale: Int, draw: () -> Void) throws {
    let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width * scale,
        pixelsHigh: height * scale, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0)!
    image.size = NSSize(width: width, height: height)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
    draw()
    NSGraphicsContext.restoreGraphicsState()
    let suffix = scale == 2 ? "@2x" : ""
    try image.representation(using: .png, properties: [:])!
        .write(to: output.appendingPathComponent(name + suffix + ".png"))
}

// The pointer follows the same path as the mark in docs/images/banner.svg.
func drawIcon(_ size: CGFloat) {
    let factor = size / 128
    let transform = NSAffineTransform()
    transform.scale(by: factor)
    transform.concat()
    let tile = NSBezierPath(roundedRect: NSRect(x: 12, y: 12, width: 104, height: 104),
                            xRadius: 26, yRadius: 26)
    NSGraphicsContext.saveGraphicsState()
    let shadow = NSShadow()
    shadow.shadowColor = ink.withAlphaComponent(0.22)
    shadow.shadowOffset = NSSize(width: 0, height: -3 * factor)
    shadow.shadowBlurRadius = 6 * factor
    shadow.set()
    lime.setFill()
    tile.fill()
    NSGraphicsContext.restoreGraphicsState()
    let pointer = NSBezierPath()
    pointer.move(to: NSPoint(x: 37, y: 94))
    for (x, y) in [(4, 19), (8, 13), (14, 20), (17, 17), (11, 10), (18, 8)] {
        pointer.line(to: NSPoint(x: 37 + 3*x, y: 94 - 3*y))
    }
    pointer.close()
    ink.setFill()
    pointer.fill()
}

func label(_ text: String, y: CGFloat, size: CGFloat, weight: NSFont.Weight, color: NSColor) {
    let line = NSAttributedString(string: text, attributes: [
        .font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color
    ])
    line.draw(at: NSPoint(x: round(310 - line.size().width / 2), y: y))
}

func drawBackground() {
    NSColor(srgbRed: 248/255, green: 250/255, blue: 248/255, alpha: 1).setFill()
    NSRect(x: 0, y: 0, width: 620, height: 360).fill()
    label("MouseAnywhere", y: 302, size: 25, weight: .bold, color: ink)
    label(version, y: 280, size: 13, weight: .medium, color: muted)

    // AppKit's vertical axis points up. Finder positions icons from the top.
    let y: CGFloat = 360 - 154
    lime.setFill()
    NSBezierPath(ovalIn: NSRect(x: 284, y: y - 26, width: 52, height: 52)).fill()
    let arrow = NSBezierPath()
    arrow.lineWidth = 3
    arrow.lineCapStyle = .round
    arrow.lineJoinStyle = .round
    arrow.move(to: NSPoint(x: 298, y: y))
    arrow.line(to: NSPoint(x: 322, y: y))
    arrow.move(to: NSPoint(x: 313, y: y + 9))
    arrow.line(to: NSPoint(x: 322, y: y))
    arrow.line(to: NSPoint(x: 313, y: y - 9))
    ink.setStroke()
    arrow.stroke()

    muted.withAlphaComponent(0.18).setFill()
    NSRect(x: 44, y: 91, width: 532, height: 1).fill()
    label("将 MouseAnywhere 拖到「应用程序」文件夹", y: 51, size: 16, weight: .semibold, color: ink)
    label("Drag MouseAnywhere to Applications to install.", y: 28, size: 14, weight: .regular, color: muted)
}

for scale in [1, 2] {
    for size in [16, 32, 128, 256, 512] {
        try render("MouseAnywhere.iconset/icon_\(size)x\(size)", width: size, height: size, scale: scale) {
            drawIcon(CGFloat(size))
        }
    }
    try render("background", width: 620, height: 360, scale: scale, draw: drawBackground)
}
