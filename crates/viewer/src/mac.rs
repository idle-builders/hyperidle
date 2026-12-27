use crate::preview::{Heard, world};
use core::cell::{Cell, RefCell};
use core::ffi::{c_char, c_void};
use core::ptr;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSEvent, NSMenu, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask as Style,
};
use objc2_foundation::{
    NSArray, NSDate, NSError, NSHTTPURLResponse, NSNotification, NSObject, NSObjectProtocol,
    NSPoint, NSRect, NSRunLoop, NSSize, NSString,
};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKContentRuleList, WKContentRuleListStore, WKContentWorld,
    WKFrameInfo, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationResponse, WKNavigationResponsePolicy, WKNavigationType, WKPermissionDecision,
    WKSecurityOrigin, WKUIDelegate, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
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
})();"##;
/// A link to another window or frame went nowhere in the old sandbox. WebKit's sandbox refuses it
/// too, but only after it has connected to the address, so it is stopped before that — including
/// inside shadow roots, detached links (`click`), and non-cancelable `dispatchEvent`. Only a closed
/// shadow root written in the HTML is out of reach: there WebKit still connects, sending nothing, to
/// an address on this Mac (the proxy stops every other host).
const LINKS_JS: &str = r##"(()=>{
const elsewhere=a=>{
 const t=(a.getAttribute("target")||document.querySelector("base[target]")?.getAttribute("target")||"").toLowerCase();
 return t!==""&&t!=="_self";
};
const link=el=>el instanceof HTMLAnchorElement||el instanceof HTMLAreaElement||el instanceof SVGAElement;
const stop=e=>{
 for(const el of e.composedPath())
  if(link(el)){if(elsewhere(el))e.preventDefault();return;}
};
addEventListener("click",stop,true);
const attach=Element.prototype.attachShadow;
Object.defineProperty(Element.prototype,"attachShadow",{value:function(init){
 const root=attach.call(this,init);
 root.addEventListener("click",stop,true);
 return root;
}});
const click=HTMLElement.prototype.click,dispatch=EventTarget.prototype.dispatchEvent;
Object.defineProperty(HTMLElement.prototype,"click",{value:function(){
 if(link(this)&&elsewhere(this))return;
 click.call(this);
}});
Object.defineProperty(EventTarget.prototype,"dispatchEvent",{value:function(event){
 if(event?.type==="click"&&link(this)&&elsewhere(this))return false;
 return dispatch.call(this,event);
}});
})();"##;
/// The old app showed nothing where a sealed page had tried to leave: its shell's `frame-src`
/// refused the address. WebKit keeps the page instead, so the shell takes it away.
const GONE: &str = "<script>addEventListener('securitypolicyviolation',e=>{if(e.effectiveDirective==='frame-src')document.body.textContent=''})</script>";
const BODY_STYLE: &str = "<style>html{color-scheme:light;background:Canvas}</style><body>";

fn frame(page: &str) -> String {
    let safe = page.replace('&', "&amp;").replace('"', "&quot;");
    format!(
        r#"<iframe sandbox="allow-scripts" allow="microphone 'none'; camera 'none'; geolocation 'none'" srcdoc="{safe}" style="display:block;width:100%;height:100%;border:none"></iframe>"#
    )
}
fn page(html: &str, picking: bool) -> String {
    let shell =
        format!("{HEAD}<style>html,body{{margin:0;height:100%;overflow:hidden}}</style><body>");
    let style = if picking {
        "<style>*{cursor:crosshair!important}</style>"
    } else {
        ""
    };
    let inner = frame(&format!("{HEAD}{BODY_STYLE}{style}{html}"));
    let outer = frame(&format!("{shell}{GONE}{inner}"));
    let page = format!("{shell}{outer}");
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
    static LIVE_STORE: RefCell<Option<Retained<WKWebsiteDataStore>>> = const { RefCell::new(None) };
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
        let kind = action.navigationType();
        if action.shouldPerformDownload() {
            return false;
        }
        let Some(url) = action.request().URL().and_then(|url| url.absoluteString()) else {
            return false;
        };
        let raw = url.to_string();
        let is_main = action
            .targetFrame()
            .is_some_and(|frame| frame.isMainFrame());
        // A page may load itself again, as it could in the old app.
        if kind == WKNavigationType::Reload {
            return !is_main && raw == "about:srcdoc";
        }
        // In the old app, `#part` and `about:blank` left the sealed page to a blank frame. Allowing
        // `about:blank` (and its fragment/query forms) in subframes blanks the frame directly.
        if !is_main
            && matches!(
                kind,
                WKNavigationType::LinkActivated | WKNavigationType::Other
            )
            && raw.strip_prefix("about:blank").is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(['#', '?']) || rest.starts_with("%23")
            })
        {
            return true;
        }
        if kind != WKNavigationType::Other {
            return false;
        }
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

