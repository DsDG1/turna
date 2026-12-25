---
type: concept
title: Audio, Speech, Accessibility, and Notifications
description: How Turna gates and degrades audio playback, system TTS, speech recognition, vocabulary media, reminders, accessibility feedback, and lifecycle cleanup across platforms.
tags: [audio, tts, speech, accessibility, reminders, lifecycle]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-595a77b26700984e47dfd4de
    resource: repo://lib/application/accessibility_provider.dart
  - id: openwiki-source-ade5c1d7eb847b9f9664daa7
    resource: repo://lib/application/audio_controller.dart
  - id: openwiki-source-410eac48aa845eec49a9124e
    resource: repo://lib/application/read_aloud_gate.dart
  - id: openwiki-source-f1621c7ac02e73b93b88787e
    resource: repo://lib/application/smart_speech.dart
  - id: openwiki-source-434d8900ada828dbc9961050
    resource: repo://lib/service/read_aloud_backend.dart
  - id: openwiki-source-31b122efbf04d76a2b24eca8
    resource: repo://lib/service/speech_backend.dart
  - id: openwiki-source-6a51996f6330b782e38076d4
    resource: repo://lib/service/tts_availability_checker.dart
  - id: openwiki-source-9fb579427973db902c5b78f5
    resource: repo://lib/views/app.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Audio, Speech, Accessibility, and Notifications

Audio and speech are platform capabilities, not guaranteed product behavior. Turna separates user intent, platform support, backend selection, playback lifecycle, and diagnostics so a missing voice or recognizer degrades predictably instead of breaking lessons or leaking audio into the background.

## AudioController boundary

`AudioController` is the application-facing audio facade. It owns system TTS utterances, media-speaker playback, global speech-rate mapping, asset normalization, vocabulary playback, imported-course media, and Official Anki media playback.

UI speed multipliers are not passed directly to `flutter_tts`: flutter_tts treats `0.5` as normal on Android/iOS, so UI `1.0` must map down rather than speaking at roughly double speed. The target range is clamped.

TTS language binding is explicit. On Android the controller prefers Google TTS and must bind a usable locale; failure throws/reports rather than speaking with the wrong voice. `speak` can receive a non-target BCP-47 base language for smart language detection in mixed-content options, card faces, dictionary entries, and translations.

## Media playback ownership

Pre-recorded audio assets may be bundled paths, logical listening IDs, vocabulary IDs, `turnapack://` references, or bare Official Anki media filenames. Renderers should call controller helpers instead of implementing their own path detection.

Vocabulary playback prefers offline audio when present and falls back to TTS. Lookup goes through `VocabAudioResolver`, keeping language-specific vocab maps out of the controller.

Official media resolution is ownership-aware. Bare media names are resolved against the official collection media directory only when available. Image strips can ask for file paths without starting playback. The media player must be stopped before deck/media deletion because open file handles can otherwise make files undeletable, especially on Windows-like filesystem semantics.

## Lifecycle cleanup

The app shell observes lifecycle transitions. When the app is paused, hidden, or detached it stops system TTS and speech playback. This prevents lesson or card audio from continuing in the background and releases file/plugin resources.

Cleanup is not optional polish. Native playback engines, platform channels, and media file handles outlive widget objects if not stopped explicitly. Lesson/review code should use the shared controller rather than owning hidden players that bypass lifecycle cleanup.

## Read-aloud recognition gates

Read-aloud exercises have two independent gates:

1. user intent: the read-aloud/microphone master setting is opt-in;
2. platform capability: `ReadAloudBackend.isSupported` must report a usable recognizer.

`read_aloud_gate.dart` only answers user intent. DI-unavailable test environments read as off rather than throwing. Renderers independently check backend support. Unsupported platforms degrade read-aloud cards to listen-only cards so lessons continue.

The unavailable backend is deliberately loud if `start` is called after `isSupported` false: that is a wiring bug, not a user state. Platform recognition errors map into coarse retryable categories rather than claiming the whole feature is permanently broken.

## Read-aloud backend behavior

