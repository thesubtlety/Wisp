//! On-device streaming speech recognition through macOS 26's `SpeechAnalyzer` / `SpeechTranscriber`,
//! behind the same [`StreamingAsrEngine`] trait as the other live engines.
//!
//! Unlike the Whisper/Parakeet engines this downloads **no model of ours** — Apple ships the recogniser
//! and fetches the per-language asset itself on first use — so it's a zero-download, low-power live
//! option on a Mac. The native work lives in `swift/WispSpeech.swift`; this is the safe Rust wrapper.
//!
//! macOS only; every other target compiles a stub whose [`is_available`] returns `false`. The pure
//! helpers ([`locale_for_language`], emission selection) live at the crate root so they compile and
//! test on every platform.

use std::collections::VecDeque;

/// Whether on-device Apple speech recognition can run here (macOS 26+). Always `false` off macOS.
#[cfg(not(target_os = "macos"))]
pub fn is_available() -> bool {
    false
}

#[cfg(target_os = "macos")]
pub use mac::{is_available, AppleSpeechEngine};

/// Maps a Wisp language code (`"en"`, `"zh"`, `"yue"`, `"auto"`, …) to the BCP-47 locale identifier the
/// Apple recogniser expects (`"en-US"`, `"zh-CN"`, `"zh-HK"`, …). `"auto"` is passed through so the
/// Swift side can resolve it to the system locale; an unknown bare code falls back to US English, while
/// an already region-qualified tag (e.g. `"en-GB"`) passes through verbatim.
pub fn locale_for_language(language: &str) -> String {
    let lower = language.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "auto" | "" => "auto",
        "en" => "en-US",
        "zh" | "cmn" => "zh-CN",
        // Cantonese: Apple ships its on-device asset under the Hong Kong Chinese locale.
        "yue" => "zh-HK",
        "ja" => "ja-JP",
        "ko" => "ko-KR",
        "es" => "es-ES",
        "fr" => "fr-FR",
        "de" => "de-DE",
        "it" => "it-IT",
        "pt" => "pt-BR",
        "ru" => "ru-RU",
        "ar" => "ar-SA",
        "hi" => "hi-IN",
        // Already a region-qualified tag (e.g. "en-GB", "zh-TW") — pass it through untouched.
        other if other.contains('-') => return language.trim().to_owned(),
        _ => "en-US",
    };
    mapped.to_owned()
}

/// What to surface from the recogniser this poll. A finalised utterance takes priority; otherwise a
/// *changed* volatile partial; otherwise nothing — so an unchanged partial isn't re-emitted every frame.
// Used by the `mac` engine and the cross-platform `pure_tests`; off macOS the engine is absent, so the
// non-test lib build sees these as unused — allow it there rather than re-derive per platform.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum Emission {
    Final(String),
    Partial(String),
    Idle,
}

/// Picks the next [`Emission`] from the drained finals, the current volatile hypothesis, and the text
/// last emitted: a pending final (utterance boundary) wins; else a volatile that actually changed; else
/// idle. Emitting a final clears `last_partial`, so the next utterance's first partial always surfaces.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn select_emission(
    finals: &mut VecDeque<String>,
    volatile: &str,
    last_partial: &mut String,
) -> Emission {
    if let Some(text) = finals.pop_front() {
        last_partial.clear();
        return Emission::Final(text);
    }

    if volatile.is_empty() || volatile == last_partial {
        return Emission::Idle;
    }

    *last_partial = volatile.to_owned();
    Emission::Partial(volatile.to_owned())
}

/// Everything still owed once the audio has ended: the drained finals in order, then the volatile
/// hypothesis if it changed since it was last emitted.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn owed_emissions(
    finals: &mut VecDeque<String>,
    volatile: &str,
    last_partial: &mut String,
) -> Vec<Emission> {
    let mut owed = Vec::new();
    loop {
        match select_emission(finals, volatile, last_partial) {
            Emission::Idle => return owed,
            Emission::Final(text) => owed.push(Emission::Final(text)),
            partial @ Emission::Partial(_) => {
                owed.push(partial);
                return owed;
            }
        }
    }
}

#[cfg(test)]
mod pure_tests {
    use super::*;

    #[test]
    fn locale_maps_known_codes_and_passes_through_qualified_tags() {
        assert_eq!(locale_for_language("en"), "en-US");
        assert_eq!(locale_for_language("zh"), "zh-CN");
        assert_eq!(locale_for_language("yue"), "zh-HK");
        assert_eq!(locale_for_language("ja"), "ja-JP");
        assert_eq!(locale_for_language("auto"), "auto");
        // Region-qualified tags pass through verbatim; unknown bare codes fall back to US English.
        assert_eq!(locale_for_language("en-GB"), "en-GB");
        assert_eq!(locale_for_language("zh-TW"), "zh-TW");
        assert_eq!(locale_for_language("tlh"), "en-US");
        // Case/whitespace-insensitive.
        assert_eq!(locale_for_language(" YUE "), "zh-HK");
    }

