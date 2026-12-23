#[cfg(target_os = "macos")]
mod mac {
    use core::ffi::c_void;
    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, ProtocolObject},
    };
    use objc2_app_kit::{
        NSBackingStoreType, NSWindow, NSWindowDelegate, NSWindowStyleMask as Style,
    };
    use objc2_foundation::{
        NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
    };
    use objc2_web_kit::{
        WKAudiovisualMediaTypes, WKFrameInfo, WKMediaCaptureType, WKNavigation, WKNavigationAction,
        WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType, WKPermissionDecision,
        WKScriptMessage, WKScriptMessageHandler, WKSecurityOrigin, WKUIDelegate,
        WKUserContentController, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
        WKWindowFeatures,
    };
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};

    const TRUSTED_URL: &str = "http://127.0.0.1/";
    const HANDLER_NAME: &str = "call";
    const MAX_MESSAGE_BYTES: usize = 65_536;
    const MAX_PENDING_COMMANDS: usize = 256;
    const MAX_QUEUED_EVENTS: usize = 1024;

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

    fn is_trusted_origin(origin: &WKSecurityOrigin) -> bool {
        // SAFETY: called on the main thread with a valid WKSecurityOrigin from WebKit.
        unsafe {
            origin.protocol().to_string() == "http"
                && origin.host().to_string() == "127.0.0.1"
                && origin.port() == 0
        }
    }

    fn is_trusted_frame(frame: &WKFrameInfo) -> bool {
        // SAFETY: called on the main thread with a valid WKFrameInfo from WebKit.
        unsafe {
            frame.isMainFrame()
                && is_trusted_origin(&frame.securityOrigin())
                && frame
                    .request()
                    .URL()
                    .and_then(|u| u.absoluteString())
                    .is_some_and(|s| s.to_string() == TRUSTED_URL)
        }
    }

    fn is_allowed_navigation(action: &WKNavigationAction, main_loads: &Cell<u8>) -> bool {
        // SAFETY: called on the main thread from WKNavigationDelegate with a valid action.
        unsafe {
            if action.navigationType() != WKNavigationType::Other || action.shouldPerformDownload()
            {
                return false;
            }
            let is_main = action
                .targetFrame()
                .is_some_and(|frame| frame.isMainFrame());
            if !is_main || main_loads.get() != 0 {
                return false;
            }
            let Some(url) = action.request().URL().and_then(|url| url.absoluteString()) else {
                return false;
            };
            if url.to_string() == TRUSTED_URL {
                main_loads.set(1);
                true
            } else {
                false
            }
        }
    }

    fn eval_command(web: &WKWebView, data: &Value) {
        let Ok(inner) = serde_json::to_string(data) else {
            return;
        };
        let Ok(literal) = serde_json::to_string(&inner) else {
            return;
        };
        let safe = literal
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        let script = NSString::from_str(&format!(
            "typeof dispatchCall==='function'&&dispatchCall(JSON.parse({safe}))"
        ));
        // SAFETY: WebKit accepts a nil completion block on the main thread.
        unsafe {
            let _: () = msg_send![
                web,
                evaluateJavaScript: &*script,
                completionHandler: std::ptr::null::<AnyObject>()
            ];
        }
    }

    fn teardown_web(web: &WKWebView, ivars: &Events) {
        if ivars.torn_down.replace(true) {
            return;
        }
        ivars.pending.borrow_mut().clear();
        // SAFETY: called on the main thread for the window's owned WKWebView.
        unsafe {
            let end =
                NSString::from_str("typeof dispatchCall==='function'&&dispatchCall({op:'end'})");
            let _: () = msg_send![
                web,
                evaluateJavaScript: &*end,
                completionHandler: std::ptr::null::<AnyObject>()
            ];
            web.setNavigationDelegate(None);
            web.setUIDelegate(None);
            web.configuration()
                .userContentController()
                .removeScriptMessageHandlerForName(&NSString::from_str(HANDLER_NAME));
            web.stopLoading();
            let _ = web.loadHTMLString_baseURL(&NSString::from_str(""), None);
        }
    }

    #[derive(Default)]
    struct Events {
        closed: Cell<bool>,
        loaded: Cell<bool>,
        torn_down: Cell<bool>,
        main_loads: Cell<u8>,
        pending: RefCell<Vec<Value>>,
        queue: RefCell<Vec<Value>>,
        wake: RefCell<Option<std::rc::Rc<dyn Fn()>>>,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and Delegate has no Drop impl.
        #[unsafe(super(NSObject))]
        #[name = "HyperIdleAudioDelegate"]
        #[thread_kind = MainThreadOnly]
        #[ivars = Events]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl NSWindowDelegate for Delegate {
            #[unsafe(method(windowWillClose:))]
            fn close(&self, notification: &NSNotification) {
                self.ivars().closed.set(true);
                if let Some(obj) = notification.object()
                    && let Ok(window) = obj.downcast::<NSWindow>()
                {
                    if let Some(view) = window.contentView()
                        && let Ok(web) = view.downcast::<WKWebView>()
                    {
                        teardown_web(&web, self.ivars());
                    }
                    window.setContentView(None);
                }
                if let Some(wake) = self.ivars().wake.borrow_mut().take() {
                    wake();
                }
            }
        }

        unsafe impl WKNavigationDelegate for Delegate {
            #[unsafe(method(webView:didFinishNavigation:))]
            fn did_finish(&self, web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
                let ivars = self.ivars();
                if ivars.closed.get() || ivars.torn_down.get() {
                    return;
                }
                ivars.loaded.set(true);
                for cmd in ivars.pending.take() {
                    eval_command(web_view, &cmd);
                }
            }
        }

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

        unsafe impl WKScriptMessageHandler for Delegate {
            #[unsafe(method(userContentController:didReceiveScriptMessage:))]
            unsafe fn receive_message(
                &self,
                _: &WKUserContentController,
                message: &WKScriptMessage,
            ) {
                let ivars = self.ivars();
                if ivars.closed.get() || ivars.torn_down.get() {
                    return;
                }
                let name = unsafe { message.name() }.to_string();
                let frame = unsafe { message.frameInfo() };
                if name != HANDLER_NAME || !is_trusted_frame(&frame) {
                    return;
                }
                if let Ok(text) = unsafe { message.body() }.downcast::<NSString>()
                    && text.len() <= MAX_MESSAGE_BYTES
                    && let Ok(event) = serde_json::from_str::<Value>(&text.to_string())
                    && event.is_object()
                {
                    let mut queue = ivars.queue.borrow_mut();
                    if queue.len() < MAX_QUEUED_EVENTS
                        && (event["type"] != "samples" || queue.len() < MAX_QUEUED_EVENTS / 2)
                    {
                        queue.push(event);
                        drop(queue);
                        if let Some(wake) = ivars.wake.borrow().clone() {
                            wake();
                        }
                    }
                }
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
                let policy = if !self.ivars().closed.get()
                    && !self.ivars().torn_down.get()
                    && is_allowed_navigation(navigation_action, &self.ivars().main_loads)
                {
                    WKNavigationActionPolicy::Allow
                } else {
                    WKNavigationActionPolicy::Cancel
                };
                unsafe { invoke_decision(decision_handler, policy.0) };
            }

            #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
            fn media_capture_permission(
                &self,
                _web_view: &WKWebView,
                origin: &WKSecurityOrigin,
                frame: &WKFrameInfo,
                media_type: WKMediaCaptureType,
                decision_handler: *mut AnyObject,
            ) {
                let decision = if !self.ivars().closed.get()
                    && !self.ivars().torn_down.get()
                    && is_trusted_frame(frame)
                    && is_trusted_origin(origin)
                    && media_type == WKMediaCaptureType::Microphone
                {
                    WKPermissionDecision::Grant
                } else {
                    WKPermissionDecision::Deny
                };
                unsafe { invoke_decision(decision_handler, decision.0) };
            }
        }
    );

    /// A dedicated call page. Its only inputs are peer IDs and WebRTC signals.
    pub struct Call {
        pub(crate) window: Retained<NSWindow>,
        pub(crate) web: Retained<WKWebView>,
        delegate: Retained<Delegate>,
    }

    impl Call {
        pub fn open() -> Option<Self> {
            Self::create(include_str!("call.html"))
        }

        #[cfg(test)]
        pub(crate) fn synthetic(hz: u32) -> Option<Self> {
            Self::create(&include_str!("call.html").replace(
                "/*TEST*/",
                &include_str!("tone.inc").replace("FREQ", &hz.to_string()),
            ))
        }

        pub(crate) fn create(page: &str) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(360., 150.));
            // SAFETY: all AppKit and WebKit objects are retained on the main thread.
            unsafe {
                let delegate: Retained<Delegate> = msg_send![
                    super(mtm.alloc::<Delegate>().set_ivars(Events::default())),
                    init
                ];
                let config = WKWebViewConfiguration::new(mtm);
                config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
                config
                    .setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::empty());
                let prefs = config.preferences();
                prefs.setJavaScriptCanOpenWindowsAutomatically(false);
                prefs.setFraudulentWebsiteWarningEnabled(false);
                config.userContentController().addScriptMessageHandler_name(
                    ProtocolObject::from_ref(&*delegate),
                    &NSString::from_str(HANDLER_NAME),
                );
                let web =
                    WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), rect, &config);
                web.setAllowsLinkPreview(false);
                web.setAllowsBackForwardNavigationGestures(false);
                web.unregisterDraggedTypes();
                web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                web.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                let Some(base) = NSURL::URLWithString(&NSString::from_str(TRUSTED_URL)) else {
                    teardown_web(&web, delegate.ivars());
                    return None;
                };
                if web
                    .loadHTMLString_baseURL(&NSString::from_str(page), Some(&base))
                    .is_none()
                {
                    teardown_web(&web, delegate.ivars());
                    return None;
                }
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(mtm),
                    rect,
                    Style::Titled | Style::Closable | Style::Miniaturizable,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                window.setTitle(&NSString::from_str("HyperIdle · Huddle"));
                window.setContentView(Some(&web));
                window.center();
                window.makeKeyAndOrderFront(None);
                Some(Self {
                    window,
                    web,
                    delegate,
                })
            }
        }

        pub fn closed(&self) -> bool {
            self.delegate.ivars().closed.get()
        }

        pub fn on_event(&self, wake: impl Fn() + 'static) {
            let ivars = self.delegate.ivars();
            let wake: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(wake);
            let pending = ivars.closed.get() || !ivars.queue.borrow().is_empty();
            *ivars.wake.borrow_mut() = (!ivars.closed.get()).then(|| wake.clone());
            if pending {
                wake();
            }
        }
        pub fn drain(&self) -> Vec<Value> {
            self.delegate.ivars().queue.take()
        }

        fn send(&self, data: Value) {
            let ivars = self.delegate.ivars();
            if ivars.closed.get() || ivars.torn_down.get() {
                return;
            }
            if ivars.loaded.get() {
                eval_command(&self.web, &data);
            } else {
                let mut pending = ivars.pending.borrow_mut();
                if pending.len() < MAX_PENDING_COMMANDS {
                    pending.push(data);
                }
            }
        }

        pub fn receive(&self, from: &str, data: &Value) {
            self.send(json!({"op": "signal", "peer": from, "data": data}))
        }

        pub fn offer(&self, to: &str) {
            self.send(json!({"op": "offer", "peer": to}))
        }

        pub fn remove(&self, id: &str) {
            self.send(json!({"op": "remove", "peer": id}))
        }

        pub fn transcribe(&self, enabled: bool) {
            self.send(json!({"op":"speech","enabled":enabled}))
        }

        pub fn mute(&self, muted: bool) {
            self.send(json!({"op": "mute", "muted": muted}))
        }

        pub fn end(&self) {
            self.send(json!({"op": "end"}))
        }
    }

    impl Drop for Call {
        fn drop(&mut self) {
            self.window.setDelegate(None);
            teardown_web(&self.web, self.delegate.ivars());
            self.window.setContentView(None);
            if !self.closed() {
                self.window.close();
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::Call;

#[cfg(all(test, target_os = "macos"))]
mod probe;

#[cfg(test)]
fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var_os("HYPERIDLE_TEST_WEBKIT").is_some() {
        probe::verify();
    }
}
