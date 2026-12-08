---
type: concept
title: Cross-Platform Shells and OHOS Adaptation
description: How Turna shares one Flutter codebase across Android, iOS, and OpenHarmony while isolating platform shells, dependency forks, native packaging, signing, and degradation behavior.
tags: [android, ios, ohos, platform, flutter-fork, native]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-ab959a8307f8316db3545315
    resource: repo://.github/workflows/flutter_ci.yml
  - id: openwiki-source-b2ef71a90aaa902781908dca
    resource: repo://.github/workflows/official_anki.yml
  - id: openwiki-source-adc49897063a7fd250ad864f
    resource: repo://.github/workflows/ohos_ci.yml
  - id: openwiki-source-c2285fe9fbba68070682bc2f
    resource: repo://android/app/build.gradle
  - id: openwiki-source-888cf1bcd197bdc5abfd77ab
    resource: repo://ios/Runner.xcodeproj/project.pbxproj
  - id: openwiki-source-58c17b41ba17b873f5eca950
    resource: repo://lib/application/anki_official/render/official_anki_reviewer_channel.dart
  - id: openwiki-source-b0d1e7748557b909f0ddef5c
    resource: repo://lib/application/anki_official/render/official_anki_reviewer_protocol.dart
  - id: openwiki-source-82d33b616e28c73d554c42b6
    resource: repo://lib/application/settings_provider.dart
  - id: openwiki-source-95930ad88c60f4e7d69c85b6
    resource: repo://lib/domain/course/interaction.dart
  - id: openwiki-source-04e4b53c51ee6297b71f2e36
    resource: repo://lib/service/locator.dart
  - id: openwiki-source-012f2c78e3b1446dfc35803f
    resource: repo://Makefile
  - id: openwiki-source-36ce3e9fbee18332c200d72b
    resource: repo://native/turna_anki_core/README.md
  - id: openwiki-source-c5d582a656d59f91d72a01b6
    resource: repo://ohos/build-profile.json5
  - id: openwiki-source-11da140c0a1d94e66d5a84d0
    resource: repo://ohos/SIGNING.local.md
  - id: openwiki-source-429b743e157b356f0cca4982
    resource: repo://pubspec.yaml
  - id: openwiki-source-a1726a2ae20d4a921428d596
    resource: repo://third_party/flutter/flutter_secure_storage/README.md
  - id: openwiki-source-fe35933d2b83065b1dc24700
    resource: repo://tool/build_ohos.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Cross-Platform Shells and OHOS Adaptation

Turna shares most product code across Android, iOS, and OpenHarmony/HarmonyOS, but platform parity is not assumed. Each platform has its own shell, plugin behavior, native-library packaging, build pipeline, and capability failures. OHOS in particular is not “just another Flutter target” in this tree.

## Shared application, distinct shells

`lib/` contains shared product logic. `android/`, `ios/`, and `ohos/` contain host shells and platform integration. Dart code should use explicit capability gates or platform adapters rather than scattering `Platform.isX` assumptions through feature logic.

Android uses the normal Flutter/Android Gradle host plus native library packaging. iOS uses the Xcode host and links Official Anki through a generated `TurnaAnki.xcframework` that is intentionally not committed. OHOS uses a HarmonyOS entry ability, ArkTS/native integration, hvigor configuration, bundled native libraries, and its own signing/build pipeline.

## Why the OHOS fork exists

The OHOS target depends on forked or overridden Flutter framework/plugin packages under `third_party/flutter` plus dependency overrides in `pubspec.yaml`. These are load-bearing compatibility layers, not convenience copies.

Removing those overrides can break:

- Flutter framework/engine compatibility with the OHOS embedder;
- plugin platform-channel implementations;
- secure storage, file access, audio, sharing, or other device services;
- build-time package resolution and hvigor integration;
- native reviewer ability behavior that depends on exact channel semantics.

Because overrides pin a forked stack, ordinary upstream Flutter/plugin upgrade advice does not apply blindly. Updates must be deliberate and tested on device or in the OHOS CI/build path.

## OHOS build ownership

`make build-ohos` delegates to `tool/build_ohos.py`, which owns the ordering-sensitive build sequence. `.github/workflows/ohos_ci.yml` and `tool/ohos_ci_prepare.py` handle CI preparation. Do not replace this with ad hoc `flutter build` or hvigor commands: codegen SDK selection, fork resolution, native library presence, icon sync, signing configuration, and packaging order are coupled.

`tool/sync_ohos_icons.py` keeps launcher/icon assets synchronized into the OHOS shell. `ohos/SIGNING.local.md` documents local signing setup abstractly; real certificates, passwords, keys, and device-specific secrets must never be committed or printed.

## Native library packaging

Official Anki native artifacts are platform-specific. Android consumes shared libraries through the Android shell; iOS consumes a generated static xcframework; OHOS packages libraries under the entry shell for target architectures. SQLite is also platform-sensitive: non-web builds use sqlite3 FFI, and OHOS loads the hap-bundled `libsqlite3.so` shared with Official Anki rather than the retired ArkData RDB bridge.

A missing native library is a capability failure. Official sources must not silently degrade into a fake legacy mode after their data lives in the official Collection.

## Platform-channel and reviewer differences

The OHOS formal reviewer uses a native reviewer ability plus a mirrored Dart/ArkTS method-channel protocol. Android-style embedding cannot be assumed because synchronous origin-server interception, WebView lifecycle, and frame behavior differ. This is why media are pushed ahead of presentation and present acknowledgements are part of the protocol.

Other platform channels—TTS, speech recognition, file selection, secure storage, audio playback, sharing, haptics—must be capability-gated. The absence of a plugin or permission should produce a deliberate degraded feature state, not a crash or silent data loss.

## Platform degradation rules

- Read-aloud recognition degrades to listen-only when recognition is unavailable.
- Auto-read and microphone features are opt-in and independently gated.
- OHOS missing native reviewer/channel support is an explicit capability error for official review.
- iOS build scripts must generate or validate the xcframework before app compilation.
- Android/iOS system UI/orientation behavior is centralized in the app shell rather than reimplemented per page.

## CI separation

Flutter CI, Android distribution, OHOS CI, official Anki native CI, and GUI release are separate workflows because a pass in one does not prove another platform works. OHOS CI is especially important for dependency resolution and packaging, but device behavior can still differ around WebView/audio/channel timing.

## Maintenance rules

1. Do not remove OHOS dependency overrides without testing the full `make build-ohos` path.
2. Keep platform shell changes out of shared feature logic unless an explicit adapter/capability interface owns them.
3. Never commit signing secrets or local certificates.
4. Treat missing native libraries/plugins as capability states with user-visible or diagnostic evidence.
5. Update Android, iOS, and OHOS packaging together when the Official Anki native contract changes.
