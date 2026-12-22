import AppKit
import WebKit
let app=NSApplication.shared
app.setActivationPolicy(.accessory)
let rect=NSRect(x:0,y:0,width:600,height:275)
let window=NSWindow(contentRect:rect,styleMask:[.borderless],backing:.buffered,defer:false)
let config=WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
let web=WKWebView(frame:rect,configuration:config)
window.contentView=web
window.center()
window.orderFrontRegardless()
let js=try String(contentsOfFile:"host.js",encoding:.utf8)
web.loadHTMLString("<!doctype html><body><script>"+js+"</script>",baseURL:nil)
func later(_ delay:Double,_ fn:@escaping ()->Void){DispatchQueue.main.asyncAfter(deadline:.now()+delay,execute:fn)}
later(1.6){
 let loc=NSPoint(x:44,y:231)
 let target=web.hitTest(loc)!
 for t:NSEvent.EventType in [.leftMouseDown,.leftMouseUp] {
  let e=NSEvent.mouseEvent(with:t,location:loc,modifierFlags:[],timestamp:ProcessInfo.processInfo.systemUptime,windowNumber:window.windowNumber,context:nil,eventNumber:1,clickCount:1,pressure:1)!
  if t == .leftMouseDown {target.mouseDown(with:e)} else {target.mouseUp(with:e)}
 }
}
later(2.2){web.evaluateJavaScript("narrow()")}
later(3.0){
 web.evaluateJavaScript("JSON.stringify(out)"){x,err in
  print(x ?? String(describing:err))
  web.takeSnapshot(with:nil){image,_ in
   if let pic=image?.tiffRepresentation,let png=NSBitmapImageRep(data:pic)?.representation(using:.png,properties:[:]){try! png.write(to:URL(fileURLWithPath:"after.png"))}
   exit(0)
  }
 }
}
later(8){exit(1)}
app.run()
