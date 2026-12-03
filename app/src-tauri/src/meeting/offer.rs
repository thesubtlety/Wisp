//! The meeting offer as a floating banner (macOS).
//!
//! When a meeting is detected, Wisp asks "Start transcribing?" (and, when the recorded meeting
//! ends, "Stop?"). The question shows in a small banner at the top centre of the screen the
//! pointer is on, above every app's windows, including an app in full screen.
//!
//! The main window still decides when an offer exists and what it says: it owns the session state
//! and the translations. It sends the offer here with [`set_meeting_offer`]. The banner is a
//! second web page (`/meeting-offer`) that draws the offer, reports the size it needs
//! ([`meeting_offer_fit`]) and reports the answer ([`meeting_offer_answer`]).
//!
//! The banner's web view is created in a hidden Tauri window and then moved into a native panel;
//! see [`panel`] for why.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

#[cfg(target_os = "macos")]
mod panel;

/// The banner exists only on macOS; elsewhere these do nothing (no meeting is detected there).
#[cfg(not(target_os = "macos"))]
mod panel {
    pub(super) fn show(_: &tauri::AppHandle, _: f64, _: f64) {}
    pub(super) fn hide(_: &tauri::AppHandle, _: u64) {}
}

/// Label of the hidden window whose web view draws the banner.
const LABEL: &str = "meeting-offer";
/// The banner page's route in the frontend.
#[cfg(target_os = "macos")]
const ROUTE: &str = "meeting-offer";
/// Tells the main window that the user dismissed the offer ("Not now" / "Keep going").
pub(crate) const DISMISSED_EVENT: &str = "meeting-offer://dismissed";

/// The banner fades out before its panel leaves the screen, so the next offer never opens on a
/// stale picture of this one.
const FADE_OUT: Duration = Duration::from_millis(250);

/// Limits, in points, on the panel size the banner page may ask for. The largest leaves room for
/// the widest banner (646 with its padding) plus the space the page keeps around it for a shadow.
const MIN_SIZE: (f64, f64) = (120.0, 40.0);
const MAX_SIZE: (f64, f64) = (700.0, 240.0);

/// Which question the banner asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OfferKind {
    /// A meeting started while Wisp is idle: start transcribing?
    Detected,
    /// The recorded meeting ended: stop transcribing?
    Ended,
}

/// What the banner shows. The main window sends the words already translated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Offer {
    kind: OfferKind,
    text: String,
    accept: String,
    dismiss: String,
    /// The main window's colour theme (`"light"` or `"dark"`), so the banner matches it.
    theme: String,
    /// The main window's language tag, for the banner's `lang` attribute.
    lang: String,
}

/// The offer on show, if any.
#[derive(Default)]
pub(crate) struct OfferState {
    current: Mutex<Option<Offer>>,
    /// Counts changes, so a delayed hide can tell that a newer offer replaced the one it was for.
    changes: AtomicU64,
}

impl OfferState {
    fn current(&self) -> Option<Offer> {
        self.current.lock().ok().and_then(|current| current.clone())
    }