/// The shell loads once; inside its frame the web is open, as it was in the old app's frame.
fn is_allowed_live(action: &WKNavigationAction, main_loads: &Cell<u8>) -> bool {
    // SAFETY: called on the main thread from WKNavigationDelegate with a valid action.
    unsafe {
        let Some(frame) = action.targetFrame() else {
            return false;
        };
        if action.shouldPerformDownload() {
            return false;
        }
        if frame.isMainFrame() {
            let ours = action.navigationType() == WKNavigationType::Other
                && action
                    .sourceFrame()
                    .is_some_and(|source| source.isMainFrame())
                && main_loads.get() == 0;
            if ours {
                main_loads.set(1);
            }
            return ours;
        }
        let scheme = action.request().URL().and_then(|url| url.scheme());
        scheme.is_some_and(|scheme| {
            let scheme = scheme.to_string().to_ascii_lowercase();
            ["http", "https", "about", "data", "blob"].contains(&scheme.as_str())
        })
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
        let ucc = web.configuration().userContentController();
        ucc.removeAllScriptMessageHandlers();
        ucc.removeAllScriptMessageHandlersFromContentWorld(&world(web.mtm()));
        web.setNavigationDelegate(None);
        web.setUIDelegate(None);
        web.stopLoading();
        let _ = web.loadHTMLString_baseURL(&NSString::from_str(""), None);
    }
}

pub(super) struct DelegateIvars {
    closed: Cell<bool>,
    live: bool,
    main_loads: Cell<u8>,
    srcdoc_loads: Cell<u8>,
}

/// A page that did not load, in the log as the old window wrote it.
fn log_failed_load(error: *mut AnyObject) {
    // SAFETY: main-thread WebKit hands over a live NSError or nothing.
    let Some(error) = (unsafe { error.cast::<NSError>().as_ref() }) else {
        return;
    };
    let code = error.code();
    // Navigation this viewer itself cancelled.
    if code == -999 || code == 102 {
        return;
    }
    let info = error.userInfo();
    // SAFETY: userInfo is a dictionary; an absent key answers nil.
    let url: Option<Retained<AnyObject>> = unsafe {
        msg_send![&info, objectForKey: &*NSString::from_str("NSErrorFailingURLStringKey")]
    };
    let url = url
        .and_then(|url| url.downcast::<NSString>().ok())
        .map(|url| public_url(&url.to_string()));
    hyperidle_domain::log::desktop(
        "renderer did-fail-load",
        serde_json::json!({
            "errorCode": code,
            "errorDescription": error.localizedDescription().to_string(),
            "validatedURL": url,
        }),
    );
}

