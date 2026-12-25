import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/service/remote_backup/archive_io.dart';

void main() {
  late Directory tempRoot;
  late Directory stagingDir;
  late File canaryFile;
  late String canaryDigest;

  setUp(() {
    tempRoot = Directory.systemTemp.createTempSync('turna_archive_io_test_');
    stagingDir = Directory(p.join(tempRoot.path, 'staging'))..createSync();
    canaryFile = File(p.join(tempRoot.path, 'turna_canary.txt'))
      ..writeAsStringSync('outside-staging-secret');
    canaryDigest = archiveFileSha256(canaryFile.path);
  });

  tearDown(() {
    if (tempRoot.existsSync()) {
      tempRoot.deleteSync(recursive: true);
    }
  });

  String writeSums(List<String> lines) {
    final sumsPath = p.join(stagingDir.path, 'SHA256SUMS');
    File(sumsPath).writeAsStringSync('${lines.join('\n')}\n');
    return sumsPath;
  }

  group('verifySha256SumsFile', () {
    test('accepts valid flat entries inside baseDir', () {
      final meta = File(p.join(stagingDir.path, 'meta.json'))
        ..writeAsStringSync('{"v":1}');
      final prefs = File(p.join(stagingDir.path, 'prefs.json'))
        ..writeAsStringSync('{}');
      final sumsPath = writeSums([
        '${archiveFileSha256(meta.path)}  meta.json',
        '${archiveFileSha256(prefs.path)}  prefs.json',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        returnsNormally,
      );
    });

    test('accepts valid entries when baseDir is accessed via symlinked parent',
        () {
      final file = File(p.join(stagingDir.path, 'meta.json'))
        ..writeAsStringSync('{"ok":true}');
      writeSums([
        '${archiveFileSha256(file.path)}  meta.json',
      ]);

      final symlinkedRoot = Link(p.join(tempRoot.path, 'staging_alias'))
        ..createSync(stagingDir.path);
      final aliasedSumsPath = p.join(symlinkedRoot.path, 'SHA256SUMS');

      expect(
        () => verifySha256SumsFile(aliasedSumsPath, symlinkedRoot.path),
        returnsNormally,
      );
    });

    test('throws FormatException on digest mismatch', () {
      File(p.join(stagingDir.path, 'meta.json'))
          .writeAsStringSync('tampered-content');
      final sumsPath = writeSums([
        '${'0' * 64}  meta.json',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('throws FormatException when target file is missing', () {
      final sumsPath = writeSums([
        '$canaryDigest  missing.json',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects relative path traversal to canary outside stagingDir', () {
      final sumsPath = writeSums([
        '$canaryDigest  ../turna_canary.txt',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects nested relative path traversal segments', () {
      Directory(p.join(stagingDir.path, 'sub')).createSync();
      final sumsPath = writeSums([
        '$canaryDigest  sub/../../turna_canary.txt',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects absolute path to canary outside stagingDir', () {
      final sumsPath = writeSums([
        '$canaryDigest  ${canaryFile.path}',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects dot segments', () {
      final file = File(p.join(stagingDir.path, 'meta.json'))
        ..writeAsStringSync('{"v":1}');
      final digest = archiveFileSha256(file.path);

      for (final entry in ['.', './meta.json']) {
        final sumsPath = writeSums(['$digest  $entry']);
        expect(
          () => verifySha256SumsFile(sumsPath, stagingDir.path),
          throwsA(isA<FormatException>()),
          reason: 'entry "$entry" must be rejected',
        );
      }
    });

    test('rejects backslash paths', () {
      for (final entry in [
        r'..\turna_canary.txt',
        r'sub\meta.json',
        r'\etc\passwd',
      ]) {
        final sumsPath = writeSums(['$canaryDigest  $entry']);
        expect(
          () => verifySha256SumsFile(sumsPath, stagingDir.path),
          throwsA(isA<FormatException>()),
          reason: 'entry "$entry" must be rejected',
        );
      }
    });

    test('rejects NUL bytes in entry names', () {
      final sumsPath = writeSums([
        '$canaryDigest  meta.json\x00.txt',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects symlink pointing outside stagingDir', () {
      Link(p.join(stagingDir.path, 'escape.txt')).createSync(canaryFile.path);
      final sumsPath = writeSums([
        '$canaryDigest  escape.txt',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects symlink even when pointing to a file inside stagingDir', () {
      final realFile = File(p.join(stagingDir.path, 'meta.json'))
        ..writeAsStringSync('{"v":1}');
      final digest = archiveFileSha256(realFile.path);
      Link(p.join(stagingDir.path, 'meta_link.json')).createSync(realFile.path);
      final sumsPath = writeSums([
        '$digest  meta_link.json',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects regular file reached through a symlinked subdirectory', () {
      Link(p.join(stagingDir.path, 'sub')).createSync(tempRoot.path);
      final sumsPath = writeSums([
        '$canaryDigest  sub/turna_canary.txt',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects directory entry listed in SHA256SUMS', () {
      Directory(p.join(stagingDir.path, 'subdir')).createSync();
      final sumsPath = writeSums([
        '$canaryDigest  subdir',
      ]);

      expect(
        () => verifySha256SumsFile(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });

    test('verifySha256SumsFileOffMainThread rejects traversal as well',
        () async {
      final sumsPath = writeSums([
        '$canaryDigest  ../turna_canary.txt',
      ]);

      await expectLater(
        verifySha256SumsFileOffMainThread(sumsPath, stagingDir.path),
        throwsA(isA<FormatException>()),
      );
    });
  });
}
