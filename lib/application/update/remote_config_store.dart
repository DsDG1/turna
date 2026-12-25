import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:path/path.dart' as p;
import 'package:turna/core/logger.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_store.dart';

class _StoredValue {
  const _StoredValue({required this.type, required this.value});

  final SettingValueType type;
  final Object? value;
}

class _DefinitionSignature {
  const _DefinitionSignature({required this.type, required this.scope});

  final SettingValueType type;
  final SettingScope scope;

  @override
  bool operator ==(Object other) =>
      other is _DefinitionSignature &&
      other.type == type &&
      other.scope == scope;

  @override
  int get hashCode => Object.hash(type, scope);
}

/// Runtime overlay for signed `turna-config/1` sections in the active update
/// generation. Explicit user values stay local and authoritative; remote
/// defaults never overwrite them.
class RemoteConfigStore extends ChangeNotifier {
  RemoteConfigStore({
    required UpdateStore updateStore,
    required AppPrefs prefs,
    Object? Function(String id)? compiledValueLookup,
  })  : _updateStore = updateStore,
        _prefs = prefs,
        _compiledValueLookup = compiledValueLookup;

  final UpdateStore _updateStore;
  final AppPrefs _prefs;
  final Object? Function(String id)? _compiledValueLookup;

  RemoteConfigSnapshot _snapshot = RemoteConfigSnapshot.empty;
  Map<String, _StoredValue> _userValues = const {};
  Map<String, _DefinitionSignature> _lastDefinitions = const {};
  bool _loaded = false;

  RemoteConfigSnapshot get snapshot => _snapshot;
  bool get isLoaded => _loaded;
  int get rejectedDefinitions => _snapshot.rejectedDefinitions;

  List<SettingDefinition> settingsForDestination(String destination) =>
      _snapshot.settingsForDestination(destination);

  List<SettingDefinition> visibleSettingsForDestination(String destination) => [
        for (final setting in _snapshot.settingsForDestination(destination))
          if (isVisible(setting)) setting,
      ];

  Object? flag(String id) => _snapshot.flag(id);

  bool flagBool(String id, {bool fallback = false}) =>
      _snapshot.flagBool(id, fallback: fallback);

  int? flagInt(String id) => _snapshot.flagInt(id);

  double? flagDouble(String id) => _snapshot.flagDouble(id);

  String? flagString(String id) => _snapshot.flagString(id);

  /// Remote default for [id], or null when the active snapshot does not define
  /// it.
  Object? remoteDefault(String id) => _snapshot.definition(id)?.defaultValue;

  /// Explicit saved value for [id], ignoring values stored under a different
  /// schema type. The value may fall outside the current constraints.
  Object? explicitValue(String id) {
    final definition = _snapshot.definition(id);
    final stored = _userValues[id];
    final value = stored?.value;
    if (definition == null || stored == null || value == null) return null;
    if (stored.type != definition.type || !definition.matchesType(value)) {
      return null;
    }
    return definition.normalizeValue(value);
  }

  bool hasExplicitValue(String id) => explicitValue(id) != null;

  /// Whether [id] maps to a compiled shell setting through the lookup.
  bool isCompiledSetting(String id) => _compiledValueLookup?.call(id) != null;

  /// Effective value precedence: compiled value (when the lookup resolves the
  /// id) -> explicit user value -> remote default.
  Object? effectiveValue(String id) {
    final compiled = _compiledValueLookup?.call(id);
    if (compiled != null) return compiled;
    final explicit = explicitValue(id);
    if (explicit != null) return explicit;
    return _snapshot.definition(id)?.defaultValue;
  }

  bool isVisible(SettingDefinition definition) {
    final condition = definition.visibility;
    if (condition == null) return true;
    return condition.evaluate(
      flags: _snapshot.flags,
      valueFor: effectiveValue,
    );
  }

  /// True when an explicit user value fails the current remote constraints.
  bool isOutOfConstraints(String id) {
    final definition = _snapshot.definition(id);
    final explicit = explicitValue(id);
    if (definition == null || explicit == null) return false;
    return !definition.acceptsValue(explicit);
  }

  Future<void> load() async {
    if (_loaded) return;
    _readUserValues();
    await _reloadSnapshotFromDisk();
    _loaded = true;
    notifyListeners();
  }

  Future<void> reloadFromDisk() async {
    _readUserValues();
    await _reloadSnapshotFromDisk();
    _loaded = true;
    notifyListeners();
  }

