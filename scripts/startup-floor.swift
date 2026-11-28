// The startup floor: the smallest Mac app that opens a window and puts one
// GPU-drawn frame on screen. `check-budgets.sh` times sqlview against it, so
// the cost of launching any Mac app cancels out of the comparison.
//
// It prints the milliseconds from the start of `main` to the first frame on
// screen, measured the same way sqlview's startup trace measures it: the
// first display refresh after the window's first draw.

import AppKit
import Metal
import QuartzCore

let mainStarted = DispatchTime.now().uptimeNanoseconds

final class MetalView: NSView {
    let device = MTLCreateSystemDefaultDevice()!
    lazy var commandQueue = device.makeCommandQueue()!

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    override func makeBackingLayer() -> CALayer {
        let layer = CAMetalLayer()
        layer.device = device
        layer.pixelFormat = .bgra8Unorm
        return layer
    }

    func drawFirstFrame() {
        let layer = self.layer as! CAMetalLayer
        layer.drawableSize = convertToBacking(bounds).size
        guard let drawable = layer.nextDrawable() else { return }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0.08, green: 0.09, blue: 0.12, alpha: 1)
        let commands = commandQueue.makeCommandBuffer()!
        commands.makeRenderCommandEncoder(descriptor: pass)!.endEncoding()
        commands.present(drawable)
        commands.commit()
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    var window: NSWindow!
    var view: MetalView!
    var displayLink: CADisplayLink?

    func applicationDidFinishLaunching(_ notification: Notification) {
        view = MetalView(frame: NSRect(x: 0, y: 0, width: 1080, height: 720))
        window = NSWindow(
            contentRect: view.frame,
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: false)
        window.titlebarAppearsTransparent = true
        window.contentView = view
        window.center()
        window.makeKeyAndOrderFront(nil)
        view.drawFirstFrame()

        displayLink = view.displayLink(target: self, selector: #selector(firstRefresh))
        displayLink?.add(to: .main, forMode: .common)
    }

    @objc func firstRefresh() {
        let elapsedMs = Double(DispatchTime.now().uptimeNanoseconds - mainStarted) / 1e6
        print(String(format: "%.2f", elapsedMs))
        displayLink?.invalidate()
        NSApp.terminate(nil)
    }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.regular)
app.activate()
app.run()
