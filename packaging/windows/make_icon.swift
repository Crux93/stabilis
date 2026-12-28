// SPDX-License-Identifier: GPL-3.0-or-later
// Draws docs/icon.svg in the sizes Windows shows and packs them into stabilis.ico. The finished
// icon is in the repository, because the Windows build cannot draw an SVG. Run this on a Mac
// after a change to the drawing, in the root of the repository:
//   swift packaging/windows/make_icon.swift docs/icon.svg packaging/windows/stabilis.ico

import AppKit

func bytes(_ value: Int, _ count: Int) -> Data {  // little-endian
    Data((0..<count).map { UInt8(truncatingIfNeeded: value >> (8 * $0)) })
}

func draw(_ svg: NSImage, _ size: Int) -> NSBitmapImageRep {
    let picture = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 4 * size, bitsPerPixel: 32)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: picture)
    svg.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
    NSGraphicsContext.current?.flushGraphics()
    return picture
}

// A BMP without its file header: BGRA rows from the bottom up, then a mask, which is empty
// because the picture has transparency of its own
func bitmap(_ picture: NSBitmapImageRep, _ size: Int) -> Data {
    let mask = Data(count: (size + 31) / 32 * 4 * size)
    var out = bytes(40, 4) + bytes(size, 4) + bytes(2 * size, 4) + bytes(1, 2) + bytes(32, 2) + bytes(0, 4)
    out += bytes(4 * size * size + mask.count, 4) + Data(count: 16)
    let from = picture.bitmapData!
    for y in (0..<size).reversed() {
        for x in 0..<size {
            let pixel = from + 4 * (y * size + x), alpha = Int(pixel[3])
            // The Mac multiplies the colours by the alpha, Windows wants them plain
            for c in [2, 1, 0] { out.append(alpha == 0 ? 0 : UInt8(min(255, (Int(pixel[c]) * 255 + alpha / 2) / alpha))) }
            out.append(pixel[3])
        }
    }
    return out + mask
}

guard CommandLine.arguments.count == 3, let svg = NSImage(contentsOfFile: CommandLine.arguments[1]) else {
    fatalError("usage: make_icon.swift ICON.svg ICON.ico")
}
let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
var index = bytes(0, 2) + bytes(1, 2) + bytes(sizes.count, 2), pictures = Data()
for size in sizes {
    let picture = draw(svg, size)
    let data = size < 256 ? bitmap(picture, size) : picture.representation(using: .png, properties: [:])!
    index += bytes(size % 256, 1) + bytes(size % 256, 1) + bytes(0, 2) + bytes(1, 2) + bytes(32, 2)
    index += bytes(data.count, 4) + bytes(6 + 16 * sizes.count + pictures.count, 4)
    pictures += data
}
try! (index + pictures).write(to: URL(fileURLWithPath: CommandLine.arguments[2]))
