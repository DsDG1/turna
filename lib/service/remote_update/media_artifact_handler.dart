import 'dart:convert';
import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/service/remote_backup/archive_io.dart';
import 'package:turna/service/remote_update/archive_extract.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
import 'package:turna/service/remote_update/media_store.dart';
import 'package:turna/service/remote_update/update_store.dart';

/// Stages and installs content-addressed media packages.
///
/// A package is a ZIP of media files at logical paths with an optional
/// `index.json` (`turna-media-index/1`) describing expected sha256/ext/mime.
class MediaArtifactHandler implements UpdateArtifactHandler {
  MediaArtifactHandler({required UpdateStore store}) : _store = store;

  static const String _stagedIndexFileName = 'media_index.json';
  static const String _packageIndexFileName = 'index.json';

  final UpdateStore _store;

  @override
  Set<ReleaseArtifactKind> get kinds => const {ReleaseArtifactKind.media};

  @override
  Future<void> stage(File package, Directory directory) async {
    const extractor = SafeArchiveExtractor(
      label: '媒体包',
      allowedExtensions: {'.json', ...kMediaAllowedExtensions},
      maxUncompressedBytes: kMaxMediaArtifactUncompressedBytes,
    );
    try {
      await extractor.extractZip(package, directory);
    } on UpdateArchiveException catch (error) {
      throw UpdateArtifactException(error.message, cause: error.cause);
    }
    try {
      final index = await _resolvePackageIndex(directory);
      await File(p.join(directory.path, _stagedIndexFileName))
          .writeAsString(jsonEncode(index.toJson()), flush: true);
    } on MediaIndexException catch (error) {
      throw UpdateArtifactException(
        '媒体包校验失败: ${error.message}',
        cause: error.cause,
      );
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('媒体包处理失败', cause: error);
    }
  }

  @override
  Future<void> validate(StagedArtifact staged) async {
    _mediaId(staged.artifact);
    await _validateStagedDirectory(staged.directory);
  }