/// An address without what can carry a secret or a page's content.
fn public_url(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    match url.split_once("://") {
        Some((scheme @ ("http" | "https"), rest)) => {
            let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            let host = host.rsplit('@').next().unwrap_or_default();
            format!("{scheme}://{host}{path}")
        }
        _ => url.split(':').next().unwrap_or_default().to_owned(),
    }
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
            let allowed = if ivars.live {
                is_allowed_live(navigation_action, &ivars.main_loads)
            } else {
                is_allowed_navigation(navigation_action, &ivars.main_loads, &ivars.srcdoc_loads)
            };
            let policy = if allowed {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            };
            unsafe { invoke_decision(decision_handler, policy.0) };
        }

        /// Nothing is saved to disk: a download stays on the page it came from.
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _web_view: &WKWebView,
            response: &WKNavigationResponse,
            decision_handler: *mut AnyObject,
        ) {
            // SAFETY: main-thread WebKit hands over a live response and its handler.
            unsafe {
                let attached = response
                    .response()
                    .downcast::<NSHTTPURLResponse>()
                    .ok()
                    .and_then(|r| r.valueForHTTPHeaderField(&NSString::from_str("Content-Disposition")))
                    .is_some_and(|v| v.to_string().trim_start().to_ascii_lowercase().starts_with("attachment"));
                let policy = if attached || !response.canShowMIMEType() {
                    WKNavigationResponsePolicy::Cancel
                } else {
                    WKNavigationResponsePolicy::Allow
                };
                invoke_decision(decision_handler, policy.0);
            }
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
            error: *mut AnyObject,
        ) {
            log_failed_load(error);
            crate::still::failed(web_view);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(
            &self,
            web_view: &WKWebView,
            _navigation: *mut AnyObject,
            error: *mut AnyObject,
        ) {
            log_failed_load(error);
            crate::still::failed(web_view);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn content_process_terminated(&self, web_view: &WKWebView) {
            hyperidle_domain::log::desktop("renderer process gone", serde_json::Value::Null);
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
    fn new(mtm: MainThreadMarker, live: bool) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(DelegateIvars {
            closed: Cell::new(false),
            live,
            main_loads: Cell::new(0),
            srcdoc_loads: Cell::new(0),
        });
        // SAFETY: NSObject init on the main thread.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// WebKit keeps every mouse button to itself; Back and Forward belong to the app around it.
    /// A deaf one lets the mouse and keys pass it by.
    // SAFETY: WKWebView may be subclassed for event handling; the ivar is plain data and no Drop.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<bool>]
    pub(super) struct Web;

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

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: WKWebView's own answer for the point it was given.
            (!self.ivars().get()).then(|| unsafe { msg_send![super(self), hitTest: point] }).flatten()
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            // SAFETY: WKWebView's own answer.
            !self.ivars().get() && unsafe { msg_send![super(self), acceptsFirstResponder] }
        }

        /// `makeFirstResponder` does not ask the above.
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // SAFETY: WKWebView's own answer.
            !self.ivars().get() && unsafe { msg_send![super(self), becomeFirstResponder] }
        }

        /// The old app had no context menu in any preview.
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &NSMenu, _event: &NSEvent) {
            menu.removeAllItems();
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

    pub(super) fn set_deaf(&self, deaf: bool) {
        self.ivars().set(deaf);
        let Some(window) = self.window().filter(|_| deaf) else {
            return;
        };
        let typing = window
            .firstResponder()
            .and_then(|r| r.downcast::<NSView>().ok())
            .is_some_and(|view| view.isDescendantOf(self));
        if typing {
            let back = window.contentView();
            window.makeFirstResponder(back.as_deref().map(|view| &**view));
        }
    }

    fn make(
        mtm: MainThreadMarker,
        rect: NSRect,
        config: &WKWebViewConfiguration,
        delegate: &Delegate,
    ) -> Retained<Self> {
        // SAFETY: main-thread WebKit objects with retained ownership throughout.
        unsafe {
            let web: Retained<Self> = msg_send![
                super(Self::alloc(mtm).set_ivars(Cell::new(false))),
                initWithFrame: rect,
                configuration: config,
            ];
            web.setAllowsLinkPreview(false);
            web.setAllowsBackForwardNavigationGestures(false);
            web.unregisterDraggedTypes();
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(delegate)));
            web.setUIDelegate(Some(ProtocolObject::from_ref(delegate)));
            web
        }
    }
}

