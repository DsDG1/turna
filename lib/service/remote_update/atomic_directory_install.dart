import 'dart:io';

import 'package:turna/core/logger.dart';

typedef UpdateDirectoryRename = Future<void> Function(
  Directory from,
  Directory to,
);

class AtomicDirectoryException implements Exception {
  const AtomicDirectoryException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'AtomicDirectoryException: $message'
      : 'AtomicDirectoryException: $message ($cause)';
}

/// Backup + rename + rollback helper for atomically swapping a directory.
class AtomicDirectoryInstaller {
  AtomicDirectoryInstaller({UpdateDirectoryRename? rename})
      : _rename = rename ?? _defaultRename;

  final UpdateDirectoryRename _rename;

  Future<void> install({
    required Directory content,
    required Directory target,
    required Directory backup,
    String backupPendingMessage = '存在未恢复的备份，请先重试更新',
    String switchFailedMessage = '目录切换失败，旧版本已保留',
    bool retainBackup = false,
  }) async {
    if (await backup.exists()) {
      throw AtomicDirectoryException(backupPendingMessage);
    }
    await target.parent.create(recursive: true);
    var oldMoved = false;
    if (await target.exists()) {
      await _rename(target, backup);
      oldMoved = true;
    }
    try {
      await _rename(content, target);
    } catch (error) {
      if (oldMoved && await backup.exists() && !await target.exists()) {
        try {
          await _rename(backup, target);
        } catch (rollbackError, stackTrace) {
          // Keep the backup for boot/next-update recovery; never delete it.
          logger.w(
            'Directory rollback failed; backup retained',
            error: rollbackError,
            stackTrace: stackTrace,
          );
        }
      }
      throw AtomicDirectoryException(switchFailedMessage, cause: error);
    }
    if (!retainBackup && await backup.exists()) {
      try {
        await backup.delete(recursive: true);
      } catch (error) {
        // Both directories are valid; recovery keeps the new target next time.
        logger.w('Failed to remove old directory backup', error: error);
      }
    }
  }

  Future<void> recover({
    required Directory target,
    required Directory backup,
  }) async {
    if (await backup.exists()) {
      if (await target.exists()) {
        await backup.delete(recursive: true);
      } else {
        await _rename(backup, target);
      }
    }
  }

  static Future<void> _defaultRename(Directory from, Directory to) async {
    await from.rename(to.path);
  }
}
