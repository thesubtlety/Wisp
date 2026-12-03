//! The native side of the meeting offer banner: an `NSPanel` that holds the banner's web view.
//!
//! Tauri creates plain windows. The banner needs two things that macOS gives only to a panel that
//! is created with the non-activating style (checked on macOS 27.2):
//!
//! - It shows over another app's full-screen window. A plain window stays on the desktop Spaces,
//!   whatever its level or collection behaviour.
//! - The window server marks it "prevents activation", so a click on "Not now" leaves the meeting
//!   app in front. A panel that gets the style after it is created does not get that mark.
//!
//! So the web view is created in a hidden Tauri window, and its content view is then moved into a
//! panel made here. The Tauri window stays hidden and keeps an empty view. Tauri still owns the web
//! view (page load, `eval`, commands). This module owns where the panel is and whether it is on
//! screen. All of it runs on the main thread.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSFloatingWindowLevel, NSPanel, NSScreen, NSStatusBar,
    NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use tauri::{AppHandle, Manager, WebviewWindow};
use wisp_core::banner::{self, Rect, Screen};

use super::{OfferState, LABEL};

/// Moves the web view of `window` into a new panel. Called once, right after the window is built.
pub(super) fn adopt(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|webview| {
        // SAFETY: `with_webview` runs this on the main thread and passes the NSWindow that holds
        // the web view, which is still the Tauri window here.
        unsafe { adopt_on_main(webview.ns_window()) }
    })
}

/// # Safety
/// Must run on the main thread. `tauri_window` must be null or a live `NSWindow`.
unsafe fn adopt_on_main(tauri_window: *mut c_void) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(tauri_window) = tauri_window.cast::<NSWindow>().as_ref() else {
        return;
    };
    let Some(content) = tauri_window.contentView() else {
        return;
    };
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        mtm.alloc(),
        content.frame(),
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setReleasedWhenClosed(false);
    panel.setLevel(NSFloatingWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    // A panel hides when its app is not active unless told otherwise, and Wisp usually is not.
    panel.setHidesOnDeactivate(false);
    // Show even while Wisp itself is hidden (⌘H).
    panel.setCanHide(false);
    // Transparent, so only the banner drawn by the page shows.
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    // Leave an empty view behind. The window library reads this window's content view when the
    // window changes size or lands on a display with another scale (its display is unplugged),
    // and it aborts the app when there is none.
    let placeholder = NSView::initWithFrame(mtm.alloc(), content.frame());
    tauri_window.setContentView(Some(&placeholder));
    panel.setContentView(Some(&content));
    // The panel lives as long as the app. The web view finds it again as its window.
    let _ = Retained::into_raw(panel);
}

/// Puts the panel at the top centre of the screen the pointer is on, `width` × `height` points,
/// and brings it on screen. Wisp does not become the active app. Does nothing when the offer was
/// answered in the meantime.
pub(super) fn show(app: &AppHandle, width: f64, height: f64) {
    on_panel(app, move |app, mtm, panel| {
        if app.state::<OfferState>().current().is_none() {
            return;
        }
        let pointer = NSEvent::mouseLocation();
        let Some(frame) = banner::place(&screens(mtm), (pointer.x, pointer.y), width, height)
        else {
            return;
        };
        panel.setFrame_display(ns_rect(frame), true);
        panel.orderFrontRegardless();
    });
}

/// Takes the panel off screen, unless the offer changed again after change number `change`.
pub(super) fn hide(app: &AppHandle, change: u64) {
    on_panel(app, move |app, _, panel| {
        if app.state::<OfferState>().changes() == change {
            panel.orderOut(None);
        }
    });
}

/// Runs `f` on the main thread with the window that holds the banner's web view: the panel, or
/// the Tauri window if the move into the panel failed.
fn on_panel(
    app: &AppHandle,
    f: impl FnOnce(&AppHandle, MainThreadMarker, &NSWindow) + Send + 'static,
) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    let app = app.clone();
    let _ = window.with_webview(move |webview| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        // SAFETY: on the main thread; `inner()` is the live WKWebView, which is an NSView.
        let view = unsafe { webview.inner().cast::<NSView>().as_ref() };
        if let Some(panel) = view.and_then(NSView::window) {
            f(&app, mtm, &panel);
        }
    });
}

/// Every display, with the height its menu bar or camera notch takes at the top.
fn screens(mtm: MainThreadMarker) -> Vec<Screen> {
    // `visibleFrame` leaves no room for a menu bar that is set to hide, yet that menu bar still
    // slides down over the top strip when the pointer reaches it. Keep the banner below the strip
    // in every case.
    //
    // `safeAreaInsets` needs macOS 12. This runs only for an offer, and an offer needs a detected
    // meeting, which needs macOS 14.2.
    let menu_bar = NSStatusBar::systemStatusBar().thickness();
    NSScreen::screens(mtm)
        .iter()
        .map(|screen| {
            let frame = screen.frame();
            let visible = screen.visibleFrame();
            let reserved = top(frame) - top(visible);
            Screen {
                frame: rect(frame),
                top_inset: reserved.max(screen.safeAreaInsets().top).max(menu_bar),
            }
        })
        .collect()
}

fn top(rect: NSRect) -> f64 {
    rect.origin.y + rect.size.height
}

fn rect(rect: NSRect) -> Rect {
    Rect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

fn ns_rect(rect: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.x, rect.y),
        NSSize::new(rect.width, rect.height),
    )
}
