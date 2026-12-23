import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/application/course_pack/course_pack_media.dart';
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/service/remote_update/media_store.dart';
import 'package:turna/service/remote_update/update_store.dart';

/// Resolves bundled assets, imported `.turnapack` media and remote
/// `turna-media://<sha256><ext>` references to local files.
abstract final class MediaResolver {
  static UpdateStore? _store;
  static final Map<String, String?> _pathCache = {};
  static Future<Set<String>>? _protectedRefsFuture;
  static final Map<String, String> _logicalRefs = {};

  static void configure(UpdateStore? store) {
    _store = store;
    invalidate();
  }

  /// Drops cached index/file lookups after an install, rollback or GC.
  static void invalidate() {
    _pathCache.clear();
    _protectedRefsFuture = null;
    _logicalRefs.clear();
  }

  static bool isRemoteMedia(String? value) => isRemoteMediaRef(value);

  static bool isBundledAssetRef(String? value) =>
      value != null && value.startsWith('assets/');

  /// Returns a local file path for `turnapack://` and `turna-media://`.
  /// Bundled `assets/...` refs are loaded through Flutter's asset bundle.
  static Future<String?> resolveFile(String ref) async {
    if (CoursePackMedia.isPackAsset(ref)) {
      return CoursePackMedia.resolveFile(ref);
    }
    if (!isRemoteMedia(ref)) return null;
    final store = _store;
    if (store == null) return null;
    final cacheKey = '${store.root.path}|$ref';
    if (_pathCache.containsKey(cacheKey)) return _pathCache[cacheKey];
    final resolved = await _resolveRemote(ref, store);
    _pathCache[cacheKey] = resolved;
    return resolved;
  }

  static Future<String?> _resolveRemote(String ref, UpdateStore store) async {
    final parsed = parseRemoteMediaRef(ref);
    if (parsed == null) return null;
    final protected = await _protectedRefs(store);
    final key = '${parsed.sha256}${parsed.ext}';
    if (!protected.contains(key)) return null;
    final file = File(p.join(store.mediaRoot.path, key));
    if (!await file.exists()) return null;
    return file.path;
  }

  static Future<Set<String>> _protectedRefs(UpdateStore store) {
    final cached = _protectedRefsFuture;
    if (cached != null) return cached;
    final future = _loadProtectedRefs(store);
    _protectedRefsFuture = future;
    return future;
  }

  static Future<Set<String>> _loadProtectedRefs(UpdateStore store) async {
    final state = await store.loadState();
    final pending = await store.loadPending();
    final rollback = await store.loadRollback();
    final indexes = await MediaStore.readGenerationIndexes(store, [
      state.active,
      state.lastKnownGood,
      pending?.previous,
      pending?.target,
      rollback?.target,
    ]);
    final refs = <String>{};
    for (final index in indexes) {
      for (final entry in index.files.values) {
        refs.add('${entry.sha256}${entry.ext}');
      }
    }
    return refs;
  }

  /// Loads the active generation's logical media paths for course seeding.
  static Future<void> prepareLogicalIndex() async {
    _logicalRefs.clear();
    final store = _store;
    if (store == null) return;
    final state = await store.loadState();
    final active = state.active;
    if (active == null) return;
    final index = await MediaStore.readGenerationIndex(store, active);
    for (final entry in index.files.entries) {
      final normalized = normalizeLogicalMediaPath(entry.key);
      if (normalized == null) continue;
      _logicalRefs[normalized] = mediaRefForSha(
        entry.value.sha256,
        entry.value.ext,
      );
    }
  }

  /// Synchronous lookup used inside course seeding after
  /// [prepareLogicalIndex]; supports both global paths and `<language>/...`.
  static String? resolveLogicalMediaRef(
    String relative, {
    String? languageCode,
  }) {
    final normalized = normalizeLogicalMediaPath(relative);
    if (normalized == null) return null;
    if (languageCode != null && languageCode.isNotEmpty) {
      final scoped = _logicalRefs['$languageCode/$normalized'];
      if (scoped != null) return scoped;
    }
    return _logicalRefs[normalized];
  }
}