/// The AppKit view a handle names.
pub(super) fn host_view<'a>(host: &'a WindowHandle<'_>) -> Option<&'a NSView> {
    let RawWindowHandle::AppKit(handle) = host.as_raw() else {
        return None;
    };
    // SAFETY: a borrowed AppKit handle names a live NSView for as long as it is borrowed,
    // and the main thread is where it is used.
    Some(unsafe { handle.ns_view.cast().as_ref() })
}

/// Adds a script that runs first in every frame, in the page's world or the hidden one.
fn add_script(mtm: MainThreadMarker, config: &WKWebViewConfiguration, source: &str, hidden: bool) {
    // SAFETY: main-thread WebKit objects with retained ownership throughout.
    unsafe {
        let in_world = if hidden {
            world(mtm)
        } else {
            WKContentWorld::pageWorld(mtm)
        };
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
            WKUserScript::alloc(mtm),
            &NSString::from_str(source),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
            &in_world,
        );
        config.userContentController().addUserScript(&script);
    }
}

/// One non-persistent store shared by all live previews of a run, so storage survives closing and
/// reopening a preview while nothing is written to disk.
// @lore: WebKit gives a framed page of another site no cookies, and keeps its localStorage only until the app quits (measured)
fn live_store(mtm: MainThreadMarker) -> Retained<WKWebsiteDataStore> {
    LIVE_STORE.with(|slot| {
        slot.borrow_mut()
            .get_or_insert_with(|| unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) })
            .clone()
    })
}

/// A web view showing the live page at `url`, for a preview (`preview = true`) or its picture.
pub(super) fn live(
    mtm: MainThreadMarker,
    rect: NSRect,
    url: &str,
    ours: &str,
    preview: bool,
) -> Option<(Retained<Web>, Retained<Delegate>)> {
    // SAFETY: main-thread WebKit objects with retained ownership throughout.
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        let store = if preview {
            live_store(mtm)
        } else {
            WKWebsiteDataStore::nonPersistentDataStore(mtm)
        };
        config.setWebsiteDataStore(&store);
        config.setAllowsAirPlayForMediaPlayback(false);
        config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::Audio);
        config
            .preferences()
            .setJavaScriptCanOpenWindowsAutomatically(false);
        add_script(mtm, &config, crate::live::RULES, false);
        add_script(mtm, &config, crate::live::NEW_TAB, false);
        let delegate = Delegate::new(mtm, true);
        let web = Web::make(mtm, rect, &config, &delegate);
        let rights = if preview {
            crate::live::OWN_SITE
        } else {
            crate::live::SCRIPTS
        };
        crate::live::load(&web, url, ours, rights)?;
        Some((web, delegate))
    }
}

/// The one sealed web view, loaded with `html`: the window, the embedded view, the preview and
/// the still picture all show it. `pointing` is who hears its pointing script and what that
/// script marks; `picking` takes clicks.
pub(super) fn sealed(
    mtm: MainThreadMarker,
    rect: NSRect,
    html: &str,
    pointing: Option<(&Heard, &str)>,
    picking: bool,
) -> Option<(Retained<Web>, Retained<Delegate>)> {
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
        let ucc = config.userContentController();
        if let Some((heard, mark)) = pointing {
            heard.listen(&ucc);
            // Added before the guard, so that a picked link is heard before the guard stops it.
            let script = include_str!("point.js")
                .replace("__PICK__", if picking { "true" } else { "false" })
                .replace("__TRUSTED__", if cfg!(test) { "false" } else { "true" })
                .replace("__MARK__", &serde_json::json!(mark).to_string());
            add_script(mtm, &config, &script, true);
        }
        add_script(mtm, &config, GUARD_JS, false);
        add_script(mtm, &config, LINKS_JS, false);
        add_script(mtm, &config, crate::live::NEW_TAB, false);
        let rules = block_all_rule_list(mtm)?;
        ucc.addContentRuleList(&rules);

        let delegate = Delegate::new(mtm, false);
        let web = Web::make(mtm, rect, &config, &delegate);
        if web
            .loadHTMLString_baseURL(&NSString::from_str(&page(html, picking)), None)
            .is_none()
        {
            teardown_web(&web);
            return None;
        }
        Some((web, delegate))
    }
}

