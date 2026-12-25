import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/service/content_ota/course_ota_service.dart';
import 'package:turna/views/settings/components/settings_course_restore_tile.dart';
import 'package:turna/views/settings/components/settings_course_update_tile.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  tearDown(() {
    CourseOtaService.debugIsLegacyOtaEnabledOverride = null;
  });

  test(
      'updateFromUrl is blocked when legacy OTA disabled but restore clear '
      'remains available', () async {
    final sandbox = await Directory.systemTemp.createTemp('legacy-ota-gate-');
    addTearDown(() async {
      if (await sandbox.exists()) await sandbox.delete(recursive: true);
    });
    final root = Directory(p.join(sandbox.path, 'content_updates'));
    final installed = Directory(p.join(root.path, 'tr'))
      ..createSync(recursive: true);
    File(p.join(installed.path, 'index.json')).writeAsStringSync('{}');

    final service = CourseOtaService(
      legacyOtaEnabled: false,
      allowInsecureHttp: true,
      updatesDirectory: () async => root,
    );
    addTearDown(service.close);

    expect(
      () => service.updateFromUrl('http://127.0.0.1:9/feed.json'),
      throwsA(
        isA<CourseOtaException>().having(
          (e) => e.message,
          'message',
          contains('禁用'),
        ),
      ),
    );
    // Restore path is never gated.
    expect(await service.clearInstalledContent('tr'), isTrue);
    expect(await installed.exists(), isFalse);

    // Static gate via debug override (simulating a release build).
    CourseOtaService.debugIsLegacyOtaEnabledOverride = false;
    final service2 = CourseOtaService(
      allowInsecureHttp: true,
      updatesDirectory: () async => root,
    );
    addTearDown(service2.close);
    expect(CourseOtaService.isLegacyOtaEnabled, isFalse);
    expect(
      () => service2.updateFromUrl('http://127.0.0.1:9/feed.json'),
      throwsA(isA<CourseOtaException>()),
    );
  });

  test('debug default enables legacy OTA flag', () {
    // flutter test runs with kDebugMode == true.
    expect(CourseOtaService.isLegacyOtaEnabled, isTrue);
  });

  testWidgets(
      'SettingsCourseUpdateTile hides itself when legacy OTA disabled '
      'while restore tile stays visible', (tester) async {
    CourseOtaService.debugIsLegacyOtaEnabledOverride = false;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Column(
            children: [
              SettingsCourseUpdateTile(
                updateFromUrl: (
                  url, {
                  required languageCode,
                  onPhase,
                  onProgress,
                }) =>
                    throw StateError('must not be called'),
              ),
              SettingsCourseRestoreTile(
                clearInstalled: (_) async => false,
                refreshContent: (_) async => true,
                acknowledgeContentVersion: () async {},
                languageCode: 'tr',
              ),
            ],
          ),
        ),
      ),
    );

    expect(find.text(AppStrings.settingsCourseUpdateTitle), findsNothing);
    expect(find.text(AppStrings.settingsCourseRestoreTitle), findsOneWidget);

    CourseOtaService.debugIsLegacyOtaEnabledOverride = true;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SettingsCourseUpdateTile(
            updateFromUrl: (
              url, {
              required languageCode,
              onPhase,
              onProgress,
            }) =>
                throw StateError('must not be called'),
          ),
        ),
      ),
    );
    await tester.pump();
    expect(find.text(AppStrings.settingsCourseUpdateTitle), findsOneWidget);
  });
}
