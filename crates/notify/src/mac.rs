use block2::RcBlock;
use objc2::{
    class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{NSBundle, NSString};

#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

// UNAuthorizationOptionBadge | Sound | Alert.
const OPTIONS: usize = 1 | 2 | 4;

/// Whether this process is an app bundle: without one the notification center raises.
pub fn available() -> bool {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app")
}

/// A notice with the default sound. One with an id already shown replaces it. The first one asks
/// the person for permission; until they allow it, notices are dropped.
pub fn post(id: &str, title: &str, text: &str) {
    if !available() {
        return;
    }
    autoreleasepool(|_| {
        let request = request(id, title, text);
        let answered = RcBlock::new(move |granted: Bool, _error: *mut AnyObject| {
            if granted.as_bool() {
                // SAFETY: the center takes a request and a completion block that may be nil.
                unsafe {
                    let _: () = msg_send![
                        &*center(),
                        addNotificationRequest: &*request,
                        withCompletionHandler: None::<&block2::Block<dyn Fn(*mut AnyObject)>>
                    ];
                }
            }
        });
        // SAFETY: the block matches `void (^)(BOOL, NSError *)` and the center copies it; the
        // request it holds never changes, so the center's queue may read it.
        unsafe {
            let _: () = msg_send![
                &*center(),
                requestAuthorizationWithOptions: OPTIONS,
                completionHandler: &*answered
            ];
        }
    });
}

fn center() -> Retained<AnyObject> {
    // SAFETY: only reached in an app bundle, where this returns the app's one center.
    unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] }
}

fn request(id: &str, title: &str, text: &str) -> Retained<AnyObject> {
    let string = |text: &str| NSString::from_str(&text.replace('\0', ""));
    // SAFETY: each selector is declared by its class with these argument and return types.
    unsafe {
        let content: Retained<AnyObject> = msg_send![class!(UNMutableNotificationContent), new];
        let sound: Retained<AnyObject> = msg_send![class!(UNNotificationSound), defaultSound];
        let _: () = msg_send![&*content, setTitle: &*string(title)];
        let _: () = msg_send![&*content, setBody: &*string(text)];
        let _: () = msg_send![&*content, setSound: &*sound];
        msg_send![
            class!(UNNotificationRequest),
            requestWithIdentifier: &*string(id),
            content: &*content,
            trigger: None::<&AnyObject>
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::sel;

    #[test]
    fn a_program_outside_an_app_bundle_stays_quiet() {
        assert!(!available());
        post("one", "HyperIdle", "Nobody hears this");
    }

    #[test]
    fn a_notice_carries_its_id_title_text_and_sound() {
        let request = request("hyperidle-1-0", "HyperIdle", "Agent \0gave up é🦀");
        // SAFETY: the getters of `UNNotificationRequest` and `UNNotificationContent`.
        let (id, content): (Retained<NSString>, Retained<AnyObject>) = unsafe {
            (
                msg_send![&*request, identifier],
                msg_send![&*request, content],
            )
        };
        let (title, body, sound): (
            Retained<NSString>,
            Retained<NSString>,
            Option<Retained<AnyObject>>,
        ) = unsafe {
            (
                msg_send![&*content, title],
                msg_send![&*content, body],
                msg_send![&*content, sound],
            )
        };
        assert_eq!(id.to_string(), "hyperidle-1-0");
        assert_eq!(title.to_string(), "HyperIdle");
        assert_eq!(body.to_string(), "Agent gave up é🦀");
        assert!(sound.is_some());
    }

    /// The center itself cannot be reached outside a bundle, so its calls are checked against
    /// what the system declares.
    #[test]
    fn the_centers_calls_match_what_the_system_declares() {
        let center = class!(UNUserNotificationCenter);
        center
            .verify_sel::<(usize, &block2::Block<dyn Fn(Bool, *mut AnyObject)>), ()>(sel!(
                requestAuthorizationWithOptions:completionHandler:
            ))
            .unwrap();
        center
            .verify_sel::<(&AnyObject, Option<&block2::Block<dyn Fn(*mut AnyObject)>>), ()>(sel!(
                addNotificationRequest:withCompletionHandler:
            ))
            .unwrap();
    }
}