thread_local! {
    /// The window's zoom, which every page in the app follows, as Electron's frames did. A `Still`
    /// does not: its picture is zoomed with the window.
    static PAGE_ZOOM: Cell<f64> = const { Cell::new(1.) };
    /// The open pages that follow it.
    static ZOOMED: RefCell<Vec<Weak<Web>>> = const { RefCell::new(Vec::new()) };
}

/// The zoom of every open page and of those opened from now on.
pub fn set_page_zoom(factor: f64) {
    PAGE_ZOOM.set(factor);
    ZOOMED.with(|list| {
        list.borrow_mut().retain(|weak| {
            let Some(web) = weak.load() else {
                return false;
            };
            // SAFETY: main-thread WebKit object.
            unsafe { web.setPageZoom(factor) };
            true
        });
    });
}

pub(crate) fn follow_zoom(web: &Retained<Web>) {
    // SAFETY: main-thread WebKit object.
    unsafe { web.setPageZoom(PAGE_ZOOM.get()) };
    ZOOMED.with(|list| {
        let mut list = list.borrow_mut();
        list.retain(|weak| weak.load().is_some());
        list.push(Weak::from_retained(web));
    });
}

/// An app running inside another view, which sizes it: the sealed view of [`Window`] without a
/// window of its own. Dropping it takes the web view away.
pub struct Embedded {
    pub(super) web: Retained<Web>,
    _delegate: Retained<Delegate>,
}

impl Embedded {
    /// Puts `html` inside the AppKit view behind `host`, filling it. `None` off the main thread,
    /// for any other kind of handle, or when the sealed view cannot be made.
    pub fn open(host: WindowHandle<'_>, html: &str) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let host = host_view(&host)?;
        let (web, delegate) = sealed(mtm, host.bounds(), html, None, false)?;
        web.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        follow_zoom(&web);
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
    pub(super) web: Retained<Web>,
    delegate: Retained<Delegate>,
    /// Hears the click, while the window is for picking.
    picking: Option<Retained<Heard>>,
}
impl Window {
    pub fn open(html: &str) -> Option<Self> {
        Self::show(html, None)
    }
    pub fn pick(html: &str) -> Option<Self> {
        Self::show(html, Some(""))
    }
    pub fn follow(html: &str, selector: &str) -> Option<Self> {
        let valid = !selector.trim().is_empty()
            && !selector.chars().any(char::is_control)
            && selector.encode_utf16().count() <= 512;
        if !valid {
            return None;
        }
        Self::show(html, Some(selector))
    }
    pub fn point(&self) -> Option<crate::Point> {
        let picked = self.picking.as_ref()?.ivars().picked.borrow();
        picked.as_ref().map(|point| crate::Point {
            selector: point.selector.clone(),
            label: point.label.clone(),
        })
    }
    fn show(html: &str, target: Option<&str>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        objc2::rc::autoreleasepool(|_| {
            let rect = NSRect::new(NSPoint::ZERO, NSSize::new(880., 620.));
            let picking = target == Some("");
            let heard = target.map(|_| Heard::new(mtm));
            let pointing = heard.as_deref().zip(target);
            let (web, delegate) = sealed(mtm, rect, html, pointing, picking)?;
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
                window.setTitle(&NSString::from_str(if picking {
                    "Click an element, then close to comment"
                } else {
                    "HyperIdle · App preview"
                }));
                follow_zoom(&web);
                window.setContentView(Some(&web));
                window.center();
                window.makeKeyAndOrderFront(None);
                Some(Self {
                    window,
                    web,
                    delegate,
                    picking: heard.filter(|_| picking),
                })
            }
        })
    }
    pub fn closed(&self) -> bool {
        self.delegate.ivars().closed.get()
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        objc2::rc::autoreleasepool(|_| {
            self.window.setDelegate(None);
            teardown_web(&self.web);
            self.window.setContentView(None);
            if !self.closed() {
                self.window.close();
            }
        });
    }
}
