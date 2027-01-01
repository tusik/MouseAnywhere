//! Finder and Dock send a reopen Apple event to an existing app instead of
//! launching another process. Route it through the same event as the tray.
use super::{Action, Event, EventLoopProxy};
use objc2::{
    define_class, msg_send, rc::Retained, runtime::AnyObject, sel, DefinedClass, MainThreadMarker,
    MainThreadOnly,
};
use objc2_foundation::{NSAppleEventManager, NSObject};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MouseAnywhereReopen"]
    #[ivars = EventLoopProxy<Event>]
    pub(super) struct Reopen;

    impl Reopen {
        #[unsafe(method(reopen:reply:))]
        fn reopen(&self, _event: &AnyObject, _reply: Option<&AnyObject>) {
            let _ = self.ivars().send_event(Event::Tray(Action::Show, None));
        }
    }
);

pub(super) fn install(proxy: EventLoopProxy<Event>) -> Retained<Reopen> {
    let mtm = MainThreadMarker::new().unwrap();
    let handler = Reopen::alloc(mtm).set_ivars(proxy);
    // SAFETY: NSObject initializes the handler on the main thread. Its selector
    // accepts the event and reply descriptors and is retained for the event loop.
    unsafe {
        let handler: Retained<Reopen> = msg_send![super(handler), init];
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let _: () = msg_send![&manager,
            setEventHandler: &*handler,
            andSelector: sel!(reopen:reply:),
            forEventClass: u32::from_be_bytes(*b"aevt"),
            andEventID: u32::from_be_bytes(*b"rapp")
        ];
        handler
    }
}