  /// Saves an explicit value for a remote-defined setting. Throws without
  /// touching storage when the definition is not user-editable or the value
  /// violates the current schema constraints.
  Future<void> setUserValue(String id, Object value) async {
    final definition = _snapshot.definition(id);
    if (definition == null || !definition.isUserEditable) {
      throw const RemoteConfigException('该设置不可修改');
    }
    if (!definition.acceptsValue(value)) {
      throw const RemoteConfigException('设置值不在允许范围内');
    }
    _userValues = Map<String, _StoredValue>.unmodifiable({
      ..._userValues,
      id: _StoredValue(
        type: definition.type,
        value: definition.normalizeValue(value),
      ),
    });
    await _writeUserValues();
    notifyListeners();
  }

  Future<void> clearUserValue(String id) async {
    if (!_userValues.containsKey(id)) return;
    final next = Map<String, _StoredValue>.from(_userValues)..remove(id);
    _userValues = Map<String, _StoredValue>.unmodifiable(next);
    await _writeUserValues();
    notifyListeners();
  }

  void _readUserValues() {
    final raw = _prefs.preferences
        .getString(LocalStateKeys.remoteConfigValues, defaultValue: '')
        .getValue();
    if (raw.isEmpty) {
      _userValues = const {};
      return;
    }
    try {
      final decoded = jsonDecode(raw);
      if (decoded is! Map<String, dynamic> ||
          decoded['format'] != kRemoteConfigValuesFormat ||
          decoded['values'] is! Map) {
        logger.w('Ignoring invalid remote config values document');
        _userValues = const {};
        return;
      }
      final rawValues = decoded['values'] as Map;
      final parsed = <String, _StoredValue>{};
      for (final entry in rawValues.entries) {
        final id = entry.key;
        final rawEntry = entry.value;
        if (id is! String || rawEntry is! Map) continue;
        final type = _typeFromId(rawEntry['type']);
        if (type == null || !rawEntry.containsKey('value')) continue;
        parsed[id] = _StoredValue(type: type, value: rawEntry['value']);
      }
      _userValues = Map<String, _StoredValue>.unmodifiable(parsed);
    } catch (error) {
      logger.w('Failed to read remote config values', error: error);
      _userValues = const {};
    }
  }

  Future<void> _writeUserValues() async {
    if (_userValues.isEmpty) {
      await _prefs.preferences.remove(LocalStateKeys.remoteConfigValues);
      return;
    }
    final values = <String, Object?>{
      for (final entry in _userValues.entries)
        entry.key: <String, Object?>{
          'type': entry.value.type.name,
          'value': entry.value.value,
        },
    };
    await _prefs.setString(
      LocalStateKeys.remoteConfigValues,
      jsonEncode({
        'format': kRemoteConfigValuesFormat,
        'values': values,
      }),
    );
  }

  Future<void> _reloadSnapshotFromDisk() async {
    var merged = RemoteConfigSnapshot.empty;
    final state = await _updateStore.loadState();
    final active = state.active;
    if (active != null) {
      final configDir = Directory(
        p.join(_updateStore.generationDirectory(active).path, 'config'),
      );
      if (await configDir.exists()) {
        final entries = await configDir.list(followLinks: false).toList();
        final files = entries
            .whereType<File>()
            .where((file) => p.extension(file.path).toLowerCase() == '.json')
            .toList();
        files.sort((a, b) => p.basename(a.path).compareTo(p.basename(b.path)));
        for (final file in files) {
          try {
            final section = parseRemoteConfigBytes(await file.readAsBytes());
            merged = merged.merge(section);
          } catch (error) {
            logger.w(
              'Skipping invalid remote config section ${p.basename(file.path)}',
              error: error,
            );
          }
        }
      }
    }

    final accepted = <SettingDefinition>[];
    final signatures = <String, _DefinitionSignature>{};
    var rejected = merged.rejectedDefinitions;
    for (final definition in merged.settings) {
      final signature = _DefinitionSignature(
        type: definition.type,
        scope: definition.scope,
      );
      final previous = _lastDefinitions[definition.id];
      if (previous != null && previous != signature) {
        rejected++;
        signatures[definition.id] = previous;
        logger.w(
          'Ignoring remote setting ${definition.id} with changed type or scope',
        );
        continue;
      }
      signatures[definition.id] = signature;
      accepted.add(definition);
    }
    _lastDefinitions =
        Map<String, _DefinitionSignature>.unmodifiable(signatures);
    _snapshot = RemoteConfigSnapshot(
      settings: List<SettingDefinition>.unmodifiable(accepted),
      flags: merged.flags,
      rejectedDefinitions: rejected,
    );
  }

  static SettingValueType? _typeFromId(Object? raw) {
    for (final type in SettingValueType.values) {
      if (type.name == raw) return type;
    }
    return null;
  }
}
