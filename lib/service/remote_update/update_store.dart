import 'dart:convert';
import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/core/logger.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/domain/update/update_status.dart';

const String kUpdateStateFormat = 'turna-update-state/1';

UpdateReleaseRef? _parseRef(Object? value) {
  if (value is! Map<String, dynamic>) return null;
  final channelValue = value['channel'];
  final releaseId = value['releaseId'];
  if (channelValue is! String || releaseId is! int || releaseId <= 0) {
    return null;
  }
  final channel = ReleaseChannel.tryParse(channelValue);
  if (channel == null) return null;
  return UpdateReleaseRef(channel: channel, releaseId: releaseId);
}

Map<String, Object?> _refToJson(UpdateReleaseRef? ref) => ref == null
    ? const <String, Object?>{}
    : <String, Object?>{
        'channel': ref.channel.id,
        'releaseId': ref.releaseId,
      };

class UpdateState {
  const UpdateState({
    this.active,
    this.lastKnownGood,
    this.lastSeenReleaseIdByChannel = const {},
    this.etagByChannel = const {},
    this.lastCheckAt,
  });

  final UpdateReleaseRef? active;
  final UpdateReleaseRef? lastKnownGood;
  final Map<String, int> lastSeenReleaseIdByChannel;
  final Map<String, String> etagByChannel;
  final DateTime? lastCheckAt;

  int lastSeenFor(ReleaseChannel channel) =>
      lastSeenReleaseIdByChannel[channel.id] ?? 0;

  String? etagFor(ReleaseChannel channel) => etagByChannel[channel.id];

  Map<String, Object?> toJson() => <String, Object?>{
        'format': kUpdateStateFormat,
        if (active != null) 'active': _refToJson(active),
        if (lastKnownGood != null) 'lastKnownGood': _refToJson(lastKnownGood),
        'lastSeen': lastSeenReleaseIdByChannel,
        'etags': etagByChannel,
        if (lastCheckAt != null)
          'lastCheckAt': lastCheckAt!.toUtc().toIso8601String(),
      };

  static UpdateState fromJson(Object? decoded) {
    if (decoded is! Map<String, dynamic>) return const UpdateState();
    final lastSeen = <String, int>{};
    final rawLastSeen = decoded['lastSeen'];
    if (rawLastSeen is Map) {
      for (final entry in rawLastSeen.entries) {
        final key = entry.key;
        final value = entry.value;
        if (key is String && value is int && value >= 0) {
          lastSeen[key] = value;
        }
      }
    }
    final etags = <String, String>{};
    final rawEtags = decoded['etags'];
    if (rawEtags is Map) {
      for (final entry in rawEtags.entries) {
        final key = entry.key;
        final value = entry.value;
        if (key is String && value is String) {
          etags[key] = value;
        }
      }
    }
    final rawLastCheck = decoded['lastCheckAt'];
    return UpdateState(
      active: _parseRef(decoded['active']),
      lastKnownGood: _parseRef(decoded['lastKnownGood']),
      lastSeenReleaseIdByChannel: Map<String, int>.unmodifiable(lastSeen),
      etagByChannel: Map<String, String>.unmodifiable(etags),
      lastCheckAt:
          rawLastCheck is String ? DateTime.tryParse(rawLastCheck) : null,
    );
  }
}

class PendingUndo {
  const PendingUndo({required this.kind, required this.undo});

  final ReleaseArtifactKind kind;
  final Map<String, dynamic> undo;
}

/// Persisted undo data that restores the previous healthy release (LKG).
class RollbackRecord {
  const RollbackRecord({required this.target, required this.undo});

  final UpdateReleaseRef target;
  final List<PendingUndo> undo;

  Map<String, Object?> toJson() => <String, Object?>{
        'target': <String, Object?>{
          'channel': target.channel.id,
          'releaseId': target.releaseId,
        },
        'undo': [
          for (final entry in undo)
            <String, Object?>{
              'kind': entry.kind.id,
              'undo': entry.undo,
            },
        ],
      };

  static RollbackRecord? fromJson(Object? decoded) {
    if (decoded is! Map<String, dynamic>) return null;
    final target = _parseRef(decoded['target']);
    if (target == null) return null;
    final rawUndo = decoded['undo'];
    if (rawUndo is! List) return null;
    final undo = <PendingUndo>[];
    for (final entry in rawUndo) {
      if (entry is! Map<String, dynamic>) return null;
      final kindValue = entry['kind'];
      final rawMap = entry['undo'];
      if (kindValue is! String || rawMap is! Map) return null;
      final kind = ReleaseArtifactKind.tryParse(kindValue);
      if (kind == null) return null;
      undo.add(
        PendingUndo(kind: kind, undo: Map<String, dynamic>.from(rawMap)),
      );
    }
    return RollbackRecord(
      target: target,
      undo: List<PendingUndo>.unmodifiable(undo),
    );
  }
}

