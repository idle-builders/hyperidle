use core::cell::{Cell, RefCell};
use core::ffi::{c_char, c_void};
use core::ptr;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSEvent, NSView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask as Style,
};
use objc2_foundation::{
    NSArray, NSDate, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSRunLoop,
    NSSize, NSString,
};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKContentRuleList, WKContentRuleListStore, WKFrameInfo,
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType,
    WKPermissionDecision, WKSecurityOrigin, WKUIDelegate, WKUserScript, WKUserScriptInjectionTime,
    WKWebView, WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use raw_window_handle::{RawWindowHandle, WindowHandle};

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_endpoint_create_host(hostname: *const c_char, port: *const c_char) -> *mut AnyObject;
    fn nw_proxy_config_create_http_connect(
        proxy_endpoint: *mut AnyObject,
        proxy_tls_options: *mut AnyObject,
    ) -> *mut AnyObject;
    fn nw_proxy_config_set_failover_allowed(proxy_config: *mut AnyObject, failover_allowed: bool);
    fn nw_proxy_config_clear_excluded_domains(proxy_config: *mut AnyObject);
    fn nw_proxy_config_add_match_domain(proxy_config: *mut AnyObject, match_domain: *const c_char);
    fn nw_release(object: *mut AnyObject);
}

#[repr(C)]
struct DecisionBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*mut DecisionBlock, isize),
}

unsafe fn invoke_decision(block: *mut AnyObject, decision: isize) {
    let block = block.cast::<DecisionBlock>();
    if !block.is_null() {
        // SAFETY: WebKit passes a valid Objective-C decision handler block matching
        // `void (^)(NSInteger)` on the main thread.
        unsafe { ((*block).invoke)(block, decision) };
    }
}

const HEAD: &str = r#"<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; media-src data:; font-src data:; connect-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'; webrtc 'block'"><meta name="viewport" content="width=device-width, initial-scale=1">"#;
const GUARD_JS: &str = r##"(function(){
for(const name of ["RTCPeerConnection","webkitRTCPeerConnection","RTCDataChannel","RTCSessionDescription","RTCIceCandidate"]){
 try{Object.defineProperty(window,name,{value:undefined,configurable:false,writable:false});}
 catch{try{delete window[name];}catch{}}
}
for(const name of ["mediaDevices","getUserMedia","webkitGetUserMedia"]){
 try{Object.defineProperty(navigator,name,{value:undefined,configurable:false,writable:false});}catch{}
}
try{Object.defineProperty(window,"open",{value:function(){return null;},configurable:false,writable:false});}catch{}
const blockedHref=el=>{
 const h=(el && el.getAttribute && (el.getAttribute("href") || el.getAttribute("xlink:href")) || "").trim();
 return !!h && !h.startsWith("#");
};
addEventListener("click",e=>{
 const a=e.target && e.target.closest && e.target.closest("a[href],area[href],a[*|href]");
 if(blockedHref(a)){e.preventDefault();e.stopImmediatePropagation();}
},true);
for(const proto of [HTMLAnchorElement.prototype,HTMLAreaElement.prototype]){
 try{
  const orig=proto.click;
  Object.defineProperty(proto,"click",{value:function(){if(blockedHref(this))return;return orig.call(this);},configurable:false,writable:false});
 }catch{}
}
try{
 const origDispatch=EventTarget.prototype.dispatchEvent;
 Object.defineProperty(EventTarget.prototype,"dispatchEvent",{value:function(ev){
  if(ev && ev.type==="click" && (this instanceof HTMLAnchorElement || this instanceof HTMLAreaElement || (typeof SVGAElement==="function" && this instanceof SVGAElement)) && blockedHref(this))return false;
  return origDispatch.call(this,ev);
 },configurable:false,writable:false});
}catch{}
})();"##;
const GUARD: &str = r#"<style>html{color-scheme:light;background:Canvas}</style><body><script>(function(){
for(const name of ["RTCPeerConnection","webkitRTCPeerConnection","RTCDataChannel","RTCSessionDescription","RTCIceCandidate"]){
 try{Object.defineProperty(window,name,{value:undefined,configurable:false,writable:false});}
 catch{try{delete window[name];}catch{}}
}
for(const name of ["mediaDevices","getUserMedia","webkitGetUserMedia"]){
 try{Object.defineProperty(navigator,name,{value:undefined,configurable:false,writable:false});}catch{}
}
})();</script>"#;

