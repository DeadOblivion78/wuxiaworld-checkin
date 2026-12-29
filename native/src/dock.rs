//! A click on the Dock icon, or opening the app again, with its window closed:
//! macOS sends that to this process, as the icon is its own.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{class, define_class, msg_send, sel, AnyThread, DefinedClass};

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = Box<dyn Fn()>]
    struct Reopened;

    impl Reopened {
        #[unsafe(method(reopened:reply:))]
        fn reopened(&self, _event: *mut AnyObject, _reply: *mut AnyObject) {
            (self.ivars())();
        }
    }
);

/// Calls `then` each time from now on. Only once the event loop runs: before
/// that, AppKit would put its own handler back.
pub fn on_reopen(then: impl Fn() + 'static) {
    let this = Reopened::alloc().set_ivars(Box::new(then));
    // SAFETY: NSObject's plain init.
    let this: Retained<Reopened> = unsafe { msg_send![super(this), init] };
    let code = |c: &[u8; 4]| u32::from_be_bytes(*c);
    // SAFETY: the handler takes the two objects this event comes with, and it's
    // never freed (the manager doesn't keep it).
    unsafe {
        let all: Retained<AnyObject> = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let _: () = msg_send![&*all, setEventHandler: &*this, andSelector: sel!(reopened:reply:), forEventClass: code(b"aevt"), andEventID: code(b"rapp")];
    }
    std::mem::forget(this);
}