class PendingUpdate {
  const PendingUpdate({
    required this.transactionId,
    required this.channel,
    required this.releaseId,
    this.previousChannel,
    this.previousReleaseId,
    this.undo = const [],
  });

  final String transactionId;
  final ReleaseChannel channel;
  final int releaseId;
  final ReleaseChannel? previousChannel;
  final int? previousReleaseId;
  final List<PendingUndo> undo;

  UpdateReleaseRef get target =>
      UpdateReleaseRef(channel: channel, releaseId: releaseId);

  UpdateReleaseRef? get previous {
    final prevChannel = previousChannel;
    final prevId = previousReleaseId;
    if (prevChannel == null || prevId == null) return null;
    return UpdateReleaseRef(channel: prevChannel, releaseId: prevId);
  }

  Map<String, Object?> toJson() => <String, Object?>{
        'transactionId': transactionId,
        'channel': channel.id,
        'releaseId': releaseId,
        if (previousChannel != null && previousReleaseId != null) ...{
          'previousChannel': previousChannel!.id,
          'previousReleaseId': previousReleaseId,
        },
        'undo': [
          for (final entry in undo)
            <String, Object?>{
              'kind': entry.kind.id,
              'undo': entry.undo,
            },
        ],
      };

  static PendingUpdate? fromJson(Object? decoded) {
    if (decoded is! Map<String, dynamic>) return null;
    final transactionId = decoded['transactionId'];
    final channelValue = decoded['channel'];
    final releaseId = decoded['releaseId'];
    if (transactionId is! String ||
        !RegExp(r'^[A-Za-z0-9_-]+$').hasMatch(transactionId) ||
        channelValue is! String ||
        releaseId is! int ||
        releaseId <= 0) {
      return null;
    }
    final channel = ReleaseChannel.tryParse(channelValue);
    if (channel == null) return null;
    ReleaseChannel? previousChannel;
    int? previousReleaseId;
    final prevChannelValue = decoded['previousChannel'];
    final prevIdValue = decoded['previousReleaseId'];
    if (prevChannelValue is String && prevIdValue is int && prevIdValue > 0) {
      previousChannel = ReleaseChannel.tryParse(prevChannelValue);
      if (previousChannel == null) return null;
      previousReleaseId = prevIdValue;
    }
    final undo = <PendingUndo>[];
    final rawUndo = decoded['undo'];
    if (rawUndo is List) {
      for (final entry in rawUndo) {
        if (entry is! Map<String, dynamic>) return null;
        final kindValue = entry['kind'];
        final rawMap = entry['undo'];
        if (kindValue is! String || rawMap is! Map) return null;
        final kind = ReleaseArtifactKind.tryParse(kindValue);
        if (kind == null) return null;
        undo.add(
          PendingUndo(
            kind: kind,
            undo: Map<String, dynamic>.from(rawMap),
          ),
        );
      }
    } else if (rawUndo != null) {
      return null;
    }
    return PendingUpdate(
      transactionId: transactionId,
      channel: channel,
      releaseId: releaseId,
      previousChannel: previousChannel,
      previousReleaseId: previousReleaseId,
      undo: List<PendingUndo>.unmodifiable(undo),
    );
  }
}

/// Owns the `turna_updates/` directory: atomic state/journal files, staging
/// and generation directories, and the existing `content_updates/` location
/// used by builtin course selection.
class UpdateStore {
  UpdateStore({
    required this.root,
    required Directory contentUpdatesRoot,
    this.rename,
  }) : _contentUpdatesRoot = contentUpdatesRoot;

  final Directory root;
  final Directory _contentUpdatesRoot;
  final Future<void> Function(File from, File to)? rename;

  Directory get generationsRoot => Directory(p.join(root.path, 'generations'));
  Directory get stagingRoot => Directory(p.join(root.path, 'staging'));
  Directory get backupRoot => Directory(p.join(root.path, 'backup'));
  Directory get mediaRoot => Directory(p.join(root.path, 'media'));
  Directory get contentUpdatesRoot => _contentUpdatesRoot;
  File get stateFile => File(p.join(root.path, 'state.json'));
  File get pendingFile =>
      File(p.joinAll([root.path, 'journal', 'pending.json']));
  File get rollbackFile =>
      File(p.joinAll([root.path, 'journal', 'rollback.json']));