  @override
  Future<Map<String, dynamic>> prepareUndo(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
  }) async {
    return <String, dynamic>{'id': _mediaId(staged.artifact)};
  }

  @override
  Future<void> apply(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
    required Map<String, dynamic> undo,
  }) async {
    final id = _mediaId(staged.artifact);
    final index = await _validateStagedDirectory(staged.directory);
    final mediaStore = MediaStore(updateStore: _store);
    try {
      await mediaStore.ensureLayout();
      var cacheBytes = await mediaStore.cacheSizeBytes();
      final orderedPaths = index.files.keys.toList()..sort();
      for (final logicalPath in orderedPaths) {
        final entry = index.files[logicalPath]!;
        final source = _stagedFile(staged.directory, logicalPath);
        final target = await mediaStore.blobFile(entry.sha256, entry.ext);
        var existingLength = 0;
        if (await target.exists()) {
          existingLength = await target.length();
          if (existingLength == entry.size) continue;
        }
        final projected = cacheBytes - existingLength + entry.size;
        if (projected > kMaxMediaCacheBytes) {
          throw const UpdateArtifactException('媒体缓存超出上限');
        }
        final temp = File('${target.path}.tmp');
        await source.copy(temp.path);
        if (await target.exists()) {
          await target.delete();
        }
        await temp.rename(target.path);
        cacheBytes = projected;
      }
      final mediaDir = Directory(
        p.join(generationDirectory.path, 'media'),
      );
      await mediaDir.create(recursive: true);
      final target = File(p.join(mediaDir.path, '$id.json'));
      final temp = File('${target.path}.tmp');
      await temp.writeAsString(jsonEncode(index.toJson()), flush: true);
      if (await target.exists()) await target.delete();
      await temp.rename(target.path);
      MediaResolver.invalidate();
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('媒体安装失败', cause: error);
    } on MediaIndexException catch (error) {
      throw UpdateArtifactException(
        '媒体包校验失败: ${error.message}',
        cause: error.cause,
      );
    }
  }

  @override
  Future<void> rollback(Map<String, dynamic> undo) async {
    MediaResolver.invalidate();
  }

  @override
  Future<void> commit(Map<String, dynamic> undo) async {}

  Future<MediaIndex> _resolvePackageIndex(Directory directory) async {
    final files = await _listStagedFiles(directory);
    if (files.containsKey(_stagedIndexFileName)) {
      throw const MediaIndexException('媒体包包含保留文件名');
    }
    if (files.length > kMaxMediaFilesPerArtifact + 1) {
      throw const MediaIndexException('媒体包文件数量超出限制');
    }
    final packageIndexFile = files[_packageIndexFileName];
    if (packageIndexFile == null) {
      if (files.isEmpty) {
        throw const MediaIndexException('媒体包不包含任何文件');
      }
      if (files.length > kMaxMediaFilesPerArtifact) {
        throw const MediaIndexException('媒体包文件数量超出限制');
      }
      final resolved = <String, MediaFileEntry>{};
      for (final path in files.keys.toList()..sort()) {
        final normalized = normalizeLogicalMediaPath(path);
        if (normalized == null || normalized != path) {
          throw const MediaIndexException('媒体逻辑路径无效');
        }
        final ext = _pathExtension(normalized);
        if (!isAllowedMediaExtension(ext)) {
          throw MediaIndexException('不支持的媒体扩展名: $path');
        }
        final file = files[path]!;
        final size = await file.length();
        if (size > kMaxMediaFileBytes) {
          throw MediaIndexException('媒体文件超出大小限制: $path');
        }
        final sha = await archiveFileSha256OffMainThread(file.path);
        await _verifyMagic(file, ext);
        resolved[normalized] = MediaFileEntry(
          sha256: sha,
          ext: ext,
          size: size,
          mime: mediaMimeForExtension(ext),
        );
      }
      return MediaIndex(
        files: Map<String, MediaFileEntry>.unmodifiable(resolved),
      );
    }
    final parsed = parseMediaIndexBytes(await packageIndexFile.readAsBytes());
    if (parsed.files.length > kMaxMediaFilesPerArtifact) {
      throw const MediaIndexException('媒体包文件数量超出限制');
    }
    final resolved = <String, MediaFileEntry>{};
    for (final entry in parsed.files.entries) {
      final path = entry.key;
      final file = files[path];
      if (file == null) {
        throw MediaIndexException('媒体包缺少文件: $path');
      }
      resolved[path] = await _verifyEntryFile(file, path, entry.value);
    }
    final unreferenced = files.keys.where(
      (path) => path != _packageIndexFileName && !resolved.containsKey(path),
    );
    if (unreferenced.isNotEmpty) {
      throw MediaIndexException('媒体包包含未索引文件: ${unreferenced.first}');
    }
    return MediaIndex(
        files: Map<String, MediaFileEntry>.unmodifiable(resolved));
  }

  Future<MediaIndex> _validateStagedDirectory(Directory directory) async {
    final indexFile = File(p.join(directory.path, _stagedIndexFileName));
    if (!await indexFile.exists()) {
      throw const UpdateArtifactException('媒体索引缺失');
    }
    final MediaIndex parsed;
    try {
      parsed = parseMediaIndexBytes(await indexFile.readAsBytes());
    } on MediaIndexException catch (error) {
      throw UpdateArtifactException(
        '媒体索引校验失败: ${error.message}',
        cause: error.cause,
      );
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('媒体索引缺失', cause: error);
    }
    if (parsed.files.length > kMaxMediaFilesPerArtifact) {
      throw const UpdateArtifactException('媒体包文件数量超出限制');
    }
    try {
      final resolved = <String, MediaFileEntry>{};
      for (final entry in parsed.files.entries) {
        if (entry.value.size < 0) {
          throw const UpdateArtifactException('媒体条目缺少大小');
        }
        final file = _stagedFile(directory, entry.key);
        if (!await file.exists()) {
          throw UpdateArtifactException('媒体文件缺失: ${entry.key}');
        }
        resolved[entry.key] = await _verifyEntryFile(
          file,
          entry.key,
          entry.value,
        );
      }
      return MediaIndex(
        files: Map<String, MediaFileEntry>.unmodifiable(resolved),
      );
    } on MediaIndexException catch (error) {
      throw UpdateArtifactException(
        '媒体包校验失败: ${error.message}',
        cause: error.cause,
      );
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('媒体文件读取失败', cause: error);
    }
  }

  Future<MediaFileEntry> _verifyEntryFile(
    File file,
    String path,
    MediaFileEntry expected,
  ) async {
    final size = await file.length();
    if (size > kMaxMediaFileBytes) {
      throw MediaIndexException('媒体文件超出大小限制: $path');
    }
    if (expected.size >= 0 && expected.size != size) {
      throw MediaIndexException('媒体文件大小不一致: $path');
    }
    final sha = await archiveFileSha256OffMainThread(file.path);
    if (sha != expected.sha256) {
      throw MediaIndexException('媒体文件哈希不一致: $path');
    }
    await _verifyMagic(file, expected.ext);
    return MediaFileEntry(
      sha256: sha,
      ext: expected.ext,
      size: size,
      mime: expected.mime,
    );
  }

  Future<void> _verifyMagic(File file, String ext) async {
    final handle = await file.open();
    try {
      final bytes = await handle.read(8192);
      if (!matchesMediaMagic(ext, bytes)) {
        throw MediaIndexException('媒体文件格式与扩展名不一致: ${p.basename(file.path)}');
      }
    } finally {
      await handle.close();
    }
  }

  Future<Map<String, File>> _listStagedFiles(Directory directory) async {
    final files = <String, File>{};
    if (!await directory.exists()) return files;
    await for (final entity in directory.list(
      recursive: true,
      followLinks: false,
    )) {
      if (entity is! File) continue;
      final relative =
          p.relative(entity.path, from: directory.path).replaceAll('\\', '/');
      files[relative] = entity;
    }
    return files;
  }

  File _stagedFile(Directory directory, String logicalPath) {
    final normalized = normalizeLogicalMediaPath(logicalPath);
    if (normalized == null || normalized != logicalPath) {
      throw MediaIndexException('媒体逻辑路径无效: $logicalPath');
    }
    final file = File(p.joinAll([directory.path, ...normalized.split('/')]));
    if (!p.isWithin(directory.path, file.path)) {
      throw MediaIndexException('媒体路径越界: $logicalPath');
    }
    return file;
  }

  static String _pathExtension(String path) {
    final slash = path.lastIndexOf('/');
    final name = slash < 0 ? path : path.substring(slash + 1);
    final dot = name.lastIndexOf('.');
    if (dot <= 0 || dot == name.length - 1) return '';
    return name.substring(dot).toLowerCase();
  }

  static String _mediaId(ReleaseArtifact artifact) {
    if (!RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$').hasMatch(artifact.id)) {
      throw const UpdateArtifactException('媒体包 id 无效');
    }
    return artifact.id;
  }
}
