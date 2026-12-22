import Cocoa
import WebKit
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
final class Bridge: NSObject, WKScriptMessageHandler {
    var total = 0
    func userContentController(_ c: WKUserContentController,didReceive m: WKScriptMessage) {
        if let samples = m.body as? [NSNumber] {
            if samples.count != 1600 { exit(5) }
            total += samples.count
        } else if let s=m.body as? String {
            print(s); fflush(stdout)
            if s.hasPrefix("END") { print("native samples", total); exit(total > 0 ? 0 : 3) }
            if s.hasPrefix("ERR") { exit(2) }
        }
    }
}
let config=WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
config.mediaTypesRequiringUserActionForPlayback = []
config.userContentController.add(Bridge(), name:"probe")
let view=WKWebView(frame:NSRect(x:0,y:0,width:320,height:130),configuration:config)
let window=NSWindow(contentRect:view.frame,styleMask:[.titled],backing:.buffered,defer:false)
window.title = "Local silent RTC probe"
window.contentView=view
window.orderFrontRegardless()
view.load(URLRequest(url:URL(string:"http://127.0.0.1:59327/")!))
DispatchQueue.main.asyncAfter(deadline:.now()+18){print("timeout");exit(4)}
app.run()