fn frame(page: &str) -> String {
    let safe = page.replace('&', "&amp;").replace('"', "&quot;");
    format!(
        r#"<iframe sandbox="allow-scripts" allow="microphone 'none'; camera 'none'; geolocation 'none'" srcdoc="{safe}" style="display:block;width:100%;height:100%;border:none"></iframe>"#
    )
}
fn page(html: &str, target: Option<&str>, token: Option<&str>) -> String {
    let shell =
        format!("{HEAD}<style>html,body{{margin:0;height:100%;overflow:hidden}}</style><body>");
    let style = if target == Some("") {
        crate::pointer::PICK_STYLE
    } else {
        ""
    };
    let inner = frame(&format!("{HEAD}{GUARD}{style}{html}"));
    let outer = frame(&format!("{shell}{inner}"));
    let receiver = match (target, token) {
        (Some(""), Some(token)) => crate::pointer::receive(token),
        _ => String::new(),
    };
    let page = format!("{shell}{outer}{receiver}");
    #[cfg(test)]
    let page = format!(
        r#"{page}<script>addEventListener("message",e=>{{if(e.data?.width!==undefined && e.origin==="null" && e.source===frames[0].frames[0])document.title=String(e.data.width)}})</script>"#
    );
    page
}

const BLOCK_ALL_RULES: &str = r#"[
  {"trigger":{"url-filter":".*"},"action":{"type":"block"}},
  {"trigger":{"url-filter":".*","resource-type":["popup"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^about:"},"action":{"type":"ignore-previous-rules"}},
  {"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}}
]"#;

unsafe extern "C" {
    static _NSConcreteGlobalBlock: c_void;
}

#[repr(C)]
pub(super) struct GlobalBlockDescriptor {
    pub(super) reserved: usize,
    pub(super) size: usize,
}

#[repr(C)]
struct CompileBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*mut CompileBlock, *mut WKContentRuleList, *mut AnyObject),
    descriptor: *const GlobalBlockDescriptor,
}

unsafe impl Sync for CompileBlock {}

thread_local! {
    static RULE_LIST: RefCell<Option<Retained<WKContentRuleList>>> = const { RefCell::new(None) };
    static RULE_COMPILE_DONE: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "C" fn on_rule_list_compiled(
    _block: *mut CompileBlock,
    list: *mut WKContentRuleList,
    _error: *mut AnyObject,
) {
    if !list.is_null() {
        // SAFETY: WebKit invokes the completion handler on the main thread with a valid
        // borrowed WKContentRuleList pointer; Retained::retain takes an owned reference.
        if let Some(retained) = unsafe { Retained::retain(list) } {
            RULE_LIST.with(|cell| *cell.borrow_mut() = Some(retained));
        }
    }
    RULE_COMPILE_DONE.with(|done| done.set(true));
}

static COMPILE_DESCRIPTOR: GlobalBlockDescriptor = GlobalBlockDescriptor {
    reserved: 0,
    size: core::mem::size_of::<CompileBlock>(),
};

static COMPILE_BLOCK: CompileBlock = CompileBlock {
    isa: core::ptr::addr_of!(_NSConcreteGlobalBlock),
    flags: 1 << 28, // BLOCK_IS_GLOBAL
    reserved: 0,
    invoke: on_rule_list_compiled,
    descriptor: core::ptr::addr_of!(COMPILE_DESCRIPTOR),
};

#[cfg(test)]
pub(super) fn test_rule_store_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("hyperidle-viewer-rules-{}", std::process::id()))
}

fn rule_store(mtm: MainThreadMarker) -> Option<Retained<WKContentRuleListStore>> {
    #[cfg(test)]
    {
        let dir = test_rule_store_dir();
        let _ = std::fs::create_dir_all(&dir);
        let url = objc2_foundation::NSURL::fileURLWithPath_isDirectory(
            &NSString::from_str(&dir.to_string_lossy()),
            true,
        );
        return unsafe { WKContentRuleListStore::storeWithURL(Some(&url), mtm) };
    }
    #[cfg(not(test))]
    unsafe {
        WKContentRuleListStore::defaultStore(mtm)
    }
}

