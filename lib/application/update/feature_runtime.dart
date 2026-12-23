import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:path/path.dart' as p;
import 'package:turna/core/logger.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/service/remote_update/update_store.dart';

class ActiveFeatureBundle {
  const ActiveFeatureBundle({required this.bundleId, required this.bundle});

  final String bundleId;
  final FeatureBundle bundle;
}

class RemoteFeatureEntryRef {
  const RemoteFeatureEntryRef({required this.bundleId, required this.entry});

  final String bundleId;
  final FeatureEntry entry;
}

/// Immutable registry of feature bundles from the active update generation.
/// Bundles that fail parsing or capability negotiation are skipped and logged.
class FeatureRuntime extends ChangeNotifier {
  FeatureRuntime({
    required UpdateStore updateStore,
    UpdateCapabilities capabilities = UpdateCapabilities.shell,
  })  : _updateStore = updateStore,
        _capabilities = capabilities;

  final UpdateStore _updateStore;
  final UpdateCapabilities _capabilities;

  Map<String, FeatureBundle> _bundles = const {};
  Map<String, FeatureBundle> _previewBundles = const {};
  bool _previewActive = false;
  int _rejectedBundles = 0;
  bool _loaded = false;

  bool get isLoaded => _loaded;
  bool get isPreviewing => _previewActive;
  int get rejectedBundles => _rejectedBundles;

  List<ActiveFeatureBundle> get bundles {
    final ids = _bundles.keys.toList()..sort();
    return [
      for (final id in ids)
        ActiveFeatureBundle(bundleId: id, bundle: _bundles[id]!),
    ];
  }

  FeaturePage? page(String bundleId, String pageId) =>
      _resolved(bundleId)?.page(pageId);

  FeatureBundle? featureBundle(String bundleId) => _resolved(bundleId);

  FeatureBundle? _resolved(String bundleId) => _previewActive
      ? (_previewBundles[bundleId] ?? _bundles[bundleId])
      : _bundles[bundleId];

  /// Registers staged bundles in memory for preview only; active entries and
  /// persisted state are untouched until a real apply.
  void beginPreview(Map<String, FeatureBundle> bundles) {
    _previewBundles = Map<String, FeatureBundle>.unmodifiable(bundles);
    _previewActive = true;
    notifyListeners();
  }

  void clearPreview() {
    if (!_previewActive && _previewBundles.isEmpty) return;
    _previewBundles = const {};
    _previewActive = false;
    notifyListeners();
  }

  List<RemoteFeatureEntryRef> entriesForSurface(FeatureSurface surface) {
    final refs = <RemoteFeatureEntryRef>[];
    for (final active in bundles) {
      for (final entry in active.bundle.entriesFor(surface)) {
        refs.add(
            RemoteFeatureEntryRef(bundleId: active.bundleId, entry: entry));
      }
    }
    return List<RemoteFeatureEntryRef>.unmodifiable(refs);
  }

  Future<void> load() async {
    if (_loaded) return;
    await _reloadFromDisk();
    _loaded = true;
    notifyListeners();
  }

  Future<void> reloadFromDisk() async {
    await _reloadFromDisk();
    _loaded = true;
    notifyListeners();
  }

  Future<void> _reloadFromDisk() async {
    _previewBundles = const {};
    _previewActive = false;
    final accepted = <String, FeatureBundle>{};
    var rejected = 0;
    final state = await _updateStore.loadState();
    final active = state.active;
    if (active != null) {
      final featuresDir = Directory(
        p.join(_updateStore.generationDirectory(active).path, 'features'),
      );
      if (await featuresDir.exists()) {
        final entries = await featuresDir.list(followLinks: false).toList();
        final files = entries
            .whereType<File>()
            .where((file) => p.extension(file.path).toLowerCase() == '.json')
            .toList();
        files.sort((a, b) => p.basename(a.path).compareTo(p.basename(b.path)));
        for (final file in files) {
          final bundleId = p.basenameWithoutExtension(file.path);
          if (!RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$')
              .hasMatch(bundleId)) {
            rejected++;
            logger.w('Skipping feature bundle with invalid id');
            continue;
          }
          try {
            final bundle = parseFeatureBundleBytes(await file.readAsBytes());
            if (!bundle.isSupportedBy(_capabilities)) {
              rejected++;
              logger.w('Skipping unsupported feature bundle $bundleId');
              continue;
            }
            accepted[bundleId] = bundle;
          } catch (error) {
            rejected++;
            logger.w(
              'Skipping invalid feature bundle $bundleId',
              error: error,
            );
          }
        }
      }
    }
    _bundles = Map<String, FeatureBundle>.unmodifiable(accepted);
    _rejectedBundles = rejected;
  }
}
