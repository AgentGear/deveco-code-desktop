//! Prevents idle system sleep while an Agent turn is running.
//!
//! The state machine lives here so the settings toggle and the poll hook only
//! need to call [`KeepAwake::set`] with the desired state; the macOS backend
//! takes a `NSProcessInfo` activity assertion with `NSActivityUserInitiated`
//! (which includes `NSActivityIdleSystemSleepDisabled`).

#[derive(Default)]
pub(super) struct KeepAwake {
    active: bool,
    #[cfg(target_os = "macos")]
    activity: Option<macos::Activity>,
}

impl KeepAwake {
    pub(super) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    /// Applies `want`; returns `true` when the state actually changed.
    pub(super) fn set(&mut self, want: bool) -> bool {
        if self.active == want {
            return false;
        }
        self.active = want;
        #[cfg(target_os = "macos")]
        {
            self.activity = if want { macos::Activity::begin() } else { None };
        }
        true
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;

    /// `NSActivityUserInitiated` already includes `NSActivityIdleSystemSleepDisabled`.
    const ACTIVITY_USER_INITIATED: u64 = 0x00FF_FFFF;

    pub(super) struct Activity {
        token: Retained<AnyObject>,
    }

    impl Activity {
        pub(super) fn begin() -> Option<Self> {
            let process_info_class = AnyClass::get(c"NSProcessInfo")?;
            let reason = NSString::from_str("DevEco Code Desktop：Agent 正在运行");
            unsafe {
                let process_info: *mut AnyObject = msg_send![process_info_class, processInfo];
                if process_info.is_null() {
                    return None;
                }
                let token: *mut AnyObject = msg_send![
                    process_info,
                    beginActivityWithOptions: ACTIVITY_USER_INITIATED,
                    reason: &*reason,
                ];
                Retained::retain(token).map(|token| Self { token })
            }
        }
    }

    impl Drop for Activity {
        fn drop(&mut self) {
            let Some(process_info_class) = AnyClass::get(c"NSProcessInfo") else {
                return;
            };
            unsafe {
                let process_info: *mut AnyObject = msg_send![process_info_class, processInfo];
                if !process_info.is_null() {
                    let _: () = msg_send![process_info, endActivity: &*self.token];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::KeepAwake;

    #[test]
    fn set_only_reports_real_transitions() {
        let mut guard = KeepAwake::new();
        assert!(!guard.is_active());
        assert!(!guard.set(false));
        assert!(!guard.is_active());
        assert!(guard.set(true));
        assert!(guard.is_active());
        assert!(!guard.set(true));
        assert!(guard.is_active());
        assert!(guard.set(false));
        assert!(!guard.is_active());
        assert!(!guard.set(false));
    }
}
