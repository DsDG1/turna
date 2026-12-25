import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/courses/course_content_source.dart';
import 'package:turna/domain/course/language_codes.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/service/remote_update/archive_extract.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/atomic_directory_install.dart';
import 'package:turna/service/remote_update/update_store.dart';

/// Installs a course artifact into the existing `content_updates/<language>/`
/// location that [CourseContentSource] reads.
class CourseArtifactHandler implements UpdateArtifactHandler {
  CourseArtifactHandler({
    required UpdateStore store,
    AtomicDirectoryInstaller? installer,
    Future<CourseContentVersion?> Function(String languageCode)? bundledVersion,
  })  : _store = store,
        _installer = installer ?? AtomicDirectoryInstaller(),
        _bundledVersion =
            bundledVersion ?? CourseContentSource.instance.bundledVersionFor;

  final UpdateStore _store;
  final AtomicDirectoryInstaller _installer;
  final Future<CourseContentVersion?> Function(String languageCode)
      _bundledVersion;

  @override
  Set<ReleaseArtifactKind> get kinds => const {ReleaseArtifactKind.course};

  @override
  Future<void> stage(File package, Directory directory) async {
    const extractor = SafeArchiveExtractor(
      label: '课程包',
      allowedExtensions: {'.json'},
      maxUncompressedBytes: 200 * 1024 * 1024,
    );
    try {
      await extractor.extractZip(package, directory);
    } on UpdateArchiveException catch (error) {
      throw UpdateArtifactException(error.message, cause: error.cause);
    }
  }

  @override
  Future<void> validate(StagedArtifact staged) async {
    final language = _languageFor(staged.artifact);
    try {
      final downloaded = await CourseContentSource.validateDownloadedDirectory(
        staged.directory,
        language,
      );
      if (staged.artifact.version != downloaded.index) {
        throw UpdateArtifactException(
          '课程外层版本 ${staged.artifact.version} 与包内版本 ${downloaded.index} 不一致',
        );
      }
      final bundledAssetVersion = await _bundledVersion(language);
      if (bundledAssetVersion == null) {
        throw UpdateArtifactException('无法读取 $language 内置课程版本');
      }
      if (CourseContentSource.compareVersions(
            downloaded,
            bundledAssetVersion,
          ) <=
          0) {
        throw const UpdateArtifactException('课程包版本不高于内置课程版本');
      }
    } on UpdateArtifactException {
      rethrow;
    } on FormatException catch (error) {
      throw UpdateArtifactException('课程包内容校验失败', cause: error);
    }
  }

  @override
  Future<Map<String, dynamic>> prepareUndo(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
  }) async {
    final language = _languageFor(staged.artifact);
    final target = Directory(
      p.join(_store.contentUpdatesRoot.path, language),
    );
    final backup = Directory(
      p.join(_store.transactionBackupDirectory(transactionId).path, language),
    );
    return <String, dynamic>{
      'language': language,
      'hadPrevious': await target.exists(),
      'backup': p.relative(backup.path, from: _store.root.path),
    };
  }

  @override
  Future<void> apply(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
    required Map<String, dynamic> undo,
  }) async {
    final language = _languageFor(staged.artifact);
    final target = Directory(
      p.join(_store.contentUpdatesRoot.path, language),
    );
    final backupRelative = undo['backup'];
    if (backupRelative is! String) {
      throw const UpdateArtifactException('课程安装信息无效');
    }
    final backup = Directory(p.join(_store.root.path, backupRelative));
    try {
      await backup.parent.create(recursive: true);
      await _installer.install(
        content: staged.directory,
        target: target,
        backup: backup,
        backupPendingMessage: '存在未恢复的课程备份，请先重试更新',
        switchFailedMessage: '课程目录切换失败，旧版本已保留',
        retainBackup: true,
      );
    } on AtomicDirectoryException catch (error) {
      throw UpdateArtifactException(error.message, cause: error.cause);
    }
    CourseContentSource.instance.invalidate(language);
  }

  @override
  Future<void> rollback(Map<String, dynamic> undo) async {
    final language = undo['language'];
    final hadPrevious = undo['hadPrevious'];
    final backupRelative = undo['backup'];
    if (language is! String ||
        hadPrevious is! bool ||
        backupRelative is! String ||
        !RegExp(r'^[a-zA-Z0-9_-]+$').hasMatch(language)) {
      throw const UpdateArtifactException('课程回滚信息无效');
    }
    final target = Directory(
      p.join(_store.contentUpdatesRoot.path, language),
    );
    final backup = Directory(p.join(_store.root.path, backupRelative));
    if (hadPrevious) {
      if (await backup.exists()) {
        if (await target.exists()) {
          await target.delete(recursive: true);
        }
        await backup.rename(target.path);
      }
    } else if (await target.exists()) {
      await target.delete(recursive: true);
    }
    CourseContentSource.instance.invalidate(language);
  }

  @override
  Future<void> commit(Map<String, dynamic> undo) async {
    final backupRelative = undo['backup'];
    if (backupRelative is! String) return;
    final backup = Directory(p.join(_store.root.path, backupRelative));
    await _store.deleteDirectoryQuietly(backup);
  }

  static String _languageFor(ReleaseArtifact artifact) {
    final language = LanguageCodes.canonicalize(artifact.id);
    if (!RegExp(r'^[a-zA-Z0-9_-]+$').hasMatch(language)) {
      throw const UpdateArtifactException('课程语言代码无效');
    }
    return language;
  }
}
