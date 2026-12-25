import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';

/// Stages a `turna-feature-bundle/1` JSON bundle and copies it into the
/// release's generation directory at `features/<id>.json`.
class FeatureArtifactHandler implements UpdateArtifactHandler {
  FeatureArtifactHandler();

  static const String _stagedFileName = 'feature.json';

  @override
  Set<ReleaseArtifactKind> get kinds => const {ReleaseArtifactKind.feature};

  @override
  Future<void> stage(File package, Directory directory) async {
    try {
      final bytes = await package.readAsBytes();
      if (bytes.isEmpty || bytes.length > kMaxFeatureBundleBytes) {
        throw const UpdateArtifactException('功能包大小超出限制');
      }
      await File(p.join(directory.path, _stagedFileName))
          .writeAsBytes(bytes, flush: true);
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('无法保存功能包', cause: error);
    }
  }

  @override
  Future<void> validate(StagedArtifact staged) async {
    _featureId(staged.artifact);
    final file = File(p.join(staged.directory.path, _stagedFileName));
    try {
      parseFeatureBundleBytes(await file.readAsBytes());
    } on FeatureBundleException catch (error) {
      throw UpdateArtifactException(
        '功能包校验失败: ${error.message}',
        cause: error.cause,
      );
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('功能包缺失', cause: error);
    }
  }

  @override
  Future<Map<String, dynamic>> prepareUndo(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
  }) async {
    return <String, dynamic>{'id': _featureId(staged.artifact)};
  }

  @override
  Future<void> apply(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
    required Map<String, dynamic> undo,
  }) async {
    final id = _featureId(staged.artifact);
    final source = File(p.join(staged.directory.path, _stagedFileName));
    try {
      final bytes = await source.readAsBytes();
      parseFeatureBundleBytes(bytes);
      final featuresDir = Directory(
        p.join(generationDirectory.path, 'features'),
      );
      await featuresDir.create(recursive: true);
      await File(p.join(featuresDir.path, '$id.json'))
          .writeAsBytes(bytes, flush: true);
    } on FeatureBundleException catch (error) {
      throw UpdateArtifactException(
        '功能包校验失败: ${error.message}',
        cause: error.cause,
      );
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('功能包安装失败', cause: error);
    }
  }

  @override
  Future<void> rollback(Map<String, dynamic> undo) async {}

  @override
  Future<void> commit(Map<String, dynamic> undo) async {}

  static String _featureId(ReleaseArtifact artifact) {
    if (!RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$').hasMatch(artifact.id)) {
      throw const UpdateArtifactException('功能包 id 无效');
    }
    return artifact.id;
  }
}
