//! A desktop notification that can bring its own sound.
//!
//! macOS plays that sound itself, so Do Not Disturb and the user's settings for the app count.
//! `rune_notify` only knows the usual sound of the system. It still hears the clicks and takes
//! notifications away.

/// Whether the system plays `Banner::sound`. Elsewhere the app has to.
pub const PLAYS: bool = cfg!(target_os = "macos");

#[derive(Clone, Default)]
pub struct Banner {
    /// A later notification with the same name replaces this one.
    pub id: String,
    pub title: String,
    pub body: String,
    pub group: String,
    /// What a click gives back.
    pub info: Vec<(&'static str, String)>,
    /// The name of a file in `~/Library/Sounds`, for macOS.
    pub sound: Option<String>,
}

impl Banner {
    /// Shows it. The system can be slow to answer. macOS asks the user the first time.
    pub fn post(self) {
        if rune_notify::available() {
            system::post(self);
        }
    }
}

/// Keeps the windows on the screen when the app gives up its place in the Dock, which hides them
/// otherwise. Call it on the main thread.
pub fn keep_windows() {
    system::keep_windows();
}

/// Whether macOS shows a window of this app, also behind other programs. Elsewhere nobody knows.
/// Call it on the main thread.
pub fn is_seen() -> bool {
    system::is_seen()
}

/// Whether the videos that start from now on give their pictures as BGRA. Rune asks macOS for NV12,
/// and cannot show that for a video with an odd width or height.
pub fn odd_videos(on: bool) {
    system::odd_videos(on);
}

#[cfg(not(target_os = "macos"))]
mod system {
    use rune_notify::Notification;

    pub fn keep_windows() {}

    pub fn is_seen() -> bool {
        false
    }

    pub fn odd_videos(_: bool) {}

    pub fn post(banner: super::Banner) {
        let mut notification = Notification::new(banner.id, banner.title)
            .body(banner.body)
            .group(banner.group)
            .sound(false);
        for (name, value) in banner.info {
            notification = notification.info(name, value);
        }
        rune_notify::post(&notification);
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::ptr;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use rune_objc::cf::NSString;
    use rune_objc::{
        AnyObject, BOOL, Block, Class, NO, RcBlock, Retained, Sel, autoreleasepool, class,
        from_objc_bool, lookup_class, msg_send, sel,
    };

    use super::Banner;

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    /// `-[AVPlayerItemVideoOutput initWithPixelBufferAttributes:]`.
    type Init = unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) -> *mut AnyObject;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn class_getInstanceMethod(class: *const Class, name: Sel) -> *mut AnyObject;
        fn method_getImplementation(method: *mut AnyObject) -> Option<Init>;
        fn method_setImplementation(method: *mut AnyObject, new: Init) -> Option<Init>;
    }

    /// `kCVPixelFormatType_32BGRA`
    const BGRA: u32 = 0x4247_5241;

    static ODD: AtomicBool = AtomicBool::new(false);
    static INIT: OnceLock<Init> = OnceLock::new();

    pub fn odd_videos(on: bool) {
        ODD.store(on, Ordering::Release);
        if !on || INIT.get().is_some() {
            return;
        }
        let Some(class) = lookup_class(c"AVPlayerItemVideoOutput") else {
            return;
        };
        // SAFETY: `Init` is the type of this method in Apple's headers. `INIT` holds the old one
        // before a call can reach `init`.
        unsafe {
            let method = class_getInstanceMethod(class, sel!(initWithPixelBufferAttributes:));
            if method.is_null() {
                return;
            }
            if let Some(old) = method_getImplementation(method)
                && INIT.set(old).is_ok()
            {
                method_setImplementation(method, init);
            }
        }
    }

    unsafe extern "C" fn init(
        output: *mut AnyObject,
        name: Sel,
        wanted: *mut AnyObject,
    ) -> *mut AnyObject {
        let Some(old) = INIT.get() else {
            return ptr::null_mut();
        };
        if !ODD.load(Ordering::Acquire) || wanted.is_null() {
            // SAFETY: these are the arguments of the caller.
            return unsafe { old(output, name, wanted) };
        }
        // SAFETY: `wanted` is a dictionary, and its copy lives until the pool ends. The key is the
        // text of `kCVPixelBufferPixelFormatTypeKey`.
        autoreleasepool(|| unsafe {
            let wanted: *mut AnyObject =
                msg_send![class!(NSMutableDictionary), dictionaryWithDictionary: wanted];
            let bgra: *mut AnyObject = msg_send![class!(NSNumber), numberWithUnsignedInt: BGRA];
            let key = NSString::from_str("PixelFormatType");
            let _: () = msg_send![wanted, setObject: bgra, forKey: key.as_objc_ptr()];
            old(output, name, wanted)
        })
    }

