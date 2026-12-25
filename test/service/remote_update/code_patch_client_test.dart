import 'package:flutter_test/flutter_test.dart';
import 'package:shorebird_code_push/shorebird_code_push.dart';
import 'package:turna/service/remote_update/code_patch_client.dart';

class FakeShorebirdUpdater implements ShorebirdUpdater {
  bool isAvailableValue = true;
  int? currentPatch;
  int? nextPatch;
  UpdateStatus checkResult = UpdateStatus.upToDate;
  Object? checkError;
  Object? updateError;
  Object? readError;

  final List<String> checkedTracks = <String>[];
  final List<String> updatedTracks = <String>[];
  var readCurrentCalls = 0;

  @override
  bool get isAvailable => isAvailableValue;

  @override
  Future<Patch?> readCurrentPatch() async {
    readCurrentCalls++;
    if (readError != null) throw readError!;
    final n = currentPatch;
    return n == null ? null : Patch(number: n);
  }

  @override
  Future<Patch?> readNextPatch() async {
    if (readError != null) throw readError!;
    final n = nextPatch;
    return n == null ? null : Patch(number: n);
  }

  @override
  Future<UpdateStatus> checkForUpdate({UpdateTrack? track}) async {
    final name = track?.name ?? 'stable';
    checkedTracks.add(name);
    if (checkError != null) throw checkError!;
    return checkResult;
  }

  @override
  Future<void> update({UpdateTrack? track}) async {
    final name = track?.name ?? 'stable';
    updatedTracks.add(name);
    if (updateError != null) throw updateError!;
  }
}

void main() {
  group('ShorebirdCodePatchClient', () {
    test('unsupported platform is unavailable without touching updater',
        () async {
      final fake = FakeShorebirdUpdater();
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => false,
      );
      expect(client.isAvailable, isFalse);
      expect(await client.checkForUpdate('stable'),
          CodePatchCheckResult.unavailable);
      expect(await client.readCurrentPatch(), isNull);
      expect(await client.readNextPatch(), isNull);
      await client.update('stable');
      expect(fake.checkedTracks, isEmpty);
      expect(fake.updatedTracks, isEmpty);
      expect(fake.readCurrentCalls, 0);
    });

    test('updaterFactory throwing yields unavailable client', () async {
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => throw StateError('no ffi'),
        platformSupported: () => true,
      );
      expect(client.isAvailable, isFalse);
      expect(await client.checkForUpdate('stable'),
          CodePatchCheckResult.unavailable);
      expect(await client.readCurrentPatch(), isNull);
    });

    test('maps all UpdateStatus values and passes track name', () async {
      final fake = FakeShorebirdUpdater();
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => true,
      );
      final pairs = <UpdateStatus, CodePatchCheckResult>{
        UpdateStatus.upToDate: CodePatchCheckResult.upToDate,
        UpdateStatus.outdated: CodePatchCheckResult.outdated,
        UpdateStatus.restartRequired: CodePatchCheckResult.restartRequired,
        UpdateStatus.unavailable: CodePatchCheckResult.unavailable,
      };
      for (final entry in pairs.entries) {
        fake.checkResult = entry.key;
        final result = await client.checkForUpdate('my-track_1.x');
        expect(result, entry.value);
      }
      expect(fake.checkedTracks, List.filled(4, 'my-track_1.x'));
    });

    test('readCurrentPatch and readNextPatch return numbers or null', () async {
      final fake = FakeShorebirdUpdater()
        ..currentPatch = 3
        ..nextPatch = 5;
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => true,
      );
      expect(await client.readCurrentPatch(), 3);
      expect(await client.readNextPatch(), 5);

      fake.currentPatch = null;
      fake.nextPatch = null;
      expect(await client.readCurrentPatch(), isNull);
      expect(await client.readNextPatch(), isNull);
    });

    test('ReadPatchException mapped to CodePatchException readFailed',
        () async {
      final fake = FakeShorebirdUpdater()
        ..readError = const ReadPatchException(message: 'patch io failed');
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => true,
      );
      expect(
        () => client.readCurrentPatch(),
        throwsA(
          isA<CodePatchException>()
              .having((e) => e.reason, 'reason', 'readFailed')
              .having((e) => e.message, 'message', 'patch io failed'),
        ),
      );
      expect(
        () => client.readNextPatch(),
        throwsA(isA<CodePatchException>()
            .having((e) => e.reason, 'reason', 'readFailed')),
      );
    });

    test('update passes track and maps UpdateException reasons', () async {
      final fake = FakeShorebirdUpdater();
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => true,
      );

      await client.update('canary');
      expect(fake.updatedTracks, ['canary']);

      for (final reason in UpdateFailureReason.values) {
        fake.updateError =
            UpdateException(message: 'failed detail', reason: reason);
        expect(
          () => client.update('canary'),
          throwsA(
            isA<CodePatchException>()
                .having((e) => e.reason, 'reason', reason.name)
                .having((e) => e.message, 'message', 'failed detail'),
          ),
        );
      }
    });

    test(
        'unknown update error becomes CodePatchException reason unknown and truncated',
        () async {
      final fake = FakeShorebirdUpdater()..updateError = Exception('x' * 500);
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => true,
      );
      expect(
        () => client.update('stable'),
        throwsA(
          isA<CodePatchException>()
              .having((e) => e.reason, 'reason', 'unknown')
              .having((e) => e.message.length <= 200, 'short message', isTrue),
        ),
      );
    });

    test('checkForUpdate wraps unexpected errors in CodePatchException',
        () async {
      final fake = FakeShorebirdUpdater()
        ..checkError = StateError('native boom');
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => true,
      );
      expect(
        () => client.checkForUpdate('stable'),
        throwsA(isA<CodePatchException>()
            .having((e) => e.reason, 'reason', 'unknown')),
      );
    });

    test('invalid track strings throw ArgumentError', () async {
      final fake = FakeShorebirdUpdater();
      final client = ShorebirdCodePatchClient(
        updaterFactory: () => fake,
        platformSupported: () => true,
      );
      for (final bad in <String>[
        '',
        'a b',
        '../bad',
        'a' * 129,
        'bad\nline',
        'a/b'
      ]) {
        expect(() => client.checkForUpdate(bad), throwsA(isA<ArgumentError>()));
        expect(() => client.update(bad), throwsA(isA<ArgumentError>()));
      }
      expect(fake.checkedTracks, isEmpty);
      expect(fake.updatedTracks, isEmpty);
    });
  });

  test('UnavailableCodePatchClient always reports unavailable', () async {
    const client = UnavailableCodePatchClient();
    expect(client.isAvailable, isFalse);
    expect(await client.readCurrentPatch(), isNull);
    expect(await client.readNextPatch(), isNull);
    expect(await client.checkForUpdate('stable'),
        CodePatchCheckResult.unavailable);
    await client.update('stable');
  });
}