fn block_all_rule_list(mtm: MainThreadMarker) -> Option<Retained<WKContentRuleList>> {
    if let Some(cached) = RULE_LIST.with(|cell| cell.borrow().clone()) {
        return Some(cached);
    }
    let store = rule_store(mtm)?;
    RULE_COMPILE_DONE.with(|done| done.set(false));
    let id = NSString::from_str("hyperidle-viewer-block-network-v2");
    let rules = NSString::from_str(BLOCK_ALL_RULES);
    unsafe {
        let _: () = msg_send![
            &store,
            compileContentRuleListForIdentifier: &*id,
            encodedContentRuleList: &*rules,
            completionHandler: core::ptr::addr_of!(COMPILE_BLOCK) as *const AnyObject,
        ];
    }
    let start = std::time::Instant::now();
    while !RULE_COMPILE_DONE.with(Cell::get) && start.elapsed().as_secs() < 2 {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
    RULE_LIST.with(|cell| cell.borrow().clone())
}

fn is_allowed_navigation(
    action: &WKNavigationAction,
    main_loads: &Cell<u8>,
    srcdoc_loads: &Cell<u8>,
) -> bool {
    // SAFETY: called on the main thread from WKNavigationDelegate with a valid action.
    unsafe {
        if action.navigationType() != WKNavigationType::Other || action.shouldPerformDownload() {
            return false;
        }
        let Some(url) = action.request().URL().and_then(|url| url.absoluteString()) else {
            return false;
        };
        let raw = url.to_string();
        let is_main = action
            .targetFrame()
            .is_some_and(|frame| frame.isMainFrame());
        if raw == "about:blank" && is_main && main_loads.get() == 0 {
            main_loads.set(1);
            true
        } else if raw == "about:srcdoc" && !is_main && srcdoc_loads.get() < 2 {
            srcdoc_loads.set(srcdoc_loads.get() + 1);
            true
        } else {
            false
        }
    }
}

fn block_all_networking(store: &WKWebsiteDataStore) -> Option<()> {
    // SAFETY: macOS 14+ Network.framework proxy configuration on a non-persistent store.
    // Failover is disabled and excluded domains are cleared as a second layer behind the required content rules.
    unsafe {
        if !store.respondsToSelector(sel!(setProxyConfigurations:)) {
            return None;
        }
        let endpoint = nw_endpoint_create_host(c"127.0.0.1".as_ptr(), c"1".as_ptr());
        if endpoint.is_null() {
            return None;
        }
        let proxy_all = nw_proxy_config_create_http_connect(endpoint, ptr::null_mut());
        let proxy_loop = nw_proxy_config_create_http_connect(endpoint, ptr::null_mut());
        nw_release(endpoint);
        if proxy_all.is_null() || proxy_loop.is_null() {
            if !proxy_all.is_null() {
                nw_release(proxy_all);
            }
            if !proxy_loop.is_null() {
                nw_release(proxy_loop);
            }
            return None;
        }
        nw_proxy_config_set_failover_allowed(proxy_all, false);
        nw_proxy_config_clear_excluded_domains(proxy_all);
        nw_proxy_config_set_failover_allowed(proxy_loop, false);
        nw_proxy_config_clear_excluded_domains(proxy_loop);
        nw_proxy_config_add_match_domain(proxy_loop, c"127.0.0.1".as_ptr());
        nw_proxy_config_add_match_domain(proxy_loop, c"localhost".as_ptr());
        nw_proxy_config_add_match_domain(proxy_loop, c"::1".as_ptr());
        let proxies: Retained<NSArray<AnyObject>> =
            NSArray::from_slice(&[&*proxy_all, &*proxy_loop]);
        let _: () = msg_send![store, setProxyConfigurations: &*proxies];
        nw_release(proxy_all);
        nw_release(proxy_loop);
        Some(())
    }
}

pub(super) fn teardown_web(web: &WKWebView) {
    // SAFETY: called on the main thread for an owned web view.
    unsafe {
        web.setNavigationDelegate(None);
        web.setUIDelegate(None);
        web.stopLoading();
        let _ = web.loadHTMLString_baseURL(&NSString::from_str(""), None);
    }
}

pub(super) struct DelegateIvars {
    closed: Cell<bool>,
    report: RefCell<Option<String>>,
    main_loads: Cell<u8>,
    srcdoc_loads: Cell<u8>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Delegate has no Drop impl.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    pub(super) struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &NSNotification) {
            self.ivars().closed.set(true);
            if let Some(obj) = notification.object()
                && let Ok(window) = obj.downcast::<NSWindow>()
            {
                if let Some(view) = window.contentView()
                    && let Ok(web) = view.downcast::<WKWebView>()
                {
                    // SAFETY: windowWillClose runs on the main thread before WebKit teardown.
                    self.ivars().report.replace(unsafe{web.title()}.map(|s|s.to_string()));
                    teardown_web(&web);
                }
                window.setContentView(None);
            }
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {}

    unsafe impl WKUIDelegate for Delegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _web_view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            _navigation_action: &WKNavigationAction,
            _window_features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            None
        }
    }

    impl Delegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(
            &self,
            _web_view: &WKWebView,
            navigation_action: &WKNavigationAction,
            decision_handler: *mut AnyObject,
        ) {
            let ivars = self.ivars();
            let policy = if is_allowed_navigation(
                navigation_action,
                &ivars.main_loads,
                &ivars.srcdoc_loads,
            ) {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            };
            unsafe { invoke_decision(decision_handler, policy.0) };
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, web_view: &WKWebView, _navigation: *mut AnyObject) {
            crate::still::loaded(web_view);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(
            &self,
            web_view: &WKWebView,
            _navigation: *mut AnyObject,
            _error: *mut AnyObject,
        ) {
            crate::still::failed(web_view);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(
            &self,
            web_view: &WKWebView,
            _navigation: *mut AnyObject,
            _error: *mut AnyObject,
        ) {
            crate::still::failed(web_view);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn content_process_terminated(&self, web_view: &WKWebView) {
            crate::still::failed(web_view);
        }

        #[unsafe(method(stillTimedOut:))]
        fn still_timed_out(&self, _arg: *mut AnyObject) {
            crate::still::timed_out(self);
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn deny_media_capture(
            &self,
            _web_view: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            _media_type: isize,
            decision_handler: *mut AnyObject,
        ) {
            unsafe { invoke_decision(decision_handler, WKPermissionDecision::Deny.0) };
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(DelegateIvars {
            closed: Cell::new(false),
            report: RefCell::default(),
            main_loads: Cell::new(0),
            srcdoc_loads: Cell::new(0),
        });
        // SAFETY: NSObject init on the main thread.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// WebKit keeps every mouse button to itself; Back and Forward belong to the app around it.
    // SAFETY: WKWebView may be subclassed for event handling; no ivars and no Drop.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    struct Web;

    impl Web {
        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            match self.around(event) {
                Some(view) => view.otherMouseDown(event),
                // SAFETY: WKWebView's own handling of the event it was given.
                None => unsafe { msg_send![super(self), otherMouseDown: event] },
            }
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            match self.around(event) {
                Some(view) => view.otherMouseUp(event),
                // SAFETY: as above.
                None => unsafe { msg_send![super(self), otherMouseUp: event] },
            }
        }
    }
);

impl Web {
    /// The view around this one, if the event is a Back or Forward button.
    fn around(&self, event: &NSEvent) -> Option<Retained<NSView>> {
        // SAFETY: read on the main thread; the view is retained while it is used.
        matches!(event.buttonNumber(), 3 | 4)
            .then(|| unsafe { self.superview() })
            .flatten()
    }
}

/// The one sealed web view, loaded with `html`: the window, the embedded view and the still
/// picture all show it.
pub(super) fn sealed(
    mtm: MainThreadMarker,
    rect: NSRect,
    html: &str,
    target: Option<&str>,
) -> Option<(Retained<WKWebView>, Retained<Delegate>)> {
    // SAFETY: main-thread WebKit objects with retained ownership throughout.
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        let store = WKWebsiteDataStore::nonPersistentDataStore(mtm);
        block_all_networking(&store)?;
        config.setWebsiteDataStore(&store);
        config.setAllowsAirPlayForMediaPlayback(false);
        config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
        let prefs = config.preferences();
        prefs.setJavaScriptCanOpenWindowsAutomatically(false);
        prefs.setFraudulentWebsiteWarningEnabled(false);
        let token = if target == Some("") {
            Some(crate::pointer::nonce()?)
        } else {
            None
        };
        let ucc = config.userContentController();
        if let Some(target) = target {
            let pointer_script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(&crate::pointer::script(target, token.as_deref())),
                WKUserScriptInjectionTime::AtDocumentStart,
                false,
            );
            ucc.addUserScript(&pointer_script);
        }
        let guard_script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(mtm),
            &NSString::from_str(GUARD_JS),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
        );
        ucc.addUserScript(&guard_script);
        let rules = block_all_rule_list(mtm)?;
        ucc.addContentRuleList(&rules);

        let web: Retained<Web> = msg_send![
            super(Web::alloc(mtm).set_ivars(())),
            initWithFrame: rect,
            configuration: &*config,
        ];
        let web = Retained::into_super(web);
        web.setAllowsLinkPreview(false);
        web.setAllowsBackForwardNavigationGestures(false);
        web.unregisterDraggedTypes();

        let delegate = Delegate::new(mtm);
        web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        web.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        if web
            .loadHTMLString_baseURL(
                &NSString::from_str(&page(html, target, token.as_deref())),
                None,
            )
            .is_none()
        {
            teardown_web(&web);
            return None;
        }
        Some((web, delegate))
    }
}

