//! Meeting detection shell (macOS 14.2+): every couple of seconds, read which apps run microphone
//! input, classify them, and feed [`wisp_core::meeting::MeetingDetector`]. Its events become a UI
//! event and a tray status. The page turns the event into an offer, which shows in a floating
//! banner ([`offer`]). Nothing here ever starts or stops recording; the user is asked first.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use wisp_core::meeting::{Confidence, DetectedMeeting, MeetingEvent};

pub(crate) mod offer;
#[cfg(target_os = "macos")]
mod probe;

/// A meeting started while Wisp is idle: payload [`MeetingDto`].
pub(crate) const DETECTED_EVENT: &str = "meeting://detected";
/// The recorded meeting ended: payload [`MeetingDto`].
pub(crate) const ENDED_EVENT: &str = "meeting://ended";
/// The detected meeting went away before the user answered.
pub(crate) const GONE_EVENT: &str = "meeting://gone";

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Detection settings and the latest confirmed meeting, shared by the poller, tray, and commands.
pub(crate) struct MeetingState {
    /// The user's "Detect meetings" setting. Off until the page sends the saved value.
    enabled: AtomicBool,
    /// Whether this OS can list audio processes at all.
    supported: AtomicBool,
    /// The meeting of the current detection episode, for the tray status line.
    current: Mutex<Option<DetectedMeeting>>,
}

impl Default for MeetingState {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            supported: AtomicBool::new(cfg!(target_os = "macos")),
            current: Mutex::new(None),
        }
    }
}

impl MeetingState {
    pub(crate) fn current(&self) -> Option<DetectedMeeting> {
        self.current.lock().ok().and_then(|m| m.clone())
    }
}

/// A detected meeting, for the UI.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MeetingDto {
    app: String,
    service: Option<String>,
    /// A browser holds the mic, but its window titles were unreadable.
    low_confidence: bool,
}

impl From<&DetectedMeeting> for MeetingDto {
    fn from(m: &DetectedMeeting) -> Self {
        Self {
            app: m.app.clone(),
            service: m.service.clone(),
            low_confidence: m.confidence == Confidence::Low,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MeetingDetectionStatus {
    supported: bool,
    enabled: bool,
}

/// Turns detection on or off (the page sends the saved setting at startup and on every change).
#[tauri::command]
pub(crate) fn set_meeting_detection(
    state: State<'_, MeetingState>,
    enabled: bool,
) -> MeetingDetectionStatus {
    state.enabled.store(enabled, Ordering::SeqCst);
    MeetingDetectionStatus {
        supported: state.supported.load(Ordering::SeqCst),
        enabled,
    }
}

/// Starts the background poller. A no-op off macOS or where Core Audio can't list processes.
pub(crate) fn spawn_poller(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        if probe::audio_processes().is_err() {
            app.state::<MeetingState>()
                .supported
                .store(false, Ordering::SeqCst);
            return;
        }
        let app = app.clone();
        std::thread::spawn(move || poll_loop(&app));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

#[cfg(target_os = "macos")]
fn poll_loop(app: &AppHandle) {
    use wisp_core::meeting::{classify, MeetingDetector};

    let started = std::time::Instant::now();
    let own_pid = std::process::id() as i32;
    let own_bundle = app.config().identifier.clone();
    let mut detector = MeetingDetector::new();
    loop {
        std::thread::sleep(POLL_INTERVAL);
        let state = app.state::<MeetingState>();
        if !state.enabled.load(Ordering::SeqCst) {
            if detector.current().is_some() {
                detector.reset();
                publish_current(app, None);
                let _ = app.emit(GONE_EVENT, ());
            }
            continue;
        }
        let Ok(mic) = probe::mic_processes(own_pid) else {
            continue;
        };
        let mic: Vec<_> = mic
            .into_iter()
            .filter(|p| p.bundle_id != own_bundle)
            .collect();
        // Window titles are only needed when someone holds the mic.
        let windows = if mic.is_empty() {
            Vec::new()
        } else {
            probe::app_windows(own_pid)
        };
        let event = detector.observe(
            started.elapsed(),
            classify(&mic, &windows),
            crate::live_session_running(app),
        );
        publish_current(app, detector.current().cloned());
        if let Some(event) = event {
            on_event(app, event);
        }
    }
}

/// Stores the episode's meeting and refreshes the tray when it changed.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn publish_current(app: &AppHandle, meeting: Option<DetectedMeeting>) {
    let state = app.state::<MeetingState>();
    let changed = match state.current.lock() {
        Ok(mut current) if *current != meeting => {
            *current = meeting;
            true
        }
        _ => false,
    };
    if changed {
        crate::tray::refresh(app);
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn on_event(app: &AppHandle, event: MeetingEvent) {
    match event {
        MeetingEvent::Detected(m) => {
            let _ = app.emit(DETECTED_EVENT, MeetingDto::from(&m));
        }
        MeetingEvent::Ended(m) => {
            let _ = app.emit(ENDED_EVENT, MeetingDto::from(&m));
        }
        MeetingEvent::Gone => {
            let _ = app.emit(GONE_EVENT, ());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_match_the_page() {
        // The page listens on these exact strings.
        assert_eq!(DETECTED_EVENT, "meeting://detected");
        assert_eq!(ENDED_EVENT, "meeting://ended");
        assert_eq!(GONE_EVENT, "meeting://gone");
    }
}
