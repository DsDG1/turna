import 'dart:io';

import 'package:turna/domain/update/release_manifest.dart';

class UpdateArtifactException implements Exception {
  const UpdateArtifactException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'UpdateArtifactException: $message'
      : 'UpdateArtifactException: $message ($cause)';
}

class StagedArtifact {
  const StagedArtifact({required this.artifact, required this.directory});

  final ReleaseArtifact artifact;
  final Directory directory;
}

/// Applies one artifact kind. Implementations live in the service layer and
/// own only local files; reloading application state is the controller's job.
abstract class UpdateArtifactHandler {
  Set<ReleaseArtifactKind> get kinds;

  /// Unpacks the size/SHA-256 verified [package] into the staging [directory].
  /// Throwing an [UpdateArtifactException] aborts staging.
  Future<void> stage(File package, Directory directory);

  /// Validates the staged artifact fully; throwing aborts staging.
  Future<void> validate(StagedArtifact artifact);

  /// Computes undo data BEFORE any side effect so the journal can be written
  /// first and a crash mid-apply is always revertible.
  Future<Map<String, dynamic>> prepareUndo(
    StagedArtifact artifact, {
    required String transactionId,
    required Directory generationDirectory,
  });

  /// Activates the artifact using the precomputed [undo] plan.
  Future<void> apply(
    StagedArtifact artifact, {
    required String transactionId,
    required Directory generationDirectory,
    required Map<String, dynamic> undo,
  });

  Future<void> rollback(Map<String, dynamic> undo);

  Future<void> commit(Map<String, dynamic> undo);
}