    /// `UNAuthorizationOptions`: badge, sound and alert.
    const OPTIONS: usize = 1 | 1 << 1 | 1 << 2;

    pub fn post(banner: Banner) {
        let done = RcBlock::new(move |granted: BOOL, _: *mut AnyObject| {
            if from_objc_bool(granted) {
                add(&banner);
            }
        });
        autoreleasepool(|| {
            // SAFETY: `available` says that the app has a bundle, without which the center throws.
            // The center copies the block, whose arguments are those of the completion handler.
            unsafe {
                let _: () = msg_send![
                    center(),
                    requestAuthorizationWithOptions: OPTIONS,
                    completionHandler: done.as_ptr()
                ];
            }
        });
    }

    pub fn keep_windows() {
        // SAFETY: each message has the arguments of its method in Apple's headers, and `at` is
        // under the count of an array that does not change.
        autoreleasepool(|| unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let windows: *mut AnyObject = msg_send![app, windows];
            let count: usize = msg_send![windows, count];
            for at in 0..count {
                let window: *mut AnyObject = msg_send![windows, objectAtIndex: at];
                let _: () = msg_send![window, setCanHide: NO];
            }
        });
    }

    pub fn is_seen() -> bool {
        /// `NSWindowOcclusionStateVisible`
        const VISIBLE: usize = 1 << 1;
        // SAFETY: as in `keep_windows`.
        autoreleasepool(|| unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let windows: *mut AnyObject = msg_send![app, windows];
            let count: usize = msg_send![windows, count];
            (0..count).any(|at| {
                let window: *mut AnyObject = msg_send![windows, objectAtIndex: at];
                let state: usize = msg_send![window, occlusionState];
                // The icon in the menu bar has a window, too.
                let main: BOOL = msg_send![window, canBecomeMainWindow];
                from_objc_bool(main) && state & VISIBLE != 0
            })
        })
    }

    /// The caller has checked `available`.
    unsafe fn center() -> *mut AnyObject {
        // SAFETY: the app has a bundle.
        unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] }
    }

    fn add(banner: &Banner) {
        let text = NSString::from_str;
        // SAFETY: each message has the arguments of its method in Apple's headers. The strings and
        // `content` live until the end, and the objects of the other methods until the pool ends.
        autoreleasepool(|| unsafe {
            let content: *mut AnyObject = msg_send![class!(UNMutableNotificationContent), new];
            let Some(content) = Retained::from_retained(content) else {
                return;
            };
            let content = content.as_ptr();
            let _: () = msg_send![content, setTitle: text(&banner.title).as_objc_ptr()];
            let _: () = msg_send![content, setBody: text(&banner.body).as_objc_ptr()];
            let _: () = msg_send![content, setThreadIdentifier: text(&banner.group).as_objc_ptr()];
            let info: *mut AnyObject = msg_send![class!(NSMutableDictionary), dictionary];
            for (name, value) in &banner.info {
                let _: () = msg_send![
                    info,
                    setObject: text(value).as_objc_ptr(),
                    forKey: text(name).as_objc_ptr()
                ];
            }
            let _: () = msg_send![content, setUserInfo: info];
            if let Some(name) = &banner.sound {
                let sound: *mut AnyObject =
                    msg_send![class!(UNNotificationSound), soundNamed: text(name).as_objc_ptr()];
                let _: () = msg_send![content, setSound: sound];
            }
            let request: *mut AnyObject = msg_send![
                class!(UNNotificationRequest),
                requestWithIdentifier: text(&banner.id).as_objc_ptr(),
                content: content,
                trigger: ptr::null::<AnyObject>()
            ];
            let _: () = msg_send![
                center(),
                addNotificationRequest: request,
                withCompletionHandler: ptr::null::<Block<dyn Fn(*mut AnyObject)>>()
            ];
        });
    }
}