    #[test]
    fn a_final_takes_priority_and_clears_the_partial_dedup() {
        let mut finals = VecDeque::from(["hello world".to_owned()]);
        let mut last = "hello".to_owned();
        assert_eq!(
            select_emission(&mut finals, "hello", &mut last),
            Emission::Final("hello world".to_owned())
        );
        assert!(last.is_empty(), "emitting a final resets the de-dup");
    }

    #[test]
    fn a_changed_volatile_emits_once_then_idles_until_it_changes() {
        let mut finals = VecDeque::new();
        let mut last = String::new();

        assert_eq!(
            select_emission(&mut finals, "how are", &mut last),
            Emission::Partial("how are".to_owned())
        );
        // Same volatile again → no re-emit (de-duped).
        assert_eq!(
            select_emission(&mut finals, "how are", &mut last),
            Emission::Idle
        );
        // Grown volatile → emits again.
        assert_eq!(
            select_emission(&mut finals, "how are you", &mut last),
            Emission::Partial("how are you".to_owned())
        );
    }

    #[test]
    fn an_empty_volatile_is_idle() {
        let mut finals = VecDeque::new();
        let mut last = String::new();
        assert_eq!(select_emission(&mut finals, "", &mut last), Emission::Idle);
    }

    #[test]
    fn owed_emissions_are_the_finals_in_order_then_the_changed_volatile() {
        let mut finals = VecDeque::from(["first.".to_owned(), "second.".to_owned()]);
        let mut last = "sec".to_owned();
        assert_eq!(
            owed_emissions(&mut finals, "third", &mut last),
            vec![
                Emission::Final("first.".to_owned()),
                Emission::Final("second.".to_owned()),
                Emission::Partial("third".to_owned()),
            ]
        );
        assert!(finals.is_empty());
    }

    #[test]
    fn nothing_is_owed_when_the_volatile_was_already_emitted() {
        let mut finals = VecDeque::new();
        let mut last = "so far".to_owned();
        assert_eq!(owed_emissions(&mut finals, "so far", &mut last), vec![]);
        assert_eq!(owed_emissions(&mut finals, "", &mut last), vec![]);
    }
}

// `apple_speech_real` (set by build.rs) gates this to builds that compiled the genuine macOS-26 shim;
// on an older SDK we link the unavailable stub, where asserting availability would (correctly) fail.
#[cfg(all(test, target_os = "macos", apple_speech_real))]
mod tests {
    /// Calling across the FFI proves the Swift shim links (static lib + Speech/AVFoundation frameworks +
    /// Swift runtime) and runs. A macOS-26 SDK can build on an older OS, so the expected answer
    /// follows the running OS, not the SDK.
    #[test]
    fn reports_availability_on_this_os() {
        assert_eq!(
            super::is_available(),
            os_major_version() >= 26,
            "Apple on-device speech should be available exactly on macOS 26+"
        );
    }

    fn os_major_version() -> u32 {
        let out = std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .expect("run sw_vers");
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .expect("parse macOS major version")
    }