  Directory generationDirectory(UpdateReleaseRef release) => Directory(
        p.join(generationsRoot.path, release.directoryName),
      );

  Directory generationMediaDirectory(UpdateReleaseRef release) => Directory(
        p.join(generationDirectory(release).path, 'media'),
      );

  Future<void> ensureLayout() async {
    await root.create(recursive: true);
    await generationsRoot.create(recursive: true);
    await stagingRoot.create(recursive: true);
    await Directory(p.join(root.path, 'journal')).create(recursive: true);
  }

  Future<UpdateState> loadState() async {
    final file = stateFile;
    if (!await file.exists()) return const UpdateState();
    try {
      final decoded = jsonDecode(await file.readAsString());
      if (decoded is Map<String, dynamic> &&
          decoded['format'] == kUpdateStateFormat) {
        return UpdateState.fromJson(decoded);
      }
      logger.w('Ignoring unsupported update state document');
    } catch (error) {
      logger.w('Failed to read update state; using empty state', error: error);
    }
    return const UpdateState();
  }

  Future<void> saveState(UpdateState state) async {
    await _writeJson(stateFile, state.toJson());
  }

  Future<PendingUpdate?> loadPending() async {
    final file = pendingFile;
    if (!await file.exists()) return null;
    try {
      final pending =
          PendingUpdate.fromJson(jsonDecode(await file.readAsString()));
      if (pending == null) {
        logger.w('Ignoring invalid pending update journal');
      }
      return pending;
    } catch (error) {
      logger.w('Failed to read pending update journal', error: error);
      return null;
    }
  }

  Future<void> savePending(PendingUpdate pending) async {
    await _writeJson(pendingFile, pending.toJson());
  }

  Future<void> clearPending() async {
    final file = pendingFile;
    if (await file.exists()) await file.delete();
  }

  Future<RollbackRecord?> loadRollback() async {
    final file = rollbackFile;
    if (!await file.exists()) return null;
    try {
      final record = RollbackRecord.fromJson(
        jsonDecode(await file.readAsString()),
      );
      if (record == null) {
        logger.w('Ignoring invalid rollback record');
      }
      return record;
    } catch (error) {
      logger.w('Failed to read rollback record', error: error);
      return null;
    }
  }

  Future<void> saveRollback(RollbackRecord record) async {
    await _writeJson(rollbackFile, record.toJson());
  }

  Future<void> clearRollback() async {
    final file = rollbackFile;
    if (await file.exists()) await file.delete();
  }

  Future<Directory> createStagingDirectory(String transactionId) async {
    _checkSegment(transactionId);
    final directory = Directory(p.join(stagingRoot.path, transactionId));
    await directory.create(recursive: true);
    return directory;
  }

  Directory transactionBackupDirectory(String transactionId) {
    _checkSegment(transactionId);
    return Directory(p.joinAll([backupRoot.path, 'course', transactionId]));
  }

  Future<Directory> createGenerationDirectory(UpdateReleaseRef release) async {
    final directory = generationDirectory(release);
    await directory.create(recursive: true);
    return directory;
  }

  Future<List<Directory>> listGenerationDirectories() async {
    final dir = generationsRoot;
    if (!await dir.exists()) return const [];
    final entries = await dir.list(followLinks: false).toList();
    return entries.whereType<Directory>().toList();
  }

  Future<void> deleteDirectoryQuietly(Directory directory) async {
    if (!await directory.exists()) return;
    try {
      await directory.delete(recursive: true);
    } catch (error) {
      logger.w('Failed to delete update directory', error: error);
    }
  }

  Future<void> _writeJson(File file, Object value) async {
    await file.parent.create(recursive: true);
    final temp = File('${file.path}.tmp');
    await temp.writeAsString(jsonEncode(value), flush: true);
    final customRename = rename;
    if (customRename != null) {
      await customRename(temp, file);
    } else {
      await temp.rename(file.path);
    }
  }

  static void _checkSegment(String value) {
    if (!RegExp(r'^[A-Za-z0-9_-]+$').hasMatch(value)) {
      throw ArgumentError.value(value, 'segment', 'Unsafe path segment');
    }
  }
}
