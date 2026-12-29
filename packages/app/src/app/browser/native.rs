use std::path::Path;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSString, NSURL, NSURLRequest};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rune::NativeView;

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
const WINDOW_OPEN_SCRIPT: &str = r#"
(function () {
  const visit = (url) => {
    if (!url) return;
    try { window.location.assign(new URL(url, window.location.href).href); } catch (_) {}
  };
  document.addEventListener("click", (event) => {
    const target = event.target;
    const anchor = target && target.closest ? target.closest("a[target]") : null;
    if (!anchor || !anchor.target || anchor.target === "_self") return;
    const href = anchor.href;
    if (!href) return;
    event.preventDefault();
    visit(href);
  }, true);
  window.open = (url) => {
    visit(url);
    return null;
  };
})();
"#;

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) url: Option<String>,
    pub(super) title: Option<String>,
    pub(super) loading: bool,
    pub(super) can_back: bool,
    pub(super) can_forward: bool,
}

pub(super) struct NativeWebView {
    slot: NativeView,
    view: Option<Retained<AnyObject>>,
}

impl NativeWebView {
    pub(super) fn new() -> Self {
        Self {
            slot: NativeView::new(),
            view: None,
        }
    }

    pub(super) fn slot(&self) -> &NativeView {
        &self.slot
    }

    pub(super) fn load(
        &mut self,
        destination: &str,
        workspace: Option<&Path>,
    ) -> Result<(), String> {
        self.attach()?;
        let view = self
            .view
            .as_deref()
            .ok_or_else(|| "内嵌浏览器尚未就绪".to_owned())?;
        autoreleasepool(|_| {
            if let Some(path) = super::local_path_from_file_url(destination) {
                let file_url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
                let access = workspace
                    .filter(|root| path.starts_with(root))
                    .or_else(|| path.parent())
                    .unwrap_or_else(|| Path::new("/"));
                let access_url =
                    NSURL::fileURLWithPath(&NSString::from_str(&access.to_string_lossy()));
                unsafe {
                    let _: *mut AnyObject = msg_send![
                        view,
                        loadFileURL: &*file_url,
                        allowingReadAccessToURL: &*access_url,
                    ];
                }
                return Ok(());
            }
            let ns_url = NSURL::URLWithString(&NSString::from_str(destination))
                .ok_or_else(|| "无法解析网页地址".to_owned())?;
            let request = NSURLRequest::requestWithURL(&ns_url);
            unsafe {
                let _: *mut AnyObject = msg_send![view, loadRequest: &*request];
            }
            Ok(())
        })
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let Some(view) = self.view.as_deref() else {
            return Snapshot::default();
        };
        autoreleasepool(|_| unsafe {
            let loading: bool = msg_send![view, isLoading];
            let can_back: bool = msg_send![view, canGoBack];
            let can_forward: bool = msg_send![view, canGoForward];
            let title_pointer: *mut NSString = msg_send![view, title];
            let title = (!title_pointer.is_null())
                .then(|| (&*title_pointer).to_string())
                .filter(|title| !title.trim().is_empty());
            let url_object: *mut AnyObject = msg_send![view, URL];
            let url = if url_object.is_null() {
                None
            } else {
                let absolute: *mut NSString = msg_send![url_object, absoluteString];
                (!absolute.is_null())
                    .then(|| (&*absolute).to_string())
                    .filter(|url| !url.trim().is_empty())
            };
            Snapshot {
                url,
                title,
                loading,
                can_back,
                can_forward,
            }
        })
    }

    pub(super) fn reload(&self) -> bool {
        let Some(view) = self.view.as_deref() else {
            return false;
        };
        unsafe {
            let _: *mut AnyObject = msg_send![view, reload];
        }
        true
    }

    pub(super) fn back(&self) -> bool {
        let Some(view) = self.view.as_deref() else {
            return false;
        };
        let available: bool = unsafe { msg_send![view, canGoBack] };
        if available {
            unsafe {
                let _: *mut AnyObject = msg_send![view, goBack];
            }
        }
        available
    }

    pub(super) fn forward(&self) -> bool {
        let Some(view) = self.view.as_deref() else {
            return false;
        };
        let available: bool = unsafe { msg_send![view, canGoForward] };
        if available {
            unsafe {
                let _: *mut AnyObject = msg_send![view, goForward];
            }
        }
        available
    }

    fn attach(&mut self) -> Result<(), String> {
        if self.view.is_some() {
            return Ok(());
        }
        let _main_thread =
            MainThreadMarker::new().ok_or_else(|| "内嵌浏览器只能在主线程创建".to_owned())?;
        let handle = self
            .slot
            .window_handle()
            .map_err(|error| format!("原生浏览器宿主不可用：{error}"))?;
        let host_pointer = match handle.as_raw() {
            RawWindowHandle::AppKit(handle) => handle.ns_view.as_ptr().cast::<AnyObject>(),
            _ => return Err("当前窗口不支持 AppKit 原生视图".to_owned()),
        };
        if host_pointer.is_null() {
            return Err("原生浏览器宿主为空".to_owned());
        }

        autoreleasepool(|_| unsafe {
            let configuration_class = AnyClass::get(c"WKWebViewConfiguration")
                .ok_or_else(|| "系统缺少 WebKit 配置类".to_owned())?;
            let configuration_pointer: *mut AnyObject = msg_send![configuration_class, new];
            let configuration = Retained::from_raw(configuration_pointer)
                .ok_or_else(|| "无法创建 WebKit 配置".to_owned())?;

            let preferences: *mut AnyObject = msg_send![&*configuration, preferences];
            if !preferences.is_null() {
                let _: () = msg_send![
                    preferences,
                    setJavaScriptCanOpenWindowsAutomatically: false,
                ];
            }
            let content_controller: *mut AnyObject =
                msg_send![&*configuration, userContentController];
            if !content_controller.is_null()
                && let Some(script_class) = AnyClass::get(c"WKUserScript")
            {
                let source = NSString::from_str(WINDOW_OPEN_SCRIPT);
                let allocated: *mut AnyObject = msg_send![script_class, alloc];
                let script_pointer: *mut AnyObject = msg_send![
                    allocated,
                    initWithSource: &*source,
                    injectionTime: 1isize,
                    forMainFrameOnly: true,
                ];
                if !script_pointer.is_null() {
                    let _: () = msg_send![content_controller, addUserScript: script_pointer];
                    let _ = Retained::from_raw(script_pointer);
                }
            }

            let web_view_class =
                AnyClass::get(c"WKWebView").ok_or_else(|| "系统缺少 WebKit 浏览器类".to_owned())?;
            let allocated: *mut AnyObject = msg_send![web_view_class, alloc];
            let view_pointer: *mut AnyObject = msg_send![
                allocated,
                initWithFrame: CGRect::ZERO,
                configuration: &*configuration,
            ];
            let view = Retained::from_raw(view_pointer)
                .ok_or_else(|| "无法创建内嵌浏览器视图".to_owned())?;
            let user_agent = NSString::from_str(USER_AGENT);
            let _: () = msg_send![&*view, setCustomUserAgent: &*user_agent];
            let _: () = msg_send![&*view, setAllowsBackForwardNavigationGestures: true];
            let _: () = msg_send![&*view, setAllowsLinkPreview: true];
            let host: &AnyObject = &*host_pointer;
            let _: () = msg_send![host, addSubview: &*view];
            self.slot.set_occupied(true);
            self.view = Some(view);
            Ok(())
        })
    }
}