/// An app running inside another view, which sizes it: the sealed view of [`Window`] without a
/// window of its own. Dropping it takes the web view away.
pub struct Embedded {
    pub(super) web: Retained<WKWebView>,
    _delegate: Retained<Delegate>,
}

impl Embedded {
    /// Puts `html` inside the AppKit view behind `host`, filling it. `None` off the main thread,
    /// for any other kind of handle, or when the sealed view cannot be made.
    pub fn open(host: WindowHandle<'_>, html: &str) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let RawWindowHandle::AppKit(handle) = host.as_raw() else {
            return None;
        };
        // SAFETY: a borrowed AppKit handle names a live NSView for as long as it is borrowed,
        // and the main thread is where it is used.
        let host: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        let (web, delegate) = sealed(mtm, host.bounds(), html, None)?;
        web.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        host.addSubview(&web);
        Some(Self {
            web,
            _delegate: delegate,
        })
    }
}

impl Drop for Embedded {
    fn drop(&mut self) {
        teardown_web(&self.web);
        self.web.removeFromSuperview();
    }
}

pub struct Window {
    pub(super) window: Retained<NSWindow>,
    pub(super) web: Retained<WKWebView>,
    delegate: Retained<Delegate>,
    picking: bool,
}
impl Window {
    pub fn open(html: &str) -> Option<Self> {
        Self::show(html, None)
    }
    pub fn pick(html: &str) -> Option<Self> {
        Self::show(html, Some(""))
    }
    pub fn follow(html: &str, selector: &str) -> Option<Self> {
        if !crate::pointer::valid(selector, 512) {
            return None;
        }
        Self::show(html, Some(selector))
    }
    pub fn point(&self) -> Option<crate::Point> {
        if !self.picking {
            return None;
        }
        if self.closed() {
            return crate::pointer::parse(self.delegate.ivars().report.borrow().as_ref()?);
        }
        // SAFETY: the retained view is only accessed on the main thread.
        crate::pointer::parse(&unsafe { self.web.title() }?.to_string())
    }
    fn show(html: &str, target: Option<&str>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let rect = NSRect::new(NSPoint::ZERO, NSSize::new(880., 620.));
        let (web, delegate) = sealed(mtm, rect, html, target)?;
        // SAFETY: main-thread AppKit objects with retained ownership throughout.
        // Disable release-on-close before showing the window so Drop owns teardown.
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                Style::Titled | Style::Closable | Style::Resizable | Style::Miniaturizable,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            window.setTitle(&NSString::from_str(if target == Some("") {
                "Click an element, then close to comment"
            } else {
                "HyperIdle · App preview"
            }));
            window.setContentView(Some(&web));
            window.center();
            window.makeKeyAndOrderFront(None);
            Some(Self {
                window,
                web,
                delegate,
                picking: target == Some(""),
            })
        }
    }
    pub fn closed(&self) -> bool {
        self.delegate.ivars().closed.get()
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        self.window.setDelegate(None);
        teardown_web(&self.web);
        self.window.setContentView(None);
        if !self.closed() {
            self.window.close();
        }
    }
}