    // Read by the panel (macOS) and by the tests.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    /// Stores `offer`. Returns the new change count, or `None` when it is the offer already held.
    fn replace(&self, offer: Option<Offer>) -> Option<u64> {
        let mut current = self.current.lock().ok()?;
        if *current == offer {
            return None;
        }
        *current = offer;
        Some(self.changes.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

/// Builds the banner's window. Called once from the app's setup hook.
pub(crate) fn init(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    if let Err(e) = build(app) {
        eprintln!("wisp: meeting offer banner failed to build: {e}");
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

#[cfg(target_os = "macos")]
fn build(app: &AppHandle) -> tauri::Result<()> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};

    if app.get_webview_window(LABEL).is_some() {
        return Ok(());
    }
    // Built hidden and never shown itself: its web view moves into the panel. It must be built at
    // startup, because creating a web view makes Wisp the active app.
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(ROUTE.into()))
        .title("")
        .inner_size(MAX_SIZE.0, MAX_SIZE.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .visible(false)
        .focused(false)
        .focusable(false)
        .skip_taskbar(true)
        // A click on a window that does not have keyboard focus must reach the buttons first time.
        .accept_first_mouse(true)
        // Only used if the move into the panel fails and this window has to be the banner.
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .build()?;
    panel::adopt(&window)
}

/// The main window reports the offer to show, or `None` to take the banner away.
#[tauri::command]
pub(crate) fn set_meeting_offer(app: AppHandle, offer: Option<Offer>) {
    publish(&app, offer);
}

/// The banner page asks for the offer when it loads, in case one was set before it was ready.
#[tauri::command]
pub(crate) fn meeting_offer_current(state: State<'_, OfferState>) -> Option<Offer> {
    state.current()
}

/// The banner page reports the panel size it needs once it has drawn an offer. The panel takes
/// that size at the top centre of the screen the pointer is on, and comes on screen.
#[tauri::command]
pub(crate) fn meeting_offer_fit(app: AppHandle, width: f64, height: f64) {
    if let Some((width, height)) = panel_size(width, height) {
        panel::show(&app, width, height);
    }
}

/// The user's answer from the banner. Accepting acts like the menu bar's Start or Stop item. The
/// banner goes away at once either way, without waiting for the main window.
#[tauri::command]
pub(crate) fn meeting_offer_answer(app: AppHandle, accept: bool) {
    let Some(offer) = app.state::<OfferState>().current() else {
        return;
    };
    publish(&app, None);
    match (offer.kind, accept) {
        (OfferKind::Detected, true) => crate::tray::request_start(&app),
        (OfferKind::Ended, true) => crate::tray::request_stop(&app),
        (_, false) => {
            let _ = app.emit(DISMISSED_EVENT, ());
        }
    }
}

/// Stores the offer and passes it to the banner page. Nothing happens when it did not change.
fn publish(app: &AppHandle, offer: Option<Offer>) {
    let Some(change) = app.state::<OfferState>().replace(offer.clone()) else {
        return;
    };
    send_to_banner(app, offer.as_ref());
    if offer.is_none() {
        hide_after_fade(app, change);
    }
}

/// Hands the offer to the banner page, the same way the dictation pill is driven. The `&&` guard
/// keeps this harmless before the page has defined the function.
fn send_to_banner(app: &AppHandle, offer: Option<&Offer>) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    // JSON is valid JavaScript, so the offer can be passed as a literal.
    if let Ok(json) = serde_json::to_string(&offer) {
        let _ = window.eval(format!("window.wispOffer && window.wispOffer({json})"));
    }
}

fn hide_after_fade(app: &AppHandle, change: u64) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(FADE_OUT);
        panel::hide(&app, change);
    });
}

/// Bounds the size the page asked for, so a bad value can never cover the screen.
fn panel_size(width: f64, height: f64) -> Option<(f64, f64)> {
    (width.is_finite() && height.is_finite()).then(|| {
        (
            width.clamp(MIN_SIZE.0, MAX_SIZE.0),
            height.clamp(MIN_SIZE.1, MAX_SIZE.1),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(text: &str) -> Offer {
        Offer {
            kind: OfferKind::Detected,
            text: text.to_owned(),
            accept: "Start transcribing".to_owned(),
            dismiss: "Not now".to_owned(),
            theme: "dark".to_owned(),
            lang: "en".to_owned(),
        }
    }

    #[test]
    fn event_name_matches_the_page() {
        // The main window listens on this exact string.
        assert_eq!(DISMISSED_EVENT, "meeting-offer://dismissed");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn route_has_a_page_in_the_frontend() {
        // A missing route does not fail to load. The app falls back to the main page, which would
        // then show inside the banner's panel.
        let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../src/routes")
            .join(ROUTE)
            .join("+page.svelte");
        assert!(page.is_file(), "{} is missing", page.display());
    }

    #[test]
    fn offer_json_shape_is_pinned() {
        // The main page builds an offer with these field names and the banner page reads them. A
        // change here must be made in both pages too.
        let json = r#"{"kind":"ended","text":"Zoom ended. Stop transcribing?","accept":"Stop","dismiss":"Keep going","theme":"light","lang":"zh-Hans"}"#;
        let parsed: Offer = serde_json::from_str(json).expect("the page's offer parses");
        assert_eq!(parsed.kind, OfferKind::Ended);
        assert_eq!(parsed.dismiss, "Keep going");
        assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
    }

    #[test]
    fn state_counts_only_real_changes() {
        let state = OfferState::default();
        assert_eq!(state.replace(None), None);
        assert_eq!(state.replace(Some(offer("Zoom"))), Some(1));
        assert_eq!(state.replace(Some(offer("Zoom"))), None);
        assert_eq!(state.replace(Some(offer("Teams"))), Some(2));
        assert_eq!(state.current(), Some(offer("Teams")));
        assert_eq!(state.replace(None), Some(3));
        assert_eq!(state.changes(), 3);
    }

    #[test]
    fn panel_size_is_bounded() {
        assert_eq!(panel_size(500.0, 90.0), Some((500.0, 90.0)));
        assert_eq!(panel_size(1e9, 1e9), Some(MAX_SIZE));
        assert_eq!(panel_size(0.0, -5.0), Some(MIN_SIZE));
        assert_eq!(panel_size(f64::NAN, 90.0), None);
        assert_eq!(panel_size(500.0, f64::INFINITY), None);
    }
}
