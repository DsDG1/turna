import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';

/// Identifies one release generation on disk.
class UpdateReleaseRef {
  const UpdateReleaseRef({required this.channel, required this.releaseId});

  final ReleaseChannel channel;
  final int releaseId;

  String get directoryName => '${channel.id}-$releaseId';

  @override
  bool operator ==(Object other) =>
      other is UpdateReleaseRef &&
      other.channel == channel &&
      other.releaseId == releaseId;

  @override
  int get hashCode => Object.hash(channel, releaseId);

  @override
  String toString() => '${channel.id}#$releaseId';
}

enum UpdateCheckOutcome {
  upToDate,
  available,
  incompatible,
  deferred,
  notConfigured,
}

enum UpdateJobPhase {
  idle,
  checking,
  downloading,
  validating,
  applying,
  rollingBack,
}

class UpdateCheckResult {
  const UpdateCheckResult({
    required this.outcome,
    this.release,
    this.manifest,
    this.message,
    this.blockedReason,
  });

  final UpdateCheckOutcome outcome;
  final UpdateReleaseRef? release;
  final ReleaseManifest? manifest;
  final String? message;
  final String? blockedReason;
}

class UpdateApplyOutcome {
  const UpdateApplyOutcome({
    required this.applied,
    this.release,
    this.courseLanguages = const {},
    this.deferred = false,
    this.message,
  });

  final bool applied;
  final UpdateReleaseRef? release;
  final Set<String> courseLanguages;
  final bool deferred;
  final String? message;
}

class UpdateRollbackOutcome {
  const UpdateRollbackOutcome({
    required this.rolledBack,
    this.release,
    this.courseLanguages = const {},
    this.message,
  });

  final bool rolledBack;
  final UpdateReleaseRef? release;
  final Set<String> courseLanguages;
  final String? message;
}
