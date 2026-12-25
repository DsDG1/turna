import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';

/// Stages a `turna-config/1` JSON section and copies it into the release's
/// generation directory at `config/<id>.json`, where the remote config store
/// reads active settings from.
class ConfigArtifactHandler implements UpdateArtifactHandler {
  ConfigArtifactHandler();

  static const String _stagedFileName = 'config.json';

  @override
  Set<ReleaseArtifactKind> get kinds => const {ReleaseArtifactKind.config};

  @override
  Future<void> stage(File package, Directory directory) async {
    try {
      final bytes = await package.readAsBytes();
      if (bytes.isEmpty || bytes.length > kMaxRemoteConfigBytes) {
        throw const UpdateArtifactException('远端配置大小超出限制');
      }
      await File(p.join(directory.path, _stagedFileName))
          .writeAsBytes(bytes, flush: true);
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('无法保存远端配置', cause: error);
    }
  }

  @override
  Future<void> validate(StagedArtifact staged) async {
    _sectionId(staged.artifact);
    final file = File(p.join(staged.directory.path, _stagedFileName));
    try {
      parseRemoteConfigBytes(await file.readAsBytes());
    } on RemoteConfigException catch (error) {
      throw UpdateArtifactException(
        '远端配置校验失败: ${error.message}',
        cause: error.cause,
      );
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('远端配置缺失', cause: error);
    }
  }

  @override
  Future<Map<String, dynamic>> prepareUndo(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
  }) async {
    return <String, dynamic>{'id': _sectionId(staged.artifact)};
  }

  @override
  Future<void> apply(
    StagedArtifact staged, {
    required String transactionId,
    required Directory generationDirectory,
    required Map<String, dynamic> undo,
  }) async {
    final id = _sectionId(staged.artifact);
    final source = File(p.join(staged.directory.path, _stagedFileName));
    try {
      final bytes = await source.readAsBytes();
      parseRemoteConfigBytes(bytes);
      final configDir = Directory(p.join(generationDirectory.path, 'config'));
      await configDir.create(recursive: true);
      await File(p.join(configDir.path, '$id.json'))
          .writeAsBytes(bytes, flush: true);
    } on RemoteConfigException catch (error) {
      throw UpdateArtifactException(
        '远端配置校验失败: ${error.message}',
        cause: error.cause,
      );
    } on FileSystemException catch (error) {
      throw UpdateArtifactException('远端配置安装失败', cause: error);
    }
  }

  @override
  Future<void> rollback(Map<String, dynamic> undo) async {}

  @override
  Future<void> commit(Map<String, dynamic> undo) async {}

  static String _sectionId(ReleaseArtifact artifact) {
    if (!RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$').hasMatch(artifact.id)) {
      throw const UpdateArtifactException('远端配置 id 无效');
    }
    return artifact.id;
  }
}
