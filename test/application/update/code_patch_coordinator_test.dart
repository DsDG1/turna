import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:turna/application/update/code_patch_coordinator.dart';
import 'package:turna/service/remote_update/code_patch_client.dart';

class FakeCodePatchClient implements CodePatchClient {
  bool available = true;
  int? current;
  int? next;

  final Map<String, CodePatchCheckResult> statuses =
      <String, CodePatchCheckResult>{};
  final Map<String, Object> updateErrors = <String, Object>{};
  final Map<String, Object> checkErrors = <String, Object>{};
  void Function(String track)? onCheck;
  void Function(String track)? onUpdate;

  final List<String> checkedTracks = <String>[];
  final List<String> updateCalls = <String>[];
  var throwOnRead = false;

  @override
  bool get isAvailable => available;

  @override
  Future<int?> readCurrentPatch() async {
    if (throwOnRead) {
      throw const CodePatchException(message: 'read err', reason: 'readFailed');
    }
    return current;
  }

  @override
  Future<int?> readNextPatch() async {
    if (throwOnRead) {
      throw const CodePatchException(message: 'read err', reason: 'readFailed');
    }
    return next;
  }

  @override
  Future<CodePatchCheckResult> checkForUpdate(String track) async {
    checkedTracks.add(track);
    if (checkErrors[track] != null) throw checkErrors[track]!;
    onCheck?.call(track);
    return statuses[track] ?? CodePatchCheckResult.upToDate;
  }

  @override
  Future<void> update(String track) async {
    updateCalls.add(track);
    final err = updateErrors[track];
    if (err != null) throw err;
    onUpdate?.call(track);
  }
}

