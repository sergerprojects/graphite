// Draw fictional shares for the local capture replay without opening or reading a window.
import AppKit
import CoreText

let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let width = 960, height = 540
let tasks = ["Pipeline review", "Store openings", "Account research", "Service report", "Partner workshop",
             "Team goals", "Renewal estimates", "Regional overview", "Store visits", "Pilot milestones"]
for i in 0..<24 {
    let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                        bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
                        bitmapInfo: CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue)!
    let dark = i % 4 == 3 && i < 20
    let fg = CGColor(gray: dark ? 0.95 : 0.09, alpha: 1)
    func rect(_ x: Int, _ y: Int, _ w: Int, _ h: Int, _ color: CGColor) {
        ctx.setFillColor(color)
        ctx.fill(CGRect(x:x, y:y, width:w, height:h))
    }
    func label(_ text: String, _ x: Int, _ y: Int, _ size: CGFloat) {
        let attrs = [kCTFontAttributeName: CTFontCreateWithName("Helvetica" as CFString, size, nil),
                     kCTForegroundColorAttributeName: fg] as CFDictionary
        let line = CTLineCreateWithAttributedString(CFAttributedStringCreate(nil, text as CFString, attrs))
        ctx.textPosition = CGPoint(x:x, y:y)
        CTLineDraw(line, ctx)
    }
    let accent = CGColor(red: 0.2, green: 0.56, blue: 0.78, alpha: 1)
    rect(0,0,width,height,CGColor(gray: dark ? 0.09 : 0.98, alpha: 1))
    if i < 12 {
        label(tasks[i % tasks.count],48,458,42)
        label("Forecast for Northwind     Q\(i % 4 + 1)     Target \(1540+i*170)",48,394,27)
        for j in 0..<7 {
            rect(52+j*122,78,84,50+(i*73+j*53)%225,accent)
            label("Area \(j+1)",52+j*122,38,18)
        }
    } else if i < 20 {
        // Browser and product demo with a stable toolbar and changing rows.
        rect(0,470,960,70,accent)
        label("Northwind     /     Demo     /     \(tasks[i-12])",24,495,24)
        for j in 0..<6 {
            label(tasks[(i+j)%10],40,405-j*62,23)
            rect(380,404-j*62,110+(i*33+j*37)%340,16,accent)
            label("\(3000+i*90+j)",815,405-j*62,22)
        }
    } else {
        // Same spreadsheet, a single edited cell.
        label("Regional forecast",38,462,36)
        for j in 0..<7 {
            rect(36,373-j*54,860,1,accent)
            label(tasks[j],48,386-j*54,23)
            label(j == 2 ? ["12000","78500","41000","68300"][i-20] : "\(10000+j*172)",650,386-j*54,24)
        }
    }
    var data = Data()
    for y in 0..<height {
        data.append(ctx.data!.advanced(by:y*width*4).assumingMemoryBound(to: UInt8.self),count:width*4)
    }
    try data.write(to:directory.appendingPathComponent("\(i).bgra"))
}
