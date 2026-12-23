import 'dart:convert';
import 'dart:io';

import 'package:drift/native.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/application/language_registry.dart';
import 'package:turna/courses/course_loader.dart';
import 'package:turna/data/course_database.dart';
import 'package:turna/data/course_database_seeder.dart';
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
import 'package:turna/service/remote_update/update_store.dart';

import '../../helpers/in_memory_course_db.dart';

Future<Map<String, List<int>>> _readCourseFiles() async {
  final root = Directory('assets/courses/nouveau-turkish');
  final files = <String, List<int>>{};
  await for (final entity in root.list(recursive: true)) {
    if (entity is! File) continue;
    final relative =
        p.relative(entity.path, from: root.path).replaceAll('\\', '/');
    files[relative] = await entity.readAsBytes();
  }
  return files;
}

Map<String, dynamic> _setFirstMedia(
  Map<String, List<int>> files,
  String fileName,
  String listKey,
  String mediaRef,
) {
  final decoded =
      jsonDecode(utf8.decode(files[fileName]!)) as Map<String, dynamic>;
  final list = decoded[listKey] as List<dynamic>;
  final first = list.first as Map<String, dynamic>;
  first['audioAsset'] = mediaRef;
  return decoded;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  ensureSqliteLibForTestHost();

  late Directory sandbox;
  late UpdateStore store;
  late Map<String, List<int>> files;
  late String baseDir;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('media-seed-test-');
    store = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    files = await _readCourseFiles();

    final vocab =
        _setFirstMedia(files, 'vocab.json', 'words', 'media/audio/hello.mp3');
    files['vocab.json'] = utf8.encode(jsonEncode(vocab));
    final expressions = _setFirstMedia(
      files,
      'expressions.json',
      'expressions',
      'media/audio/hello.mp3',
    );
    files['expressions.json'] = utf8.encode(jsonEncode(expressions));

    const sha =
        '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef';
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1);
    final mediaDir = Directory(
      p.join(store.generationDirectory(ref).path, 'media'),
    );
    await mediaDir.create(recursive: true);
    await File(p.join(mediaDir.path, 'sample.json')).writeAsString(
      jsonEncode(
        MediaIndex(
          files: {
            'audio/hello.mp3': const MediaFileEntry(
              sha256: sha,
              ext: '.mp3',
              size: 6,
              mime: 'audio/mpeg',
            ),
          },
        ).toJson(),
      ),
      flush: true,
    );
    await store.saveState(const UpdateState(active: ref));
    MediaResolver.configure(store);
    baseDir = CourseLoader.baseDirFor('tr');
  });

  tearDown(() async {
    MediaResolver.configure(null);
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  test('seeding rewrites media refs through active media index and restore',
      () async {
    await LanguageRegistry.instance.load();
    final db = CourseDatabase(NativeDatabase.memory());
    addTearDown(db.close);
    final seeder = DatabaseSeeder(
      db,
      source: (key) async {
        final prefix = '$baseDir/';
        final relative =
            key.startsWith(prefix) ? key.substring(prefix.length) : key;
        final bytes = files[relative];
        return bytes == null ? null : utf8.decode(bytes);
      },
    );

    expect(await seeder.seedLanguageFromSource('tr', force: true), isTrue);
    const expectedRef =
        'turna-media://0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.mp3';
    final word = await (db.select(db.vocabulary)
          ..where((t) => t.id.equals('nt-w-turkce')))
        .getSingle();
    expect(word.audioAsset, expectedRef);
    final expression = await (db.select(db.expressions)
          ..where((t) => t.id.equals('nt-e-buyurun')))
        .getSingle();
    expect(expression.audioAsset, expectedRef);

    // Simulate rollback/uninstall: active generation no longer references the
    // logical path, so reseeding falls back to the bundled asset path.
    await store.saveState(const UpdateState());
    await seeder.seedLanguageFromSource('tr', force: true);
    final restoredWord = await (db.select(db.vocabulary)
          ..where((t) => t.id.equals('nt-w-turkce')))
        .getSingle();
    expect(
      restoredWord.audioAsset,
      '$baseDir/media/audio/hello.mp3',
    );
  });
}