void main() {
  late Directory tempDir;
  late FakeCodePatchClient client;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('code_patch_coord_test_');
    client = FakeCodePatchClient();
  });

  tearDown(() async {
    if (await tempDir.exists()) await tempDir.delete(recursive: true);
  });

  CodePatchCoordinator makeCoordinator({
    DateTime Function()? now,
    int maxKnownTracks = 16,
    Duration minCheckInterval = const Duration(minutes: 5),
  }) {
    return CodePatchCoordinator(
      client: client,
      directoryProvider: () async => tempDir,
      now: now,
      maxKnownTracks: maxKnownTracks,
      minCheckInterval: minCheckInterval,
    );
  }

  test('unavailable client returns local patch numbers with null state',
      () async {
    client.available = false;
    client.current = 4;
    client.next = 4;
    final outcome = await makeCoordinator().syncDirective(<String, dynamic>{
      'rolloutId': 'r1',
      'track': 'beta',
    });
    expect(outcome.state, isNull);
    expect(outcome.currentPatch, 4);
    expect(outcome.nextPatch, 4);
    expect(outcome.toPatchState(), isNull);
    expect(client.checkedTracks, isEmpty);
  });

  test('download -> restart_required -> cold restart applied flow', () async {
    client.current = null;
    client.next = null;
    client.statuses['beta'] = CodePatchCheckResult.outdated;
    client.onUpdate = (track) {
      expect(track, 'beta');
      client.next = 7;
    };
    final directive = <String, dynamic>{
      'rolloutId': 'rollout-1',
      'track': 'beta',
      'targetPatchNumber': 7,
    };

    final coord = makeCoordinator();
    final first = await coord.syncDirective(directive);
    expect(first.state, 'restart_required');
    expect(first.currentPatch, isNull);
    expect(first.nextPatch, 7);
    expect(first.toPatchState(), <String, dynamic>{
      'rolloutId': 'rollout-1',
      'state': 'restart_required',
    });
    expect(client.updateCalls, ['beta']);

    // Rapid repeat sync is throttled and does not re-check or re-download.
    final second = await coord.syncDirective(directive);
    expect(second.state, 'restart_required');
    expect(client.checkedTracks.where((t) => t == 'beta').length, 1);
    expect(client.updateCalls.length, 1);

    // Simulate cold restart into patch #7.
    client.current = 7;
    client.next = 7;
    client.statuses['beta'] = CodePatchCheckResult.upToDate;
    final restartedCoord = makeCoordinator();
    final afterRestart = await restartedCoord.syncDirective(directive);
    expect(afterRestart.state, 'applied');
    expect(afterRestart.currentPatch, 7);
    expect(afterRestart.toPatchState(), <String, dynamic>{
      'rolloutId': 'rollout-1',
      'state': 'applied',
    });
    // applied is never re-downloaded.
    expect(client.updateCalls, ['beta']);
  });

  test('restartRequired never triggers update()', () async {
    client.current = 3;
    client.next = 5;
    client.statuses['beta'] = CodePatchCheckResult.restartRequired;

    final outcome = await makeCoordinator().syncDirective(<String, dynamic>{
      'rolloutId': 'r-beta',
      'track': 'beta',
      'targetPatchNumber': 5,
    });
    expect(outcome.state, 'restart_required');
    expect(outcome.nextPatch, 5);
    expect(client.updateCalls, isEmpty);
  });

  test(
      'rollback via check (next == null with restartRequired) reports rolled_back',
      () async {
    client.current = 4;
    client.next = 4;
    client.statuses['beta'] = CodePatchCheckResult.restartRequired;
    client.onCheck = (track) {
      if (track == 'beta') {
        // Shorebird uninstalled rolled-back current patch inside check.
        client.next = null;
      }
    };

    final outcome = await makeCoordinator().syncDirective(<String, dynamic>{
      'rolloutId': 'r-beta',
      'track': 'beta',
      'targetPatchNumber': 4,
    });
    expect(outcome.state, 'rolled_back');
    expect(outcome.nextPatch, isNull);
    expect(outcome.toPatchState(), <String, dynamic>{
      'rolloutId': 'r-beta',
      'state': 'rolled_back',
    });
    expect(client.updateCalls, isEmpty);
  });

  test('non-assigned knownTracks are checked for rollback but never updated',
      () async {
    // First assign and download on track alpha.
    client.current = 1;
    client.next = 1;
    client.statuses['alpha'] = CodePatchCheckResult.outdated;
    client.onUpdate = (track) {
      if (track == 'alpha') {
        client.current = 2;
        client.next = 2;
        client.statuses['alpha'] = CodePatchCheckResult.upToDate;
      }
    };
    final coord = makeCoordinator();
    await coord.syncDirective(<String, dynamic>{
      'rolloutId': 'r-alpha',
      'track': 'alpha',
      'targetPatchNumber': 2,
    });
    expect(client.updateCalls, ['alpha']);
    client.updateCalls.clear();

    // Now rollout for alpha ends (directive null): alpha still checked for
    // rollback, and simulated rollback uninstall happens inside check.
    client.statuses['alpha'] = CodePatchCheckResult.restartRequired;
    client.onCheck = (track) {
      if (track == 'alpha') client.next = null;
    };
    client.checkedTracks.clear();

    final afterNull = await makeCoordinator().syncDirective(null);
    expect(client.checkedTracks, containsAll(<String>['stable', 'alpha']));
    expect(client.updateCalls, isEmpty);
    expect(afterNull.state, 'rolled_back');
    expect(afterNull.toPatchState(), isNull);

    // Also when a *different* directive track is active, alpha is never updated.
    client.next = null;
    client.statuses['alpha'] = CodePatchCheckResult.outdated;
    await makeCoordinator().syncDirective(<String, dynamic>{
      'rolloutId': 'r-beta',
      'track': 'beta',
    });
    expect(client.checkedTracks, contains('alpha'));
    expect(client.updateCalls, isEmpty);
  });

  test('5-minute throttle skips checks, force and track change bypass it',
      () async {
    var clock = DateTime.utc(2026, 1, 1, 12);
    client.statuses['beta'] = CodePatchCheckResult.upToDate;
    client.statuses['canary'] = CodePatchCheckResult.upToDate;
    final coord = makeCoordinator(now: () => clock);

    await coord
        .syncDirective(<String, dynamic>{'rolloutId': 'r1', 'track': 'beta'});
    final afterFirst = client.checkedTracks.length;
    expect(client.checkedTracks.where((t) => t == 'beta').length, 1);
    expect(afterFirst, greaterThan(0));

    clock = clock.add(const Duration(minutes: 2));
    await coord
        .syncDirective(<String, dynamic>{'rolloutId': 'r1', 'track': 'beta'});
    expect(client.checkedTracks.length, afterFirst,
        reason: 'No checks at all should run inside the 5-minute window');

    // Changing directive track bypasses minCheckInterval.
    await coord
        .syncDirective(<String, dynamic>{'rolloutId': 'r2', 'track': 'canary'});
    final afterCanary = client.checkedTracks.length;
    expect(afterCanary, greaterThan(afterFirst));
    expect(client.checkedTracks, contains('canary'));

    // Force bypasses throttle without track change.
    await coord.syncDirective(
      <String, dynamic>{'rolloutId': 'r2', 'track': 'canary'},
      force: true,
    );
    final afterForce = client.checkedTracks.length;
    expect(afterForce, greaterThan(afterCanary));

    // Inside interval again: throttled.
    await coord
        .syncDirective(<String, dynamic>{'rolloutId': 'r2', 'track': 'canary'});
    expect(client.checkedTracks.length, afterForce);

    // Once >=5 minutes since lastAttemptAt, checks run automatically.
    clock = clock.add(const Duration(minutes: 5, seconds: 1));
    await coord
        .syncDirective(<String, dynamic>{'rolloutId': 'r2', 'track': 'canary'});
    expect(client.checkedTracks.length, greaterThan(afterForce));
  });

  test('failed download respects retry throttle unless force or track change',
      () async {
    var clock = DateTime.utc(2026, 1, 1, 12);
    client.statuses['beta'] = CodePatchCheckResult.outdated;
    client.updateErrors['beta'] = const CodePatchException(
      message: 'network down',
      reason: 'downloadFailed',
    );
    final coord = makeCoordinator(now: () => clock);
    final directive = <String, dynamic>{'rolloutId': 'r1', 'track': 'beta'};

    final first = await coord.syncDirective(directive);
    expect(first.state, 'failed');
    expect(first.errorCode, 'downloadFailed');
    expect(first.toPatchState(), <String, dynamic>{
      'rolloutId': 'r1',
      'state': 'failed',
      'errorCode': 'downloadFailed',
    });
    expect(client.updateCalls, ['beta']);

    // Immediate retry is throttled.
    final second = await coord.syncDirective(directive);
    expect(second.state, 'failed');
    expect(client.updateCalls, ['beta']);

    // After minCheckInterval, retries again.
    clock = clock.add(const Duration(minutes: 5, seconds: 1));
    client.updateErrors.remove('beta');
    client.onUpdate = (track) => client.next = 9;
    final third = await coord.syncDirective(directive);
    expect(client.updateCalls.length, 2);
    expect(third.state, 'restart_required');
  });

  test('noUpdate from update() is treated like upToDate (not a failure)',
      () async {
    client.current = 5;
    client.next = 5;
    client.statuses['stable'] = CodePatchCheckResult.outdated;
    client.updateErrors['stable'] = const CodePatchException(
      message: 'already latest',
      reason: 'noUpdate',
    );
    final outcome = await makeCoordinator().syncDirective(<String, dynamic>{
      'rolloutId': 'r1',
      'track': 'stable',
    });
    expect(outcome.state, 'up_to_date');
    expect(outcome.errorCode, isNull);
  });

  test(
      'state file persists knownTracks, lastAttemptAt and assignedTrack with LRU cap',
      () async {
    final coord = makeCoordinator(maxKnownTracks: 3);
    final tracks = <String>['t1', 't2', 't3', 't4'];
    for (var i = 0; i < tracks.length; i++) {
      await coord.syncDirective(<String, dynamic>{
        'rolloutId': 'r$i',
        'track': tracks[i],
      });
    }
    final file = File('${tempDir.path}/code_patch_state.json');
    expect(await file.exists(), isTrue);
    final json = jsonDecode(await file.readAsString()) as Map<String, dynamic>;
    final known = (json['knownTracks'] as List).cast<String>();
    expect(known.length, lessThanOrEqualTo(3));
    expect(known, contains('stable'));
    expect(known, contains('t4'));
    expect(json['assignedTrack'], 't4');
    final lastAttempt = DateTime.tryParse(json['lastAttemptAt'] as String);
    expect(lastAttempt, isNotNull);
    expect(lastAttempt!.isUtc, isTrue);

    // Corrupt file is tolerated without throwing.
    await file.writeAsString('{not valid json');
    final recovered = await makeCoordinator().syncDirective(null);
    expect(recovered.currentPatch, client.current);
  });

  test('unsafe track is rejected without calling Shorebird', () async {
    final outcome = await makeCoordinator().syncDirective(<String, dynamic>{
      'rolloutId': 'bad-track-rollout',
      'track': 'evil; rm -rf',
    });
    expect(outcome.state, 'failed');
    expect(outcome.errorCode, 'invalidTrack');
    expect(outcome.toPatchState(), <String, dynamic>{
      'rolloutId': 'bad-track-rollout',
      'state': 'failed',
      'errorCode': 'invalidTrack',
    });
    expect(client.checkedTracks, isEmpty);
    expect(client.updateCalls, isEmpty);
  });

  test('unavailable status and read failures are handled gracefully', () async {
    client.statuses['beta'] = CodePatchCheckResult.unavailable;
    final coord = makeCoordinator();
    final unavail = await coord.syncDirective(<String, dynamic>{
      'rolloutId': 'r1',
      'track': 'beta',
    });
    expect(unavail.state, isNull);
    expect(unavail.toPatchState(), isNull);

    client.throwOnRead = true;
    final readFail = await makeCoordinator().syncDirective(<String, dynamic>{
      'rolloutId': 'r1',
      'track': 'beta',
    });
    expect(readFail.state, 'failed');
    expect(readFail.errorCode, 'readFailed');

    final hb = await coord.heartbeatInfo();
    expect(hb.containsKey('currentPatch'), isTrue);
    expect(hb.containsKey('nextPatch'), isTrue);
  });
}