The Android/iOS implementation uses `speech_to_text`. It manages initialization, permission/capability state, active-session guards, locale resolution, watchdogs, and plugin status notifications. Complete BCP-47 tags can skip locale enumeration to avoid platform hangs; bare language codes may consult and cache locales.

Watchdogs exist because recognition plugins can stall after `listen()` or near session end. A watchdog surfaces as retryable `recognitionFailed` through the error callback, never as silence.

The backend contract compares word-level intelligibility, not phone-level pronunciation scoring. Model audio uses the normal TTS path; it is not pre-generated per card.

## Speech/TTS backends

`SpeechBackend` abstracts system speech. Android/iOS use `flutter_tts`; OHOS uses platform-specific backends. The interface distinguishes engine existence, language availability, locale selection, speech-rate setting, playback success/failure, and best-effort stop.

Language lists can be empty because the platform cannot answer. Callers must treat empty as unknown, not proof that nothing exists. Playback errors distinguish synthesis failure, stop, and timeout sufficiently for UI retry/reporting.

### OHOS speech reality

The OHOS companion build has multiple speech paths because platform behavior is not uniform. CoreSpeechKit is reached through native/plugin code, while sherpa-onnx provides offline Turkish speech. The sherpa backend exists because a device can report an installed CoreSpeechKit voice, initialize, emit start/complete callbacks, and still produce no audible sound. That false-success behavior made CoreSpeechKit unsafe as the primary path on the verified device.

The sherpa model is Turkish-only and reports that honestly. Do not pad available languages or infer support from engine initialization alone.

## TTS availability diagnostics

`TtsAvailabilityChecker` answers availability/configuration questions without playing audio. Android exposes selectable engine packages and sometimes voice-data-installed state; OHOS exposes one engine plus voice lists through `SpeechBackend`. The checker is where those engine models meet.

Google TTS is preferred for Android Turkish learning quality. There is no bundled offline fallback on the Android path: if the preferred system voice is unavailable, the controller reports an error. Availability logic prefers locale candidates whose voice data is installed, not merely advertised.

Concurrent `configureSystemEngine` calls are serialized because concurrent `FlutterTts.setEngine` races can crash the Android plugin with `Reply already submitted`. Successful probes can be dropped after settings/engine changes; failed probes are not cached.

Diagnostic helpers can open Google TTS store/settings surfaces on Android. Failure to launch those surfaces is a capability result, not a silent no-op.

## Smart speech and course language context

`smart_speech.dart` resolves target and native speech languages for the active course, including full target locale, distinguishing-letter sets, and fallback behavior when DI is unavailable. Language detection uses course context and heuristics so mixed-language content is spoken in a plausible voice instead of always using the target voice.

Fallback defaults exist so unit tests or incomplete provider graphs do not crash speech resolution. They are not a substitute for correct course-specific language settings in production.

## Accessibility and sensory settings

`AccessibilityProvider` persists app-wide neurodiversity/accessibility settings: text scale, card text scale, reduced motion, high contrast, sensory reduction, and focus mode. Keys live in local state and setters persist then notify. Live slider previews update memory immediately but persist only at drag end.

Sensory reduction is a single quiet-feedback signal consumed by audio/haptic controllers independent of the individual sound/haptic toggles. High contrast selects alternate themes; reduced motion influences root MediaQuery animation/navigation behavior. Restore reload re-reads preferences so the running UI matches restored state without restart.

## Reminders, sound, and haptics

`local_reminder_service.dart` owns local notification/reminder scheduling behavior. Sound and haptics are user settings, but sensory reduction can suppress non-essential feedback even when those settings are enabled. Platform notification permission or capability failure must degrade without blocking learning.

## Maintenance rules

1. Keep playback inside `AudioController`/backend abstractions; do not create hidden per-widget players.
2. Stop TTS/speech playback on lifecycle backgrounding and before deleting media.
3. Treat recognition opt-in and platform support as separate gates.
4. Treat empty platform capability lists as unknown unless the API contract says otherwise.
5. Serialize engine configuration calls that race platform plugins.
6. Do not claim a voice exists because an engine initializes; require honest backend/language evidence.
7. Preserve sensory-reduction semantics even when individual sound/haptic toggles are enabled.
