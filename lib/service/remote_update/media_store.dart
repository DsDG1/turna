import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/core/logger.dart';
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/update_store.dart';

class MediaGcResult {
  const MediaGcResult({required this.deletedFiles, required this.deletedBytes});

  final int deletedFiles;
  final int deletedBytes;
}

/// Content-addressed media blobs under `turna_updates/media/<sha256><ext>`.
class MediaStore {
  MediaStore({
    required UpdateStore updateStore,
    DateTime Function()? now,
    this.grace = const Duration(hours: 24),
  })  : _updateStore = updateStore,
        _now = now ?? DateTime.now;

  final UpdateStore _updateStore;
  final DateTime Function() _now;
  final Duration grace;

  static final RegExp _blobNamePattern = RegExp(r'^[0-9a-f]{64}\.[a-z0-9]+$');

  Directory get root => _updateStore.mediaRoot;

  Future<void> ensureLayout() async {
    await root.create(recursive: true);
  }

  Future<File> blobFile(String sha256, String ext) async =>
      File(p.join(root.path, '$sha256${ext.toLowerCase()}'));

  Future<int> cacheSizeBytes() async {
    final dir = root;
    if (!await dir.exists()) return 0;
    var total = 0;
    final entries = await dir.list(followLinks: false).toList();
    for (final entity in entries) {
      if (entity is! File) continue;
      try {
        total += await entity.length();
      } catch (error) {
        logger.w('Failed to measure media blob', error: error);
      }
    }
    return total;
  }

  /// Protects media referenced by active, LKG, pending and rollback
  /// generations. Unreferenced blobs are removed after [grace], so a retired
  /// generation's media survives long enough for rollback and in-flight work.
  Future<MediaGcResult> collectGarbage() async {
    final dir = root;
    if (!await dir.exists()) {
      return const MediaGcResult(deletedFiles: 0, deletedBytes: 0);
    }
    final state = await _updateStore.loadState();
    final pending = await _updateStore.loadPending();
    final rollback = await _updateStore.loadRollback();
    final refs = <UpdateReleaseRef?>[
      state.active,
      state.lastKnownGood,
      pending?.previous,
      pending?.target,
      rollback?.target,
    ];
    final protectedShas = <String>{};
    for (final index in await readGenerationIndexes(_updateStore, refs)) {
      for (final entry in index.files.values) {
        protectedShas.add(entry.sha256);
      }
    }
    final cutoff = _now().subtract(grace);
    var deletedFiles = 0;
    var deletedBytes = 0;
    final entries = await dir.list(followLinks: false).toList();
    for (final entity in entries) {
      if (entity is! File) continue;
      final name = p.basename(entity.path);
      final isBlob = _blobNamePattern.hasMatch(name);
      final isTemp = name.endsWith('.tmp');
      if (!isBlob && !isTemp) continue;
      if (isBlob) {
        final sha = name.substring(0, 64);
        if (protectedShas.contains(sha)) continue;
      }
      try {
        final stat = await entity.stat();
        if (stat.modified.isAfter(cutoff)) continue;
        final length = await entity.length();
        await entity.delete();
        deletedFiles++;
        deletedBytes += length;
      } catch (error) {
        logger.w('Failed to garbage-collect media blob $name', error: error);
      }
    }
    return MediaGcResult(
      deletedFiles: deletedFiles,
      deletedBytes: deletedBytes,
    );
  }

  static Future<MediaIndex> readGenerationIndex(
    UpdateStore store,
    UpdateReleaseRef ref,
  ) async {
    final dir = store.generationMediaDirectory(ref);
    if (!await dir.exists()) return MediaIndex.empty;
    var merged = MediaIndex.empty;
    final entries = await dir.list(followLinks: false).toList();
    final files = entries
        .whereType<File>()
        .where((file) => p.extension(file.path).toLowerCase() == '.json')
        .toList();
    files.sort((a, b) => p.basename(a.path).compareTo(p.basename(b.path)));
    for (final file in files) {
      try {
        final index = parseMediaIndexBytes(await file.readAsBytes());
        merged = merged.merge(index);
      } catch (error) {
        logger.w(
          'Skipping invalid media index ${p.basename(file.path)}',
          error: error,
        );
      }
    }
    return merged;
  }

  static Future<List<MediaIndex>> readGenerationIndexes(
    UpdateStore store,
    Iterable<UpdateReleaseRef?> refs,
  ) async {
    final result = <MediaIndex>[];
    final seen = <String>{};
    for (final ref in refs) {
      if (ref == null) continue;
      if (!seen.add(ref.directoryName)) continue;
      result.add(await readGenerationIndex(store, ref));
    }
    return result;
  }
}
