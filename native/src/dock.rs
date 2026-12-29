//! What macOS tells an app through its Dock icon and its menus. Both belong to
//! this process, not to the one in the menu bar.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{class, define_class, msg_send, sel, AnyThread, DefinedClass};
use objc2_foundation::NSString;

struct Tell {
    reopen: Box<dyn Fn()>,
    quit: Box<dyn Fn(Who)>,
}

/// Who asks the app to quit.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Who {
    /// The user, with Command+Q, the menu or the Dock, or macOS logging out.
    User,
    /// Another app. Some do it whenever an app's last window closes, such as
    /// DockDoor with "quit app on window close": the user only closed a window.
    App,
}

/// The app that sent an Apple event, by its bundle id, and whether it gave a
/// reason, as macOS does when it logs out, restarts or shuts down.
fn who(event: *mut AnyObject) -> Who {
    let code = |c: &[u8; 4]| u32::from_be_bytes(*c);
    // SAFETY: an NSAppleEventDescriptor, or null, which `as_ref` leaves out.
    let (reason, from) = unsafe {
        let Some(event) = event.as_ref() else { return Who::App };
        let reason: Option<Retained<AnyObject>> = msg_send![event, attributeDescriptorForKeyword: code(b"why?")];
        let pid: Option<Retained<AnyObject>> = msg_send![event, attributeDescriptorForKeyword: code(b"spid")];
        let pid: i32 = pid.map_or(0, |p| msg_send![&*p, int32Value]);
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        let id: Option<Retained<NSString>> = app.and_then(|a| msg_send![&*a, bundleIdentifier]);
        (reason.is_some(), id.map(|i| i.to_string()))
    };
    sent_by(reason, from.as_deref())
}

fn sent_by(reason: bool, from: Option<&str>) -> Who {
    if reason || matches!(from, Some("com.apple.dock" | "com.apple.loginwindow")) { Who::User } else { Who::App }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = Tell]
    struct Heard;

    impl Heard {
        #[unsafe(method(reopened:reply:))]
        fn reopened(&self, _event: *mut AnyObject, _reply: *mut AnyObject) {
            (self.ivars().reopen)();
        }

        #[unsafe(method(quit:reply:))]
        fn quit(&self, event: *mut AnyObject, _reply: *mut AnyObject) {
            (self.ivars().quit)(who(event));
        }

        /// A menu item was picked, with the mouse or its keys.
        #[unsafe(method(picked:))]
        fn picked(&self, note: &AnyObject) {
            // SAFETY: the notification's own dictionary and what it holds.
            let action: Option<Sel> = unsafe {
                let info: Option<Retained<AnyObject>> = msg_send![note, userInfo];
                let item: Option<Retained<AnyObject>> = info.and_then(|i| msg_send![&*i, objectForKey: &*NSString::from_str("MenuItem")]);
                item.and_then(|i| msg_send![&*i, action])
            };
            if action == Some(sel!(terminate:)) {
                (self.ivars().quit)(Who::User);
            }
        }
    }
);

/// Calls `reopen` for each click on the Dock icon and each time the app is
/// opened again, and `quit` when the user or another app quits it. Only once the event loop runs: before that, AppKit
/// would put its own handlers back.
pub fn listen(reopen: impl Fn() + 'static, quit: impl Fn(Who) + 'static) {
    let this = Heard::alloc().set_ivars(Tell { reopen: Box::new(reopen), quit: Box::new(quit) });
    // SAFETY: NSObject's plain init.
    let this: Retained<Heard> = unsafe { msg_send![super(this), init] };
    let code = |c: &[u8; 4]| u32::from_be_bytes(*c);
    // SAFETY: the handlers take the objects these come with, and `this` is
    // never freed (nobody else keeps it).
    unsafe {
        let all: Retained<AnyObject> = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let _: () = msg_send![&*all, setEventHandler: &*this, andSelector: sel!(reopened:reply:), forEventClass: code(b"aevt"), andEventID: code(b"rapp")];
        let _: () = msg_send![&*all, setEventHandler: &*this, andSelector: sel!(quit:reply:), forEventClass: code(b"aevt"), andEventID: code(b"quit")];
        let center: Retained<AnyObject> = msg_send![class!(NSNotificationCenter), defaultCenter];
        let none: Option<&AnyObject> = None;
        let _: () = msg_send![&*center, addObserver: &*this, selector: sel!(picked:), name: &*NSString::from_str("NSMenuWillSendActionNotification"), object: none];
    }
    std::mem::forget(this);
}
