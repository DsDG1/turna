import 'package:turna/domain/update/release_manifest.dart';

/// Runtime schema version understood by this shell build.
const int kUpdateRuntimeSchemaVersion = 1;

/// Capabilities compiled into the current shell. A release is accepted only
/// when every artifact requirement is present here and its runtime schema is
/// compatible.
class UpdateCapabilities {
  const UpdateCapabilities({
    required this.runtimeSchema,
    required this.capabilities,
  });

  final int runtimeSchema;
  final Set<String> capabilities;

  static const UpdateCapabilities shell = UpdateCapabilities(
    runtimeSchema: kUpdateRuntimeSchemaVersion,
    capabilities: {
      'runtime:1',
      'config:1',
      'feature:1',
      'media:1',
      'surface:homeInline@1',
      'surface:playInline@1',
      'block:markdown@1',
      'block:card@1',
      'block:image@1',
      'block:list@1',
      'block:link@1',
      'block:divider@1',
      'block:selfCheck@1',
      'action:openPage@1',
      'action:openRoute@1',
      'action:openUrl@1',
      'action:setSetting@1',
      'action:startPractice@1',
    },
  );

  bool supports(ReleaseManifest manifest) {
    if (manifest.minRuntimeSchema > runtimeSchema) return false;
    for (final artifact in manifest.artifacts) {
      final schema = artifact.runtimeSchema;
      if (schema != null && schema > runtimeSchema) return false;
      for (final requirement in artifact.requires) {
        if (!capabilities.contains(requirement)) return false;
      }
    }
    return true;
  }
}
