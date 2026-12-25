import 'dart:convert';

import 'package:flutter/foundation.dart';

import 'package:turna/application/ai/engine/ai_engine_config_holder.dart';
import 'package:turna/application/cosmetic_provider.dart';
import 'package:turna/application/gems_provider.dart';
import 'package:turna/core/endpoint_url_policy.dart';
import 'package:turna/service/locator.dart';

/// Idempotent migrations that must run after every kind of user-state restore.
///
/// Restore writers only put bytes/prefs back. This service owns the semantic
/// convergence that follows: no plaintext AI key, no policy-violating custom AI
/// endpoint URL, ledger/prefs agreement, and slot-based cosmetic
/// equipment/entitlements.
class RestoreNormalizationService {
  RestoreNormalizationService({
    required AppPrefs prefs,
    required GemsProvider gems,
    required CosmeticProvider cosmetics,
    required AiEngineConfigHolder aiConfig,
    @visibleForTesting EndpointUrlCheck Function(String raw)? normalizeEndpoint,
  })  : _prefs = prefs,
        _gems = gems,
        _cosmetics = cosmetics,
        _aiConfig = aiConfig,
        _normalizeEndpoint = normalizeEndpoint ?? EndpointUrlPolicy.normalize;

  final AppPrefs _prefs;
  final GemsProvider _gems;
  final CosmeticProvider _cosmetics;
  final AiEngineConfigHolder _aiConfig;
  final EndpointUrlCheck Function(String raw) _normalizeEndpoint;

  Future<void> normalize() async {
    // Strip any policy-violating customBaseUrl from restored prefs before the
    // holder loads and pairs the config with the Keystore-stored API key.
    await _sanitizePersistedAiCustomBaseUrl();

    // Load next: legacy plaintext is copied to secure storage and then
    // removed from the prefs document by AiEngineConfigHolder.
    await _aiConfig.loadPersisted(normalizeEndpoint: _normalizeEndpoint);
    if (_aiConfig.migrationStatus != AiCredentialMigrationStatus.failed) {
      await _stripAnyResidualPlaintextAiKey();
    }

    // migrateFromPrefs + reconciliation and cosmetic slot migration are both
    // idempotent, so a crash/retry cannot add a second opening balance or
    // duplicate an entitlement.
    await _gems.reconcileAfterRestore();
    await _cosmetics.ensureInitialized();
  }

  Future<void> _sanitizePersistedAiCustomBaseUrl() async {
    final store = _prefs.preferences;
    final raw = store
        .getString(LocalStateKeys.aiEngineConfig, defaultValue: '')
        .getValue();
    if (raw.isEmpty) return;
    try {
      final decoded = jsonDecode(raw);
      if (decoded is! Map<String, dynamic>) return;
      final rawUrl = decoded['customBaseUrl'];
      if (rawUrl is! String || rawUrl.trim().isEmpty) return;
      if (_normalizeEndpoint(rawUrl).problem == null) return;
      decoded['customBaseUrl'] = null;
      await store.setString(LocalStateKeys.aiEngineConfig, jsonEncode(decoded));
    } catch (_) {
      // Corrupt config is ignored by the holder; never rewrite unknown bytes.
    }
  }

  Future<void> _stripAnyResidualPlaintextAiKey() async {
    final store = _prefs.preferences;
    final raw = store
        .getString(LocalStateKeys.aiEngineConfig, defaultValue: '')
        .getValue();
    if (raw.isEmpty) return;
    try {
      final decoded = jsonDecode(raw);
      if (decoded is! Map<String, dynamic> ||
          (decoded['apiKey']?.toString().isEmpty ?? true)) {
        return;
      }
      decoded['apiKey'] = '';
      await store.setString(LocalStateKeys.aiEngineConfig, jsonEncode(decoded));
    } catch (_) {
      // Corrupt config is ignored by the holder; never rewrite unknown bytes.
    }
  }
}