    /// E2E tier, on-device: needs macOS 26, the US English speech asset, and the JFK sample clip from
    /// the whisper.cpp submodule (skipped without them). Run it on a real Mac:
    /// `cargo test -p wisp-applespeech -- --ignored`.
    ///
    /// The clip is fed in real time and cut right after its last word, the way a push-to-talk key
    /// release cuts the microphone. The recogniser's text trails the audio by up to about a second,
    /// so at the cut it has not reported the last words. `finish` must return them.
    #[test]
    #[ignore = "needs on-device Apple speech and takes 11 s; run with --ignored on a real Mac"]
    fn finish_returns_the_words_spoken_just_before_the_audio_ended() {
        use std::time::{Duration, Instant};
        use wisp_core::engine::{StreamingAsrEngine, StreamingResult};

        const RATE: u32 = 16_000;
        const CHUNK: usize = 320; // 20 ms, about what the microphone delivers
        const LAST_WORD_ENDS: f64 = 10.6; // seconds into the clip

        if !super::is_available() {
            return;
        }
        let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wisp-engine-whisper-cpp/vendor/whisper.cpp/samples/jfk.wav");
        let Ok(wav) = std::fs::read(&clip) else {
            eprintln!("skipped: no sample clip at {}", clip.display());
            return;
        };
        // 16-bit mono PCM at 16 kHz: the samples follow the `data` chunk header.
        let data = wav
            .windows(4)
            .position(|w| w == b"data")
            .expect("a data chunk")
            + 8;
        let samples: Vec<f32> = wav[data..]
            .chunks_exact(2)
            .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
            .collect();
        let cut = ((LAST_WORD_ENDS * f64::from(RATE)) as usize).min(samples.len());

        // The text a caller has: the closed utterances, then the open one's newest hypothesis.
        fn hear(result: StreamingResult, closed: &mut Vec<String>, open: &mut String) {
            if result.text.is_empty() {
                return;
            }
            if result.is_endpoint {
                closed.push(result.text.trim().to_owned());
                open.clear();
            } else {
                *open = result.text.trim().to_owned();
            }
        }
        let text = |closed: &[String], open: &str| format!("{} {open}", closed.join(" "));

        let mut engine = super::AppleSpeechEngine::new("en-US").expect("the engine starts");
        let (mut closed, mut open) = (Vec::new(), String::new());
        let start = Instant::now();
        let mut fed = 0;
        while fed < cut {
            let end = (fed + CHUNK).min(cut);
            hear(
                engine.accept_waveform(RATE, &samples[fed..end]),
                &mut closed,
                &mut open,
            );
            fed = end;
            let due = Duration::from_secs_f64(fed as f64 / f64::from(RATE));
            if let Some(wait) = due.checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        let at_the_cut = text(&closed, &open);

        let asked = Instant::now();
        for result in engine.finish() {
            hear(result, &mut closed, &mut open);
        }
        let after_finish = text(&closed, &open);
        eprintln!(
            "at the cut: {at_the_cut:?}\nafter finish ({:?}): {after_finish:?}",
            asked.elapsed()
        );

        assert!(
            after_finish.to_lowercase().contains("for your country"),
            "the last words are missing. At the cut: {at_the_cut:?}. After finish: {after_finish:?}"
        );
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::collections::VecDeque;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::{Duration, Instant};

    use wisp_core::engine::{StreamingAsrEngine, StreamingResult};
    use wisp_core::error::{Result, WispError};

    use super::{owed_emissions, select_emission, Emission};

    /// The mono rate fed to the shim; the Swift side resamples it to the analyzer's native format.
    const INPUT_RATE: u32 = 16_000;

    extern "C" {
        fn wisp_applespeech_available() -> bool;
        fn wisp_applespeech_start(
            locale: *const c_char,
            ctx: *mut c_void,
            callback: extern "C" fn(*mut c_void, *const c_char, bool),
            done: extern "C" fn(*mut c_void),
        ) -> *mut c_void;
        fn wisp_applespeech_feed(handle: *mut c_void, samples: *const f32, count: usize, rate: f64);
        fn wisp_applespeech_finish(handle: *mut c_void);
        fn wisp_applespeech_stop(handle: *mut c_void);
    }

    /// The longest [`AppleSpeechEngine::finish`] waits for the recogniser's last results. They
    /// normally arrive within a fraction of a second. The limit keeps a recogniser that does not
    /// answer from holding up a stop.
    const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

    /// Whether on-device Apple speech recognition can run here (macOS 26+).
    pub fn is_available() -> bool {
        unsafe { wisp_applespeech_available() }
    }

    /// The C callback the Swift shim invokes for each (partial/final) result. `ctx` is a leaked
    /// `Sender<Event>` — see [`AppleSpeechEngine::new`] for why it is intentionally never freed.
    extern "C" fn on_result(ctx: *mut c_void, text: *const c_char, is_final: bool) {
        if ctx.is_null() || text.is_null() {
            return;
        }
        let tx = unsafe { &*(ctx as *const Sender<Event>) };
        let text = unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned();
        let _ = tx.send(Event::Result { text, is_final });
    }

    /// The C callback the Swift shim invokes once, after its last result. `ctx` as in [`on_result`].
    extern "C" fn on_done(ctx: *mut c_void) {
        if ctx.is_null() {
            return;
        }
        let tx = unsafe { &*(ctx as *const Sender<Event>) };
        let _ = tx.send(Event::Done);
    }

    enum Event {
        Result {
            text: String,
            is_final: bool,
        },
        /// The recogniser has delivered its last result.
        Done,
    }

    /// A live [`StreamingAsrEngine`] backed by the Apple recogniser. Results arrive asynchronously on the
    /// shim's thread and are drained, on the pull-based [`accept_waveform`](Self::accept_waveform), into
    /// Wisp's partial/final model: a final segment ends an utterance (`is_endpoint`), the in-progress
    /// volatile text is the partial (emitted only when it changes).
    pub struct AppleSpeechEngine {
        handle: *mut c_void,
        events: Receiver<Event>,
        /// Final segments waiting to be surfaced one-per-call as endpoints.
        finals: VecDeque<String>,
        /// The current in-progress (volatile) hypothesis.
        volatile: String,
        /// The partial text last emitted, so an unchanged volatile isn't re-sent every frame.
        last_partial: String,
        /// The shim has delivered its last result.
        done: bool,
    }

    // The handle is a heap session owned solely by this engine; the `Receiver` is `Send`. The shim only
    // touches the handle/ctx, never Rust state, so moving the engine across threads is sound.
    unsafe impl Send for AppleSpeechEngine {}

    impl AppleSpeechEngine {
        /// Starts a recogniser for `locale` (BCP-47, e.g. `en-US`, `zh-CN`, `zh-HK`, or `auto` for the
        /// system locale). Errors if the OS is too old for the API.
        pub fn new(locale: &str) -> Result<Self> {
            if !is_available() {
                return Err(WispError::Engine(
                    "Apple on-device speech needs macOS 26 or newer".to_owned(),
                ));
            }

            let (tx, events) = channel::<Event>();
            // The shim holds this `ctx` for the session's lifetime and its result Task may fire the
            // callback briefly *after* `stop`, so freeing the `Sender` on drop would risk a use-after-free.
            // It is one small allocation per session, so we leak it deliberately rather than race.
            let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;

            let locale_c = CString::new(locale).unwrap_or_default();
            let handle =
                unsafe { wisp_applespeech_start(locale_c.as_ptr(), ctx, on_result, on_done) };
            if handle.is_null() {
                return Err(WispError::Engine(
                    "Apple on-device speech is unavailable".to_owned(),
                ));
            }

            Ok(Self {
                handle,
                events,
                finals: VecDeque::new(),
                volatile: String::new(),
                last_partial: String::new(),
                done: false,
            })
        }

        /// Files one event from the shim into `finals` / `volatile`.
        fn apply(&mut self, event: Event) {
            match event {
                Event::Result {
                    text,
                    is_final: true,
                } => {
                    let text = text.trim().to_owned();
                    if !text.is_empty() {
                        self.finals.push_back(text);
                    }
                    self.volatile.clear();
                }
                Event::Result { text, .. } => self.volatile = text,
                Event::Done => self.done = true,
            }
        }

        /// Drains every result the shim has delivered into `finals` / `volatile`.
        fn drain(&mut self) {
            while let Ok(event) = self.events.try_recv() {
                self.apply(event);
            }
        }
    }

    impl StreamingAsrEngine for AppleSpeechEngine {
        fn accept_waveform(&mut self, sample_rate: u32, samples: &[f32]) -> StreamingResult {
            if !samples.is_empty() {
                unsafe {
                    wisp_applespeech_feed(
                        self.handle,
                        samples.as_ptr(),
                        samples.len(),
                        f64::from(sample_rate),
                    );
                }
            }

            self.drain();

            match select_emission(&mut self.finals, &self.volatile, &mut self.last_partial) {
                Emission::Final(text) => StreamingResult::new(text, true),
                Emission::Partial(text) => StreamingResult::new(text, false),
                Emission::Idle => StreamingResult::new(String::new(), false),
            }
        }

        fn input_sample_rate(&self) -> u32 {
            INPUT_RATE
        }

        fn reset(&mut self) {
            self.finals.clear();
            self.volatile.clear();
            self.last_partial.clear();
        }

        /// The recogniser's text trails its audio by up to about a second. This ends the input and
        /// waits, up to [`FINISH_TIMEOUT`], until the recogniser has delivered the rest.
        fn finish(&mut self) -> Vec<StreamingResult> {
            unsafe { wisp_applespeech_finish(self.handle) };

            let deadline = Instant::now() + FINISH_TIMEOUT;
            while !self.done {
                let left = deadline.saturating_duration_since(Instant::now());
                match self.events.recv_timeout(left) {
                    Ok(event) => self.apply(event),
                    // The limit passed: go on with what has arrived.
                    Err(_) => break,
                }
            }

            owed_emissions(&mut self.finals, &self.volatile, &mut self.last_partial)
                .into_iter()
                .filter_map(|emission| match emission {
                    Emission::Final(text) => Some(StreamingResult::new(text, true)),
                    Emission::Partial(text) => Some(StreamingResult::new(text, false)),
                    Emission::Idle => None,
                })
                .collect()
        }
    }

    impl Drop for AppleSpeechEngine {
        fn drop(&mut self) {
            unsafe { wisp_applespeech_stop(self.handle) };
        }
    }
}
