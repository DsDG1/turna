import 'dart:convert';
import 'dart:io';

import 'package:drift/native.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/course_provider.dart';
import 'package:turna/courses/course_content_source.dart';
import 'package:turna/courses/course_loader.dart';
import 'package:turna/courses/languages/language_content_store.dart';
import 'package:turna/data/course_database.dart';
import 'package:turna/data/course_database_seeder.dart';
import 'package:turna/data/course_db_backup.dart';
import 'package:turna/routing/course_ready_guard.dart';
import 'package:turna/routing/routing.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/views/splash/splash_page.dart';

import '../helpers/in_memory_course_db.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  ensureSqliteLibForTestHost();

  group('Startup fast-boot', () {
    tearDown(() {
      CourseLoader.clearDatabaseOverride();
      LanguageContentStore.resetForTest();
    });

    test('tryFastLoadFromDb returns false on empty DB (fresh install)',
        () async {
      final db = CourseDatabase(NativeDatabase.memory());
      addTearDown(db.close);
      CourseLoader.overrideDatabase(() => db);

      SharedPreferences.setMockInitialValues({});
      final sp = await StreamingSharedPreferences.instance;
      final provider = CourseProvider(AppPrefs(sp));

      final fastLoaded = await provider.tryFastLoadFromDb();

      expect(fastLoaded, isFalse);
      expect(provider.isLoaded, isFalse);
      expect(provider.sections, isEmpty);
    });

    test(
        'tryFastLoadFromDb loads shells + Section 1 L1 tree immediately on '
        'already-seeded DB without loading LanguageContentStore', () async {
      final db = await seedInMemoryCourseDb();
      addTearDown(db.close);
      LanguageContentStore.resetForTest();

      SharedPreferences.setMockInitialValues({});
      final sp = await StreamingSharedPreferences.instance;
      final provider = CourseProvider(AppPrefs(sp));

      final fastLoaded = await provider.tryFastLoadFromDb();

      expect(fastLoaded, isTrue);
      expect(provider.isLoaded, isTrue);
      expect(provider.sections, isNotEmpty);
      final firstId = provider.currentSectionId!;
      expect(provider.sectionLoadState(firstId), SectionLoadState.loaded);
      expect(provider.currentSection?.units, isNotEmpty);
      // Vocabulary/grammar/expressions stay deferred to background hydration.
      expect(LanguageContentStore.of('tr').isLoaded, isFalse);

      // Background hydration fills catalog card counts and practice stores.
      await provider.completeBackgroundHydration();
      expect(LanguageContentStore.of('tr').isLoaded, isTrue);
      expect(
        provider.catalogEntries.firstWhere((e) => e.isBuiltin).cardCount,
        greaterThan(0),
      );
    });

    test('AppRouter sets HomeRoute as initial so fast-boot skips SplashPage',
        () {
      final router = AppRouter(CourseReadyGuard(CourseProvider()));
      final homeRoute =
          router.routes.firstWhere((r) => r.name == HomeRoute.name);
      final splashRoute =
          router.routes.firstWhere((r) => r.name == SplashRoute.name);

      expect(homeRoute.initial, isTrue);
      expect(homeRoute.guards, isNotEmpty);
      expect(splashRoute.initial, isFalse);
    });

    testWidgets(
        'AppRouter redirects initial HomeRoute to SplashPage when course is '
        'not loaded (fresh install)', (tester) async {
      final router = AppRouter(CourseReadyGuard(CourseProvider()));
      addTearDown(router.dispose);

      await tester.pumpWidget(
        MaterialApp.router(routerConfig: router.config()),
      );
      await tester.pump();
      await tester.pump();

      expect(router.current.name, SplashRoute.name);
      expect(find.byType(SplashPage), findsOneWidget);
    });

    test(
        'seedIfNeeded short-circuits via peekMetadata without full OTA section '
        'validation when DB already matches downloaded version', () async {
      final tempDir =
          await Directory.systemTemp.createTemp('turna_peek_meta_test_');
      addTearDown(() async {
        if (await tempDir.exists()) {
          await tempDir.delete(recursive: true);
        }
      });

      final trDir = Directory(p.join(tempDir.path, 'tr'));
      await trDir.create(recursive: true);
      // Place a higher-version OTA metadata pair WITHOUT section JSON files.
      // If seedIfNeeded ran full `_validateUpdate`, it would fail reading
      // sections/section1.json and fall back to bundled version (triggering a
      // reseed against the DB that already holds version 999+1).
      await File(p.join(trDir.path, 'index.json')).writeAsString(jsonEncode({
        'language': 'tr',
        'version': 999,
        'sections': [
          {'id': 'nt-s1', 'file': 'sections/section1.json', 'level': 'A1'},
        ],
      }));
      await File(p.join(trDir.path, 'expressions.json'))
          .writeAsString(jsonEncode({'version': 1, 'expressions': []}));

      final db = await seedInMemoryCourseDb();
      addTearDown(db.close);
      await db.customStatement(
        "INSERT OR REPLACE INTO course_meta (key, value) VALUES "
        "('contentVersion:tr', '999+1'), ('contentVersion', '999+1')",
      );

      final source = CourseContentSource(
        updatesDirectory: () async => tempDir,
      );
      final wrote =
          await DatabaseSeeder(db, contentSource: source).seedIfNeeded();

      expect(wrote, isFalse);
    });

    test(
        'backupCourseDbBeforeMigration respects allowNonEmptyWalHeaderFastPath '
        'when header user_version matches current schema', () async {
      final tempDir =
          await Directory.systemTemp.createTemp('turna_wal_fastpath_test_');
      addTearDown(() async {
        if (await tempDir.exists()) {
          await tempDir.delete(recursive: true);
        }
      });

      final dbFile = File(p.join(tempDir.path, 'course.db'));
      final db = CourseDatabase(NativeDatabase(dbFile));
      await db.customSelect('SELECT COUNT(*) AS n FROM sqlite_master').get();
      await db.close();

      // Simulate a non-empty WAL sidecar left by an unclean shutdown.
      final walFile = File('${dbFile.path}-wal');
      await walFile.writeAsBytes(List<int>.filled(64, 0));

      final backup = await backupCourseDbBeforeMigration(
        dbFile,
        allowNonEmptyWalHeaderFastPath: true,
      );
      expect(backup, isNull);
    });
  });
}
