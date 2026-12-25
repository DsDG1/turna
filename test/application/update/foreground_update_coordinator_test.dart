import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/update/foreground_update_coordinator.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/domain/repositories/i_credential_store.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/command_delivery_store.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/release_downloader.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_sync_client.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

const String _kKeyId = 'fg-test-key';
const String _kSha =
    '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef';
const String _kCmdA = 'cmd-000000000001';
const String _kCmdB = 'cmd-000000000002';
const String _kTarget = 'cmd-target-000001';
const String _kCancel = 'cmd-cancel-000001';

final DateTime _t0 = DateTime.utc(2026, 12, 10, 12);

int _defaultBuild50() => 50;

Map<String, dynamic> _strMap(Object? value) {
  if (value is! Map) throw StateError('Expected map, got $value');
  final out = <String, dynamic>{};
  for (final entry in value.entries) {
    if (entry.key is String) out[entry.key as String] = entry.value;
  }
  return out;
}

class _FakeCredentialStore implements ICredentialStore {
  final Map<String, String> values = <String, String>{};

  @override
  bool get isPersistent => true;

  @override
  Future<void> delete(String id) async {
    values.remove(id);
  }

  @override
  Future<void> deleteAll() async {
    values.clear();
  }

  @override
  Future<String?> read(String id) async => values[id];

  @override
  Future<void> write(String id, String value) async {
    values[id] = value;
  }
}

class _FakeEngine extends UpdateEngine {
  _FakeEngine({
    required super.store,
    required super.channelConfig,
    required super.downloader,
    required super.verifier,
  }) : super(
          handlers: const <UpdateArtifactHandler>[],
          urlPolicy: const UpdateUrlPolicy(allowInsecureHttp: true),
        );

  Object? checkTargetError;
  Object? downloadError;
  UpdateCheckOutcome checkOutcome = UpdateCheckOutcome.available;
  String? checkMessage;
  void Function(
          UpdateDownloadProgress? onProgress, bool Function()? shouldCancel)?
      onDownloadProgress;
  Future<UpdateReleaseRef> Function(
          UpdateDownloadProgress? onProgress, bool Function()? shouldCancel)?
      downloadHandler;

  final List<int> checkTargetIds = <int>[];
  final List<String> checkTargetShas = <String>[];
  final List<ReleaseChannel> checkTargetChannels = <ReleaseChannel>[];
  int downloadCalls = 0;
  int legacyCheckCalls = 0;
  UpdateReleaseRef? lastStagedRef;
  bool? lastShouldCancelValue;

  @override
  Future<UpdateCheckResult> checkTarget({
    required int releaseId,
    required String manifestSha256,
    required ReleaseChannel channel,
  }) async {
    checkTargetIds.add(releaseId);
    checkTargetShas.add(manifestSha256);
    checkTargetChannels.add(channel);
    final err = checkTargetError;
    if (err != null) throw err;
    final ref = UpdateReleaseRef(channel: channel, releaseId: releaseId);
    if (checkOutcome == UpdateCheckOutcome.available) {
      return UpdateCheckResult(
        outcome: UpdateCheckOutcome.available,
        release: ref,
      );
    }
    return UpdateCheckResult(
      outcome: checkOutcome,
      release: ref,
      message: checkMessage,
    );
  }

  @override
  Future<UpdateReleaseRef> downloadAndStage({
    UpdateDownloadProgress? onProgress,
    bool Function()? shouldCancel,
  }) async {
    downloadCalls++;
    lastShouldCancelValue = shouldCancel?.call();
    final err = downloadError;
    if (err != null) throw err;
    final custom = downloadHandler;
    if (custom != null) return custom(onProgress, shouldCancel);
    onDownloadProgress?.call(onProgress, shouldCancel);
    onProgress?.call(50, 100);
    final ref = lastStagedRef ??
        UpdateReleaseRef(
          channel: checkTargetChannels.isNotEmpty
              ? checkTargetChannels.last
              : ReleaseChannel.dev,
          releaseId: checkTargetIds.isNotEmpty ? checkTargetIds.last : 0,
        );
    lastStagedRef = ref;
    return ref;
  }

  @override
  Future<UpdateCheckResult> check({
    bool force = false,
    Duration? minimumInterval,
  }) async {
    legacyCheckCalls++;
    return const UpdateCheckResult(outcome: UpdateCheckOutcome.upToDate);
  }
}

class _TestUpdateController extends UpdateController {
  _TestUpdateController({
    required super.engine,
    required super.store,
    required super.configStore,
    required super.activityGate,
  });

  bool busyFlag = false;

  @override
  bool get isBusy => busyFlag || super.isBusy;
}

class _ReceiptsCall {
  _ReceiptsCall({
    required this.reports,
    this.codePatchState,
    this.nativeUpdateState,
    this.currentPatch,
    this.nextPatch,
    this.channel,
  });

  final List<Map<String, dynamic>> reports;
  final Map<String, dynamic>? codePatchState;
  final Map<String, dynamic>? nativeUpdateState;
  final int? currentPatch;
  final int? nextPatch;
  final ReleaseChannel? channel;
}

class _FakeSyncClient extends UpdateSyncClient {
  _FakeSyncClient({
    required super.httpClient,
    required super.channelConfig,
    required super.prefs,
  }) : super(credentialStore: _FakeCredentialStore());

  final List<Map<String, dynamic>> syncBodies = <Map<String, dynamic>>[];
  final List<ReleaseChannel?> syncChannels = <ReleaseChannel?>[];
  final List<_ReceiptsCall> receiptsCalls = <_ReceiptsCall>[];
  final List<Object> queuedSyncOutcomes = <Object>[];
  final List<Object> queuedReceiptErrors = <Object>[];

  bool ackReceipts = true;
  int maxConcurrentSync = 0;
  int _activeSync = 0;

  @override
  Future<Map<String, dynamic>> sync(
    Map<String, dynamic> body, {
    ReleaseChannel? channel,
  }) async {
    syncBodies.add(_strMap(jsonDecode(jsonEncode(body))));
    syncChannels.add(channel);
    _activeSync++;
    if (_activeSync > maxConcurrentSync) maxConcurrentSync = _activeSync;
    try {
      if (queuedSyncOutcomes.isNotEmpty) {
        final outcome = queuedSyncOutcomes.removeAt(0);
        if (outcome is Future<Map<String, dynamic>>) {
          return await outcome;
        }
        if (outcome is Map<String, dynamic>) return outcome;
        throw outcome;
      }
      return <String, dynamic>{'commands': <Object?>[]};
    } finally {
      _activeSync--;
    }
  }

  @override
  Future<List<String>> postReceipts({
    List<Map<String, dynamic>> reports = const <Map<String, dynamic>>[],
    Map<String, dynamic>? codePatchState,
    Map<String, dynamic>? nativeUpdateState,
    int? currentPatch,
    int? nextPatch,
    ReleaseChannel? channel,
  }) async {
    receiptsCalls.add(
      _ReceiptsCall(
        reports: <Map<String, dynamic>>[
          for (final r in reports) Map<String, dynamic>.from(r),
        ],
        codePatchState: codePatchState == null
            ? null
            : Map<String, dynamic>.from(codePatchState),
        nativeUpdateState: nativeUpdateState == null
            ? null
            : Map<String, dynamic>.from(nativeUpdateState),
        currentPatch: currentPatch,
        nextPatch: nextPatch,
        channel: channel,
      ),
    );
    if (queuedReceiptErrors.isNotEmpty) {
      throw queuedReceiptErrors.removeAt(0);
    }
    if (!ackReceipts) return const <String>[];
    return <String>[
      for (final r in reports)
        if (r['receiptId'] is String) r['receiptId'] as String,
    ];
  }

  List<Map<String, dynamic>> get allPostedReports => <Map<String, dynamic>>[
        for (final c in receiptsCalls) ...c.reports,
      ];
}

class _ManualTimer implements Timer {
  _ManualTimer(this.duration, this.onTick);

  final Duration duration;
  final void Function() onTick;
  bool canceled = false;
  bool fired = false;

  @override
  bool get isActive => !canceled && !fired;

  @override
  int get tick => fired ? 1 : 0;

  @override
  void cancel() => canceled = true;

  void fire() {
    if (!isActive) return;
    fired = true;
    onTick();
  }
}

class _Ed25519TestSigner {
  _Ed25519TestSigner(List<int> seedBytes)
      : _seed = Uint8List.fromList(seedBytes) {
    final h = crypto.sha512.convert(_seed).bytes;
    final scalarBytes = List<int>.from(h.sublist(0, 32));
    scalarBytes[0] &= 248;
    scalarBytes[31] &= 63;
    scalarBytes[31] |= 64;
    _scalar = _fromLe(scalarBytes);
    _prefix = h.sublist(32, 64);
    _publicKey = _encodePoint(_mul(_scalar, _base));
  }

  final Uint8List _seed;
  late final BigInt _scalar;
  late final List<int> _prefix;
  late final Uint8List _publicKey;

  Uint8List get publicKey => Uint8List.fromList(_publicKey);

  static final BigInt _q = (BigInt.one << 255) - BigInt.from(19);
  static final BigInt _l = (BigInt.one << 252) +
      BigInt.parse('27742317777372353535851937790883648493');
  static final BigInt _d =
      (BigInt.from(-121665) * _inv(BigInt.from(121666))) % _q;
  static final BigInt _bx = BigInt.parse(
    '15112221349535400772501151409588531511454012693041857206046113283949847762202',
  );
  static final BigInt _by = (BigInt.from(4) * _inv(BigInt.from(5))) % _q;

  late final (BigInt, BigInt, BigInt, BigInt) _base = (
    _bx,
    _by,
    BigInt.one,
    (_bx * _by) % _q,
  );

  static BigInt _inv(BigInt a) => a.modPow(_q - BigInt.from(2), _q);

  static BigInt _fromLe(List<int> bytes) {
    var result = BigInt.zero;
    for (var i = bytes.length - 1; i >= 0; i--) {
      result = (result << 8) | BigInt.from(bytes[i]);
    }
    return result;
  }

  static Uint8List _toLe(BigInt value, int length) {
    final out = Uint8List(length);
    var v = value;
    for (var i = 0; i < length; i++) {
      out[i] = (v & BigInt.from(0xff)).toInt();
      v = v >> 8;
    }
    return out;
  }

  (BigInt, BigInt, BigInt, BigInt) _add(
    (BigInt, BigInt, BigInt, BigInt) p,
    (BigInt, BigInt, BigInt, BigInt) q,
  ) {
    final a = ((p.$2 - p.$1) * (q.$2 - q.$1)) % _q;
    final b = ((p.$2 + p.$1) * (q.$2 + q.$1)) % _q;
    final c = (BigInt.from(2) * _d * p.$4 * q.$4) % _q;
    final d = (BigInt.from(2) * p.$3 * q.$3) % _q;
    final e = b - a;
    final f = d - c;
    final g = d + c;
    final h = b + a;
    return ((e * f) % _q, (g * h) % _q, (f * g) % _q, (e * h) % _q);
  }

  (BigInt, BigInt, BigInt, BigInt) _mul(
    BigInt k,
    (BigInt, BigInt, BigInt, BigInt) point,
  ) {
    var result = (BigInt.zero, BigInt.one, BigInt.one, BigInt.zero);
    var addend = point;
    var scalar = k;
    while (scalar > BigInt.zero) {
      if (scalar.isOdd) result = _add(result, addend);
      addend = _add(addend, addend);
      scalar = scalar >> 1;
    }
    return result;
  }

  Uint8List _encodePoint((BigInt, BigInt, BigInt, BigInt) p) {
    final zInv = _inv(p.$3);
    final x = (p.$1 * zInv) % _q;
    final y = (p.$2 * zInv) % _q;
    final out = _toLe(y, 32);
    out[31] |= (x.isOdd ? 1 : 0) << 7;
    return out;
  }

  Uint8List sign(List<int> message) {
    final r =
        _fromLe(crypto.sha512.convert(<int>[..._prefix, ...message]).bytes) %
            _l;
    final rBytes = _encodePoint(_mul(r, _base));
    final k = _fromLe(
          crypto.sha512
              .convert(<int>[...rBytes, ..._publicKey, ...message]).bytes,
        ) %
        _l;
    final s = (r + k * _scalar) % _l;
    return Uint8List.fromList(<int>[...rBytes, ..._toLe(s, 32)]);
  }

  Map<String, dynamic> commandEnvelope(
    String keyId,
    Map<String, dynamic> payload,
  ) {
    final payloadBytes = utf8.encode(jsonEncode(payload));
    final sig = sign(payloadBytes);
    return <String, dynamic>{
      'format': 'turna-signed-command/1',
      'keyId': keyId,
      'alg': 'ed25519',
      'payload': base64Url.encode(payloadBytes).replaceAll('=', ''),
      'sig': base64Url.encode(sig).replaceAll('=', ''),
    };
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  final signer = _Ed25519TestSigner(
    List<int>.generate(32, (i) => (i * 7 + 13) & 0xff),
  );
  final verifier = ReleaseSignatureVerifier(
    UpdatePublicKeys(<String, Uint8List>{_kKeyId: signer.publicKey}),
  );

  late Directory sandbox;
  late AppPrefs prefs;
  late UpdateChannelConfigStore channelConfig;
  late UpdateStore updateStore;
  late CommandDeliveryStore deliveryStore;
  late _FakeEngine engine;
  late _TestUpdateController controller;
  late _FakeSyncClient syncClient;
  late http.Client httpClient;
  late DateTime clock;
  late int activeReleaseId;
  late List<ForegroundUpdateCoordinator> coordinators;
  late List<UpdateController> controllers;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('fg-coord-test-');
    SharedPreferences.setMockInitialValues(<String, Object>{
      LocalStateKeys.updateChannel: ReleaseChannel.dev.id,
      LocalStateKeys.updateDeviceId: 'testdevice01',
      LocalStateKeys.updateAutoApply: true,
    });
    debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
    debugResetStreamingSharedPreferencesInstance();
    prefs = AppPrefs(await StreamingSharedPreferences.instance);
    channelConfig = UpdateChannelConfigStore(
      prefs,
      endpoints: const UpdateEndpoints(
        dev: 'https://dev.example.com/updates',
        prod: 'https://updates.example.com/updates',
      ),
    );
    updateStore = UpdateStore(
      root: Directory('${sandbox.path}/turna_updates'),
      contentUpdatesRoot: Directory('${sandbox.path}/content_updates'),
    );
    deliveryStore = CommandDeliveryStore(
      rootDir: Directory('${sandbox.path}/delivery'),
    );
    httpClient = MockClient((req) async => http.Response('{}', 404));
    engine = _FakeEngine(
      store: updateStore,
      channelConfig: channelConfig,
      downloader: ReleaseDownloader(
        client: httpClient,
        urlPolicy: const UpdateUrlPolicy(allowInsecureHttp: true),
      ),
      verifier: verifier,
    );
    controller = _TestUpdateController(
      engine: engine,
      store: updateStore,
      configStore: channelConfig,
      activityGate: StudyActivityGate(),
    );
    syncClient = _FakeSyncClient(
      httpClient: httpClient,
      channelConfig: channelConfig,
      prefs: prefs,
    );
    clock = _t0;
    activeReleaseId = 100;
    coordinators = <ForegroundUpdateCoordinator>[];
    controllers = <UpdateController>[controller];
  });

  tearDown(() async {
    for (final c in coordinators.reversed.toList()) {
      c.dispose();
    }
    for (final c in controllers.reversed.toList()) {
      c.dispose();
    }
    httpClient.close();
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  void disposeEarly(ForegroundUpdateCoordinator c) {
    if (coordinators.remove(c)) c.dispose();
  }

  Map<String, dynamic> applyPayload({
    String commandId = _kCmdA,
    int seq = 1,
    int releaseId = 101,
    String channel = 'dev',
    String manifestSha256 = _kSha,
    int minRuntimeSchema = 0,
    int? minBuild,
    List<String>? requires,
    DateTime? issuedAt,
    DateTime? notBefore,
    DateTime? expiresAt,
  }) {
    final issued =
        (issuedAt ?? _t0.subtract(const Duration(minutes: 5))).toUtc();
    final nb = (notBefore ?? issued).toUtc();
    final exp = (expiresAt ?? _t0.add(const Duration(hours: 1))).toUtc();
    return <String, dynamic>{
      'format': 'turna-command/1',
      'commandId': commandId,
      'rolloutId': 'rollout-$commandId',
      'scopeKey': 'content:main',
      'seq': seq,
      'channel': channel,
      'action': 'applyRelease',
      'issuedAt': issued.toIso8601String(),
      'notBefore': nb.toIso8601String(),
      'expiresAt': exp.toIso8601String(),
      'minRuntimeSchema': minRuntimeSchema,
      if (minBuild != null) 'minBuild': minBuild,
      if (requires != null) 'requires': requires,
      'releaseId': releaseId,
      'manifestSha256': manifestSha256,
    };
  }

  Map<String, dynamic> cancelPayload({
    String commandId = _kCancel,
    required String targetCommandId,
    int seq = 2,
    String channel = 'dev',
  }) {
    return <String, dynamic>{
      'format': 'turna-command/1',
      'commandId': commandId,
      'rolloutId': 'rollout-$commandId',
      'scopeKey': 'content:main',
      'seq': seq,
      'channel': channel,
      'action': 'cancelPending',
      'issuedAt': _t0.subtract(const Duration(minutes: 1)).toIso8601String(),
      'notBefore': _t0.subtract(const Duration(minutes: 1)).toIso8601String(),
      'expiresAt': _t0.add(const Duration(hours: 1)).toIso8601String(),
      'minRuntimeSchema': 0,
      'targetCommandId': targetCommandId,
    };
  }

  Map<String, dynamic> envOf(Map<String, dynamic> payload, {String? keyId}) =>
      signer.commandEnvelope(keyId ?? _kKeyId, payload);

  ForegroundUpdateCoordinator buildCoordinator({
    CommandDeliveryStore? store,
    _FakeSyncClient? sync,
    ApplyStagedFn? applyStagedOverride,
    int? Function()? activeReleaseIdOverride,
    int Function()? currentBuildNumber,
    bool omitBuildNumberProvider = false,
    CodePatchDirectiveHandler? codePatchHandler,
    PatchHeartbeatProvider? patchHeartbeatProvider,
    NativeDirectiveHandler? nativeDirectiveHandler,
    NativeStatusProvider? nativeStatusProvider,
    Map<String, String> Function()? bundledCoursesProvider,
    Map<String, String> Function()? tagsProvider,
    String Function()? appVersionProvider,
    String Function()? releaseVersionProvider,
    String? Function()? platformProvider,
    int? Function()? sdkIntProvider,
    Set<String> Function()? capabilitiesProvider,
    int Function()? runtimeSchemaProvider,
    Future<bool> Function()? manualPollFallback,
    bool enableLegacyManifestPoll = false,
    Duration debounce = const Duration(seconds: 3),
    Duration coldStartDebounce = const Duration(milliseconds: 500),
    Duration roundSoftBudget = const Duration(seconds: 12),
    UpdateTimerFactory? timerFactory,
  }) {
    final c = ForegroundUpdateCoordinator(
      engine: engine,
      controller: controller,
      verifier: verifier,
      store: store ?? deliveryStore,
      syncClient: sync ?? syncClient,
      channelConfig: channelConfig,
      applyStagedOverride: applyStagedOverride ??
          ({required updateChannelMeta, required background}) async {
            final ref = engine.lastStagedRef;
            if (ref != null) activeReleaseId = ref.releaseId;
            return UpdateApplyRefreshResult(
              applied: true,
              release: ref,
            );
          },
      activeReleaseIdOverride: activeReleaseIdOverride ?? () => activeReleaseId,
      currentBuildNumber: omitBuildNumberProvider
          ? null
          : (currentBuildNumber ?? _defaultBuild50),
      codePatchHandler: codePatchHandler,
      patchHeartbeatProvider: patchHeartbeatProvider,
      nativeDirectiveHandler: nativeDirectiveHandler,
      nativeStatusProvider: nativeStatusProvider,
      bundledCoursesProvider: bundledCoursesProvider,
      tagsProvider: tagsProvider,
      appVersionProvider: appVersionProvider,
      releaseVersionProvider: releaseVersionProvider,
      platformProvider: platformProvider,
      sdkIntProvider: sdkIntProvider,
      capabilitiesProvider: capabilitiesProvider,
      runtimeSchemaProvider: runtimeSchemaProvider,
      manualPollFallback: manualPollFallback,
      enableLegacyManifestPoll: enableLegacyManifestPoll,
      debounce: debounce,
      coldStartDebounce: coldStartDebounce,
      roundSoftBudget: roundSoftBudget,
      now: () => clock,
      timerFactory: timerFactory,
      random: Random(42),
    );
    coordinators.add(c);
    return c;
  }

  void enqueueCommands(List<Object?> envelopes,
      {int? nextPollAfterSec, List<String>? ackIds}) {
    syncClient.queuedSyncOutcomes.add(<String, dynamic>{
      'serverTime': _t0.toIso8601String(),
      if (nextPollAfterSec != null) 'nextPollAfterSec': nextPollAfterSec,
      if (ackIds != null) 'serverAckReceiptIds': ackIds,
      'commands': envelopes,
    });
  }

  group('happy path and sync body', () {
    test(
        'applyRelease applies, persists lastSeq, completes applied and flushes',
        () async {
      final bools = <bool>[];
      final args = <bool>[];
      final c = buildCoordinator(
        appVersionProvider: () => '0.9.1',
        releaseVersionProvider: () => '0.9.1',
        platformProvider: () => 'android',
        sdkIntProvider: () => 34,
        bundledCoursesProvider: () => const {'fr': '3'},
        tagsProvider: () => const {'group': 'beta'},
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          args.add(updateChannelMeta);
          bools.add(background);
          activeReleaseId = 101;
          return UpdateApplyRefreshResult(
            applied: true,
            release: const UpdateReleaseRef(
              channel: ReleaseChannel.dev,
              releaseId: 101,
            ),
          );
        },
      );

      enqueueCommands(
        [envOf(applyPayload(commandId: _kCmdA, seq: 7, releaseId: 101))],
        nextPollAfterSec: 120,
      );
      await c.syncNow();

      expect(args, [false]);
      expect(bools, [true]);
      expect(engine.checkTargetIds, [101]);
      expect(engine.checkTargetShas, [_kSha]);
      expect(engine.checkTargetChannels, [ReleaseChannel.dev]);
      expect(engine.downloadCalls, 1);

      expect(syncClient.syncBodies, hasLength(1));
      final body = syncClient.syncBodies.single;
      expect(body['appVersion'], '0.9.1');
      expect(body['releaseVersion'], '0.9.1');
      expect(body['buildNumber'], '50');
      expect(body['platform'], 'android');
      expect(body['sdkInt'], 34);
      expect(body['channel'], 'dev');
      expect(body['activeReleaseId'], 100);
      expect(body['bundledCourses'], {'fr': '3'});
      expect(body['tags'], {'group': 'beta'});
      expect(body['runtimeSchema'], 1);
      final caps = (body['capabilities'] as List).whereType<String>().toList();
      expect(caps, isNotEmpty);
      expect(caps, equals(<String>[...caps]..sort()));
      expect(body['commandStates'], isA<Map>());
      expect(body['receipts'], isA<List>());

      final snap = await deliveryStore.read();
      expect(snap.lastSeqByChannel['dev'], 7);
      expect(snap.inFlightCommandId, isNull);
      final entry = snap.processed[_kCmdA];
      expect(entry, isNotNull);
      expect(entry!.state, 'applied');
      expect(entry.isTerminal, isTrue);
      final receipt = entry.receipt!;
      expect(receipt['state'], 'applied');
      expect(receipt['terminal'], isTrue);
      expect(receipt['toReleaseId'], 101);
      expect(receipt['fromReleaseId'], 100);
      expect(receipt['manifestSha256'], _kSha);
      expect(receipt['progress'], 100);
      expect(receipt['receiptId'], isA<String>());

      // Terminal receipt was uploaded and acked out of the outbox.
      final terminalUploads = syncClient.allPostedReports
          .where((r) => r['state'] == 'applied')
          .toList();
      expect(terminalUploads, isNotEmpty);
      expect(terminalUploads.last['receiptId'], receipt['receiptId']);
      expect(snap.outboxReceipts, isEmpty);

      expect(c.isRunning, isFalse);
      expect(c.lastSyncAt, _t0);
      expect(c.lastErrorMessage, isNull);
      expect(c.nextPollAfterSec, 120);
    });

    test(
        'nextPollAfterSec is clamped to 30..86400 and outbox receipts sent '
        'up to 50 per sync while serverAckReceiptIds prunes them', () async {
      for (var i = 0; i < 55; i++) {
        await deliveryStore.enqueueReceipt(<String, dynamic>{
          'receiptId': 'r-$i',
          'commandId': 'cmd-preexisting-000$i',
          'state': 'applied',
        });
      }
      syncClient.ackReceipts = false;
      final c = buildCoordinator();
      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'nextPollAfterSec': 10,
        'serverAckReceiptIds': ['r-0', 'r-1', 'not-present'],
        'commands': <Object?>[],
      });
      await c.syncNow();

      final sent = syncClient.syncBodies.single['receipts'] as List;
      expect(sent, hasLength(50));
      expect(_strMap(sent.first)['receiptId'], 'r-0');
      expect(c.nextPollAfterSec, 30);

      var snap = await deliveryStore.read();
      final remainingIds =
          snap.outboxReceipts.map((r) => r['receiptId']).toSet();
      expect(remainingIds.contains('r-0'), isFalse);
      expect(remainingIds.contains('r-1'), isFalse);
      expect(remainingIds.contains('r-2'), isTrue);
      expect(snap.outboxReceipts, hasLength(53));

      syncClient.ackReceipts = true;
      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'nextPollAfterSec': 999999,
        'commands': <Object?>[],
      });
      await c.syncNow();
      expect(c.nextPollAfterSec, 86400);
      snap = await deliveryStore.read();
      expect(snap.outboxReceipts.length, lessThan(53));
    });
  });

  group('signature, window, channel and device prechecks', () {
    test('invalid signature or tampered payload is skipped without apply',
        () async {
      var applyCalls = 0;
      final c = buildCoordinator(
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          applyCalls++;
          return const UpdateApplyRefreshResult(applied: true);
        },
      );

      final badKeyEnv = envOf(applyPayload(), keyId: 'unknown-key');
      final wrongSigner = _Ed25519TestSigner(
        List<int>.generate(32, (i) => (i * 3 + 1) & 0xff),
      );
      final wrongSigEnv = wrongSigner.commandEnvelope(_kKeyId, applyPayload());
      final tampered = envOf(applyPayload());
      final payloadB64 = tampered['payload'] as String;
      final padded = payloadB64 + ('=' * ((4 - payloadB64.length % 4) % 4));
      final rawPayload = base64Url.decode(padded);
      rawPayload[rawPayload.length - 2] ^= 0x01;
      final tamperedEnv = <String, dynamic>{
        ...tampered,
        'payload': base64Url.encode(rawPayload).replaceAll('=', ''),
      };

      enqueueCommands([
        badKeyEnv,
        wrongSigEnv,
        tamperedEnv,
        'not-an-envelope',
        12345,
      ]);
      await c.syncNow();

      expect(engine.checkTargetIds, isEmpty);
      expect(engine.downloadCalls, 0);
      expect(applyCalls, 0);
      final snap = await deliveryStore.read();
      expect(snap.processed, isEmpty);
      expect(snap.inFlightCommandId, isNull);
    });

    test('expired command is rejected before download with expired receipt',
        () async {
      final c = buildCoordinator();
      enqueueCommands([
        envOf(applyPayload(
          expiresAt: _t0.subtract(const Duration(minutes: 10)),
        )),
      ]);
      await c.syncNow();

      expect(engine.checkTargetIds, isEmpty);
      expect(engine.downloadCalls, 0);
      final entry = (await deliveryStore.read()).processed[_kCmdA]!;
      expect(entry.state, 'expired');
      expect(entry.isTerminal, isTrue);
      expect(entry.receipt!['state'], 'expired');
      expect(entry.receipt!['errorCode'], 'expired');
      expect(entry.receipt!['terminal'], isTrue);
    });

    test('notBefore beyond clock skew reports not_yet_valid reason code',
        () async {
      final c = buildCoordinator();
      enqueueCommands([
        envOf(applyPayload(
          notBefore: _t0.add(const Duration(minutes: 10)),
          expiresAt: _t0.add(const Duration(hours: 2)),
        )),
      ]);
      await c.syncNow();

      final entry = (await deliveryStore.read()).processed[_kCmdA]!;
      expect(entry.state, 'expired');
      expect(entry.receipt!['errorCode'], 'not_yet_valid');
      expect(engine.downloadCalls, 0);
    });

    test('wrong channel is rejected and never downloaded', () async {
      final c = buildCoordinator();
      enqueueCommands([
        envOf(applyPayload(commandId: _kCmdB, seq: 3, channel: 'prod')),
      ]);
      await c.syncNow();

      final snap = await deliveryStore.read();
      final entry = snap.processed[_kCmdB]!;
      expect(entry.state, 'rejected');
      expect(entry.receipt!['errorCode'], 'wrong_channel');
      expect(engine.checkTargetIds, isEmpty);
    });

    test(
        'minBuild, minRuntimeSchema and requires produce incompatible terminal',
        () async {
      final c = buildCoordinator(currentBuildNumber: () => 50);
      final p1 = applyPayload(commandId: _kCmdA, seq: 1, minBuild: 60);
      final p2 = applyPayload(commandId: _kCmdB, seq: 2, minRuntimeSchema: 99);
      final p3 = applyPayload(
          commandId: 'cmd-requires-0001',
          seq: 3,
          requires: const ['surface:nope@1']);
      enqueueCommands([envOf(p1), envOf(p2), envOf(p3)]);
      await c.syncNow();

      final snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'incompatible');
      expect(snap.processed[_kCmdA]!.receipt!['errorCode'], 'min_build');
      expect(snap.processed[_kCmdB]!.state, 'incompatible');
      expect(
          snap.processed[_kCmdB]!.receipt!['errorCode'], 'min_runtime_schema');
      expect(snap.processed['cmd-requires-0001']!.state, 'incompatible');
      expect(snap.processed['cmd-requires-0001']!.receipt!['errorCode'],
          'requires');
      expect(engine.downloadCalls, 0);

      // Unknown currentBuildNumber is fail-closed on minBuild.
      final c2 = buildCoordinator(omitBuildNumberProvider: true);
      enqueueCommands([
        envOf(applyPayload(
          commandId: 'cmd-failclosed-0001',
          seq: 5,
          minBuild: 10,
        )),
      ]);
      await c2.syncNow();
      expect(
        (await deliveryStore.read())
            .processed['cmd-failclosed-0001']!
            .receipt!['errorCode'],
        'min_build',
      );
      expect(engine.downloadCalls, 0);
    });
  });

  group('seq monotonicity and engine failure outcomes', () {
    test(
        'replay seq lower than lastSeq is rejected_replay while equal seq '
        'for a new commandId is allowed', () async {
      final c = buildCoordinator();
      enqueueCommands([envOf(applyPayload(seq: 10, releaseId: 101))]);
      await c.syncNow();
      expect((await deliveryStore.read()).lastSeqByChannel['dev'], 10);
      expect(engine.checkTargetIds, [101]);

      // Different commandId with seq 5 < lastSeq 10 -> rejected_replay.
      enqueueCommands([
        envOf(applyPayload(commandId: _kCmdB, seq: 5, releaseId: 102)),
      ]);
      await c.syncNow();
      final entryB = (await deliveryStore.read()).processed[_kCmdB]!;
      expect(entryB.state, 'rejected');
      expect(entryB.receipt!['errorCode'], 'rejected_replay');
      expect((await deliveryStore.read()).lastSeqByChannel['dev'], 10);
      expect(engine.checkTargetIds, [101]);

      // Same seq == lastSeq for a fresh commandId is permitted.
      enqueueCommands([
        envOf(applyPayload(
            commandId: 'cmd-equal-seq-0001', seq: 10, releaseId: 103)),
      ]);
      await c.syncNow();
      expect(engine.checkTargetIds, [101, 103]);
    });

    test(
        'checkTarget throwing UpdateEngineException reports failed with safe '
        'message and clears inFlight', () async {
      engine.checkTargetError = const UpdateEngineException(
        'SHA mismatch at /data/user/0/com.turna/files/release.json\nstack',
      );
      final c = buildCoordinator();
      enqueueCommands([envOf(applyPayload())]);
      await c.syncNow();

      final snap = await deliveryStore.read();
      final entry = snap.processed[_kCmdA]!;
      expect(entry.state, 'failed');
      expect(snap.inFlightCommandId, isNull);
      expect(snap.lastSeqByChannel['dev'], 1);
      expect(entry.receipt!['errorCode'], 'manifest_rejected');
      final msg = entry.receipt!['errorMessage'] as String;
      expect(msg.contains('/data/'), isFalse);
      expect(msg.contains('\n'), isFalse);
      expect(msg.length, lessThanOrEqualTo(300));
      expect(engine.downloadCalls, 0);
      expect(engine.legacyCheckCalls, 0);
    });

    test(
        'checkTarget outcome incompatible, notConfigured, upToDate mapped '
        'per spec', () async {
      final c = buildCoordinator();
      engine.checkOutcome = UpdateCheckOutcome.incompatible;
      engine.checkMessage = 'min runtime too high';
      enqueueCommands([envOf(applyPayload(commandId: _kCmdA, seq: 1))]);
      await c.syncNow();
      var snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'incompatible');
      expect(snap.processed[_kCmdA]!.receipt!['errorCode'],
          'incompatible_release');

      engine.checkOutcome = UpdateCheckOutcome.notConfigured;
      enqueueCommands([envOf(applyPayload(commandId: _kCmdB, seq: 2))]);
      await c.syncNow();
      snap = await deliveryStore.read();
      expect(snap.processed[_kCmdB]!.state, 'rejected');
      expect(snap.processed[_kCmdB]!.receipt!['errorCode'], 'not_configured');

      engine.checkOutcome = UpdateCheckOutcome.upToDate;
      activeReleaseId = 50;
      enqueueCommands([
        envOf(applyPayload(
            commandId: 'cmd-uptodate-old-01', seq: 3, releaseId: 99)),
      ]);
      await c.syncNow();
      expect(
        (await deliveryStore.read())
            .processed['cmd-uptodate-old-01']!
            .receipt!['errorCode'],
        'release_not_newer',
      );

      activeReleaseId = 77;
      enqueueCommands([
        envOf(applyPayload(
            commandId: 'cmd-uptodate-same-1', seq: 4, releaseId: 77)),
      ]);
      await c.syncNow();
      expect(
        (await deliveryStore.read()).processed['cmd-uptodate-same-1']!.state,
        'applied',
      );
      expect(engine.downloadCalls, 0);
    });

    test(
        'download failure reports failed download_or_stage_failed and '
        'UpdateCancelledException reports canceled', () async {
      final c = buildCoordinator();
      engine.downloadError = const UpdateEngineException('artifact hash bad');
      enqueueCommands([envOf(applyPayload(commandId: _kCmdA, seq: 1))]);
      await c.syncNow();
      var snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'failed');
      expect(snap.processed[_kCmdA]!.receipt!['errorCode'],
          'download_or_stage_failed');
      expect(snap.inFlightCommandId, isNull);

      engine.downloadError = const UpdateCancelledException();
      enqueueCommands([envOf(applyPayload(commandId: _kCmdB, seq: 2))]);
      await c.syncNow();
      snap = await deliveryStore.read();
      expect(snap.processed[_kCmdB]!.state, 'canceled');
      expect(snap.processed[_kCmdB]!.receipt!['state'], 'canceled');
      expect(snap.processed[_kCmdB]!.receipt!['errorCode'], 'canceled');
      expect(snap.inFlightCommandId, isNull);
    });

    test(
        'progress callback throttles receipts and shouldCancel is false '
        'without explicit cancelPending', () async {
      engine.downloadHandler = (onProgress, shouldCancel) async {
        expect(shouldCancel, isNotNull);
        expect(shouldCancel!(), isFalse);
        onProgress?.call(10, 100);
        onProgress?.call(20, 100);
        onProgress?.call(40, 100);
        final ref = UpdateReleaseRef(
          channel: ReleaseChannel.dev,
          releaseId: 101,
        );
        engine.lastStagedRef = ref;
        return ref;
      };
      final c = buildCoordinator();
      enqueueCommands([envOf(applyPayload())]);
      await c.syncNow();
      expect((await deliveryStore.read()).processed[_kCmdA]!.state, 'applied');
    });
  });

  group('dedupe, crash recovery and defer/rollback', () {
    test(
        'already terminal commandId is not re-applied and cached receipt is '
        're-enqueued', () async {
      var applyCalls = 0;
      final c = buildCoordinator(
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          applyCalls++;
          activeReleaseId = 101;
          return const UpdateApplyRefreshResult(
            applied: true,
            release: UpdateReleaseRef(
              channel: ReleaseChannel.dev,
              releaseId: 101,
            ),
          );
        },
      );
      final env = envOf(applyPayload(seq: 1));
      enqueueCommands([env]);
      await c.syncNow();
      expect(applyCalls, 1);
      final firstSnap = await deliveryStore.read();
      final cachedReceiptId =
          firstSnap.processed[_kCmdA]!.receipt!['receiptId'];
      expect(firstSnap.outboxReceipts, isEmpty);

      // Server re-offers identical command; keep outbox unacked to inspect it.
      syncClient.ackReceipts = false;
      enqueueCommands([env]);
      await c.syncNow();
      expect(applyCalls, 1);
      expect(engine.checkTargetIds, [101]);
      final secondSnap = await deliveryStore.read();
      expect(secondSnap.outboxReceipts, hasLength(1));
      expect(secondSnap.outboxReceipts.single['receiptId'], cachedReceiptId);
    });

    test(
        'crash recovery: fresh store and coordinator allow re-entry when '
        'server still offers inFlight command with seq == lastSeq', () async {
      await deliveryStore.beginCommand(
        commandId: _kCmdA,
        channel: 'dev',
        seq: 5,
        payloadSha256: _kSha,
        initialReceipt: <String, dynamic>{
          'receiptId': 'pre-crash-receipt',
          'commandId': _kCmdA,
          'state': 'downloading',
        },
      );
      // Fresh store instance over the same directory simulates process restart.
      final reloadedStore = CommandDeliveryStore(
        rootDir: Directory('${sandbox.path}/delivery'),
      );
      final pre = await reloadedStore.read();
      expect(pre.inFlightCommandId, _kCmdA);
      expect(pre.lastSeqByChannel['dev'], 5);

      final c = buildCoordinator(store: reloadedStore);
      enqueueCommands([envOf(applyPayload(seq: 5))]);
      await c.syncNow();

      final snap = await reloadedStore.read();
      expect(snap.inFlightCommandId, isNull);
      expect(snap.processed[_kCmdA]!.state, 'applied');
      expect(engine.downloadCalls, 1);
    });

    test(
        'crash recovery: activeReleaseId already target reports applied '
        'without downloading or applying', () async {
      await deliveryStore.beginCommand(
        commandId: _kCmdA,
        channel: 'dev',
        seq: 3,
        payloadSha256: _kSha,
      );
      activeReleaseId = 101;
      var applyCalls = 0;
      final c = buildCoordinator(
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          applyCalls++;
          return const UpdateApplyRefreshResult(applied: true);
        },
      );
      enqueueCommands([envOf(applyPayload(seq: 3, releaseId: 101))]);
      await c.syncNow();

      expect(engine.checkTargetIds, isEmpty);
      expect(engine.downloadCalls, 0);
      expect(applyCalls, 0);
      final entry = (await deliveryStore.read()).processed[_kCmdA]!;
      expect(entry.state, 'applied');
      expect(entry.receipt!['toReleaseId'], 101);
      expect((await deliveryStore.read()).inFlightCommandId, isNull);
    });

    test(
        'crash recovery: stale inFlight command NOT offered by server is '
        'cleared as canceled interrupted_superseded', () async {
      await deliveryStore.beginCommand(
        commandId: _kCmdA,
        channel: 'dev',
        seq: 4,
        payloadSha256: _kSha,
      );
      final c = buildCoordinator();
      enqueueCommands(const <Map<String, dynamic>>[]);
      await c.syncNow();

      final snap = await deliveryStore.read();
      expect(snap.inFlightCommandId, isNull);
      expect(snap.processed[_kCmdA]!.state, 'canceled');
      expect(snap.processed[_kCmdA]!.receipt!['errorCode'],
          'interrupted_superseded');
      expect(snap.outboxReceipts, isEmpty); // flushed via postReceipts
      expect(
        syncClient.allPostedReports.any(
          (r) => r['errorCode'] == 'interrupted_superseded',
        ),
        isTrue,
      );
    });

    test(
        'deferred_busy on StateError(update_busy) keeps inFlight non-terminal '
        'with monotonic stateSeq and retries next round', () async {
      var applyAttempts = 0;
      final c = buildCoordinator(
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          applyAttempts++;
          if (applyAttempts == 1) throw StateError('update_busy');
          activeReleaseId = 101;
          return const UpdateApplyRefreshResult(
            applied: true,
            release: UpdateReleaseRef(
              channel: ReleaseChannel.dev,
              releaseId: 101,
            ),
          );
        },
      );
      final env = envOf(applyPayload(seq: 6));
      enqueueCommands([env]);
      await c.syncNow();

      var snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'inFlight');
      expect(snap.processed[_kCmdA]!.isTerminal, isFalse);
      expect(snap.inFlightCommandId, _kCmdA);
      expect(snap.lastSeqByChannel['dev'], 6);

      // Collect deferred_busy receipts from uploaded reports and/or outbox.
      final deferredUploaded = syncClient.allPostedReports
          .where((r) => r['state'] == 'deferred_busy')
          .toList();
      final deferredInOutbox = snap.outboxReceipts
          .where((r) => r['state'] == 'deferred_busy')
          .toList();
      expect(deferredUploaded.length + deferredInOutbox.length, greaterThan(0));
      final firstStateSeq = (deferredUploaded.isNotEmpty
          ? deferredUploaded.first
          : deferredInOutbox.first)['stateSeq'] as int;

      enqueueCommands([env]);
      await c.syncNow();
      snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'applied');
      expect(snap.inFlightCommandId, isNull);
      expect(applyAttempts, 2);

      final appliedStateSeq =
          snap.processed[_kCmdA]!.receipt!['stateSeq'] as int;
      expect(appliedStateSeq, greaterThan(firstStateSeq));
    });

    test(
        'deferred_busy on study-busy result (applied false, deferred true) '
        'retries and applies on next round', () async {
      var calls = 0;
      final c = buildCoordinator(
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          calls++;
          if (calls == 1) {
            return const UpdateApplyRefreshResult(
              applied: false,
              deferred: true,
              message: 'study in progress',
            );
          }
          return const UpdateApplyRefreshResult(applied: true);
        },
      );
      final env = envOf(applyPayload());
      enqueueCommands([env]);
      await c.syncNow();
      var snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'inFlight');
      expect(snap.inFlightCommandId, _kCmdA);

      enqueueCommands([env]);
      await c.syncNow();
      snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'applied');
      expect(snap.inFlightCommandId, isNull);
    });

    test('controller.isBusy defers before checkTarget and retries cleanly',
        () async {
      controller.busyFlag = true;
      final c = buildCoordinator();
      final env = envOf(applyPayload(seq: 4));
      enqueueCommands([env]);
      await c.syncNow();
      expect(engine.checkTargetIds, isEmpty);
      expect(engine.downloadCalls, 0);
      expect((await deliveryStore.read()).processed[_kCmdA]!.state, 'inFlight');
      expect(
        syncClient.allPostedReports.any((r) => r['state'] == 'deferred_busy') ||
            ((await deliveryStore.read()).outboxReceipts.any(
                  (r) => r['state'] == 'deferred_busy',
                )),
        isTrue,
      );

      controller.busyFlag = false;
      enqueueCommands([env]);
      await c.syncNow();
      expect((await deliveryStore.read()).processed[_kCmdA]!.state, 'applied');
    });

    test(
        'UpdateApplyRefreshException maps rolledBack true/false and '
        'nothing_staged maps failed', () async {
      var mode = 0;
      final c = buildCoordinator(
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          if (mode == 0) {
            throw const UpdateApplyRefreshException(
              'refresh failed, rolled back',
              rolledBack: true,
            );
          }
          if (mode == 1) {
            throw const UpdateApplyRefreshException(
              'refresh failed, rollback failed',
              rolledBack: false,
            );
          }
          return const UpdateApplyRefreshResult(
            applied: false,
            deferred: false,
            message: 'nothing staged',
          );
        },
      );

      enqueueCommands([envOf(applyPayload(commandId: _kCmdA, seq: 1))]);
      await c.syncNow();
      var snap = await deliveryStore.read();
      expect(snap.processed[_kCmdA]!.state, 'rolled_back');
      expect(snap.processed[_kCmdA]!.receipt!['state'], 'rolled_back');
      expect(snap.inFlightCommandId, isNull);

      mode = 1;
      enqueueCommands([envOf(applyPayload(commandId: _kCmdB, seq: 2))]);
      await c.syncNow();
      expect((await deliveryStore.read()).processed[_kCmdB]!.state, 'failed');

      mode = 2;
      enqueueCommands([
        envOf(applyPayload(commandId: 'cmd-nothing-staged1', seq: 3)),
      ]);
      await c.syncNow();
      snap = await deliveryStore.read();
      expect(snap.processed['cmd-nothing-staged1']!.state, 'failed');
      expect(snap.processed['cmd-nothing-staged1']!.receipt!['errorCode'],
          'nothing_staged');
    });
  });

  group('cancelPending commands', () {
    test(
        'cancel on unapplied target writes canceled tombstone that blocks '
        'subsequent applyRelease for target', () async {
      final c = buildCoordinator();
      enqueueCommands([
        envOf(cancelPayload(targetCommandId: _kTarget, seq: 2)),
      ]);
      await c.syncNow();

      var snap = await deliveryStore.read();
      expect(snap.processed[_kTarget]!.state, 'canceled');
      expect(snap.processed[_kTarget]!.isTerminal, isTrue);
      expect(
          snap.processed[_kTarget]!.receipt!['errorCode'], 'canceledByCommand');
      expect(snap.processed[_kTarget]!.receipt!['state'], 'canceled');
      expect(snap.processed[_kCancel]!.state, 'applied');
      expect(snap.inFlightCommandId, isNull);
      expect(snap.lastSeqByChannel['dev'], 2);

      // Now server offers applyRelease for the canceled target commandId.
      syncClient.ackReceipts = false;
      enqueueCommands([
        envOf(applyPayload(commandId: _kTarget, seq: 1, releaseId: 555)),
      ]);
      await c.syncNow();

      expect(engine.checkTargetIds, isEmpty);
      expect(engine.downloadCalls, 0);
      snap = await deliveryStore.read();
      expect(snap.processed[_kTarget]!.state, 'canceled');
      expect(snap.outboxReceipts, isNotEmpty);
    });

    test('cancel clears inFlightCommandId when targeting in-flight command',
        () async {
      await deliveryStore.beginCommand(
        commandId: _kTarget,
        channel: 'dev',
        seq: 1,
        payloadSha256: _kSha,
      );
      final c = buildCoordinator();
      enqueueCommands([
        envOf(cancelPayload(targetCommandId: _kTarget, seq: 2)),
      ]);
      await c.syncNow();

      final snap = await deliveryStore.read();
      expect(snap.inFlightCommandId, isNull);
      expect(snap.processed[_kTarget]!.state, 'canceled');
      expect(snap.processed[_kCancel]!.state, 'applied');
    });

    test(
        'cancel of already applied target reports already_applied and keeps '
        'target applied', () async {
      await deliveryStore.completeCommand(
        commandId: _kTarget,
        channel: 'dev',
        seq: 1,
        state: 'applied',
        terminalReceipt: <String, dynamic>{
          'receiptId': 'target-applied-r',
          'commandId': _kTarget,
          'state': 'applied',
          'terminal': true,
        },
      );
      final c = buildCoordinator();
      enqueueCommands([
        envOf(cancelPayload(targetCommandId: _kTarget, seq: 2)),
      ]);
      await c.syncNow();

      final snap = await deliveryStore.read();
      expect(snap.processed[_kTarget]!.state, 'applied');
      expect(snap.processed[_kCancel]!.state, 'applied');
      expect(snap.processed[_kCancel]!.receipt!['errorMessage'],
          'already_applied');
      expect(engine.downloadCalls, 0);
    });
  });

  group('sync failure and outbox retention', () {
    test(
        '401 sync failure keeps outbox, sets safe error, does not crash and '
        'recovers on next success', () async {
      await deliveryStore.enqueueReceipt(<String, dynamic>{
        'receiptId': 'keep-me-1',
        'commandId': _kCmdA,
        'state': 'applied',
      });
      final c = buildCoordinator();

      syncClient.queuedSyncOutcomes.add(
        const UpdateSyncException(
          'HTTP 401 unauthorized Bearer secret /var/secret/token',
          statusCode: 401,
        ),
      );
      await c.syncNow();
      expect(c.lastErrorMessage, 'sync_failed_401');
      expect(c.lastErrorMessage!.contains('secret'), isFalse);
      expect(c.lastErrorMessage!.contains('/'), isFalse);
      expect(c.lastSyncAt, isNull);
      expect(c.isRunning, isFalse);
      var snap = await deliveryStore.read();
      expect(snap.outboxReceipts.map((r) => r['receiptId']),
          contains('keep-me-1'));

      syncClient.queuedSyncOutcomes.add(
        Exception('socket closed /tmp/private.sock'),
      );
      await c.syncNow();
      expect(c.lastErrorMessage, 'sync_failed');
      snap = await deliveryStore.read();
      expect(snap.outboxReceipts.map((r) => r['receiptId']),
          contains('keep-me-1'));

      // Recovery: server acks keep-me-1 via serverAckReceiptIds.
      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'commands': <Object?>[],
        'serverAckReceiptIds': ['keep-me-1'],
      });
      await c.syncNow();
      expect(c.lastErrorMessage, isNull);
      expect(c.lastSyncAt, _t0);
      expect((await deliveryStore.read()).outboxReceipts, isEmpty);
    });

    test('postReceipts failure during flush retains outbox for next round',
        () async {
      await deliveryStore.enqueueReceipt(<String, dynamic>{
        'receiptId': 'r-flush-retry',
        'commandId': _kCmdA,
        'state': 'applied',
      });
      syncClient.queuedReceiptErrors.add(
        const UpdateSyncException('network down'),
      );
      final c = buildCoordinator();
      enqueueCommands(const <Map<String, dynamic>>[]);
      await c.syncNow();
      expect((await deliveryStore.read()).outboxReceipts, hasLength(1));

      enqueueCommands(const <Map<String, dynamic>>[]);
      await c.syncNow();
      expect((await deliveryStore.read()).outboxReceipts, isEmpty);
    });
  });

  group('codePatch and nativeUpdate hooks', () {
    test(
        'directives passed to handlers, getters updated, combined status '
        'posted via one postReceipts with heartbeat', () async {
      final cpSeen = <Map<String, dynamic>?>[];
      final nativeSeen = <Map<String, dynamic>?>[];
      var statusCalls = 0;

      final c = buildCoordinator(
        patchHeartbeatProvider: () async => <String, int?>{
          'currentPatch': 4,
          'nextPatch': null,
        },
        codePatchHandler: (directive) async {
          cpSeen.add(directive);
          if (directive == null) return null;
          return <String, dynamic>{
            'rolloutId': directive['rolloutId'],
            'state': 'restart_required',
          };
        },
        nativeDirectiveHandler: (directive) async {
          nativeSeen.add(directive);
        },
        nativeStatusProvider: () {
          statusCalls++;
          if (statusCalls > 1) return null;
          return <String, dynamic>{
            'rolloutId': 'nat-rollout-1',
            'state': 'ready_to_install',
          };
        },
      );

      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'commands': <Object?>[],
        'codePatch': <String, dynamic>{
          'rolloutId': 'cp-rollout-1',
          'track': 'track-a',
          'targetPatchNumber': 5,
        },
        'nativeUpdate': <String, dynamic>{
          'rolloutId': 'nat-rollout-1',
          'mode': 'apk',
        },
      });
      await c.syncNow();

      expect(cpSeen, hasLength(1));
      expect(cpSeen.single!['rolloutId'], 'cp-rollout-1');
      expect(c.lastCodePatchDirective!['track'], 'track-a');
      expect(nativeSeen, hasLength(1));
      expect(nativeSeen.single!['rolloutId'], 'nat-rollout-1');
      expect(c.lastNativeDirective!['mode'], 'apk');

      expect(syncClient.syncBodies.single['currentPatch'], 4);

      final cpCalls = syncClient.receiptsCalls
          .where((call) => call.codePatchState != null)
          .toList();
      expect(cpCalls, hasLength(1));
      final combined = cpCalls.single;
      expect(combined.codePatchState!['state'], 'restart_required');
      expect(combined.nativeUpdateState, isNotNull);
      expect(combined.nativeUpdateState!['state'], 'ready_to_install');
      expect(combined.currentPatch, 4);

      // Round 2: directives become null; handlers receive null to clear state.
      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'commands': <Object?>[],
        'codePatch': null,
        'nativeUpdate': null,
      });
      await c.syncNow();
      expect(cpSeen, hasLength(2));
      expect(cpSeen.last, isNull);
      expect(c.lastCodePatchDirective, isNull);
      expect(nativeSeen.last, isNull);
      expect(c.lastNativeDirective, isNull);
    });

    test(
        'codePatchHandler throwing reports handlerError failure state and '
        'does not block content apply', () async {
      Map<String, dynamic>? postedCp;
      final c = buildCoordinator(
        codePatchHandler: (directive) async {
          throw StateError('shorebird bridge missing');
        },
      );
      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'codePatch': <String, dynamic>{'rolloutId': 'cp-rollout-9'},
        'commands': <Object?>[envOf(applyPayload())],
      });
      await c.syncNow();

      for (final call in syncClient.receiptsCalls) {
        if (call.codePatchState != null) postedCp = call.codePatchState;
      }
      expect(postedCp, isNotNull);
      expect(postedCp!['rolloutId'], 'cp-rollout-9');
      expect(postedCp['state'], 'failed');
      expect(postedCp['errorCode'], 'handlerError');
      expect((await deliveryStore.read()).processed[_kCmdA]!.state, 'applied');
    });

    test(
        'failed postReceipts of patch state keeps state cached and resends '
        'in next sync body', () async {
      final c = buildCoordinator(
        codePatchHandler: (directive) async => <String, dynamic>{
          'rolloutId': 'cp-rollout-2',
          'state': 'applied',
        },
      );
      syncClient.queuedReceiptErrors.add(
        const UpdateSyncException('receipts 503', statusCode: 503),
      );
      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'codePatch': <String, dynamic>{'rolloutId': 'cp-rollout-2'},
        'commands': <Object?>[],
      });
      await c.syncNow();
      // Outbox was empty so the only receipts call was the codePatch upload.
      expect(syncClient.receiptsCalls, hasLength(1));
      expect(syncClient.syncBodies.last.containsKey('codePatchState'), isFalse);

      // Next round sync body carries cached codePatchState from prior round.
      enqueueCommands(const <Map<String, dynamic>>[]);
      await c.syncNow();
      expect(syncClient.syncBodies.last['codePatchState'],
          <String, dynamic>{'rolloutId': 'cp-rollout-2', 'state': 'applied'});
    });
  });

  group('lifecycle, timers, single-flight and soft budget', () {
    test(
        'onAppPaused cancels pending debounce timer so paused app starts no '
        'rounds; periodic timer polls while foreground', () async {
      final timers = <_ManualTimer>[];
      final c = buildCoordinator(
        debounce: const Duration(seconds: 3),
        coldStartDebounce: const Duration(milliseconds: 500),
        timerFactory: (duration, onTick) {
          final t = _ManualTimer(duration, onTick);
          timers.add(t);
          return t;
        },
      );

      c.onStartupReady();
      expect(timers.last.duration, const Duration(milliseconds: 500));
      final coldTimer = timers.last;

      c.onAppResumed();
      expect(coldTimer.isActive, isFalse);
      expect(timers.last.duration, const Duration(seconds: 3));
      final debounceTimer = timers.last;

      c.onAppPaused();
      expect(debounceTimer.isActive, isFalse);
      // Even a racing tick after cancellation must not run while paused.
      debounceTimer.fire();
      await Future<void>.delayed(Duration.zero);
      expect(syncClient.syncBodies, isEmpty);
      expect(c.isRunning, isFalse);

      // syncNow while paused without force queues rather than starting.
      await c.syncNow();
      expect(syncClient.syncBodies, isEmpty);

      // Resume schedules debounce again; firing it runs one round and then
      // schedules a periodic foreground poll timer.
      syncClient.queuedSyncOutcomes.add(<String, dynamic>{
        'commands': <Object?>[],
        'nextPollAfterSec': 45,
      });
      c.onAppResumed();
      expect(timers.last.isActive, isTrue);
      final timerCountBeforeFire = timers.length;
      timers.last.fire();
      await _pumpUntil(() => syncClient.syncBodies.length == 1);
      await _pumpUntil(
          () => timers.length > timerCountBeforeFire && !c.isRunning);
      expect(syncClient.syncBodies, hasLength(1));
      expect(c.nextPollAfterSec, 45);
      final periodic = timers.last;
      expect(periodic.duration, const Duration(seconds: 45));

      c.onAppPaused();
      expect(periodic.isActive, isFalse);
    });

    test(
        'real timers: onStartupReady/onAppResumed debounce coalesces rounds '
        'and pause cancels pending work', () async {
      final c = buildCoordinator(
        coldStartDebounce: const Duration(milliseconds: 20),
        debounce: const Duration(milliseconds: 40),
      );
      c.onStartupReady();
      c.onAppResumed();
      c.onAppResumed();
      await Future<void>.delayed(const Duration(milliseconds: 120));
      expect(syncClient.syncBodies, hasLength(1));

      c.onAppResumed();
      c.onAppPaused();
      await Future<void>.delayed(const Duration(milliseconds: 90));
      expect(syncClient.syncBodies, hasLength(1));
    });

    test(
        'single-flight: triggers during running round only mark dirty and '
        'run one follow-up after current round finishes', () async {
      final timers = <_ManualTimer>[];
      final c = buildCoordinator(
        debounce: const Duration(seconds: 2),
        timerFactory: (duration, onTick) {
          final t = _ManualTimer(duration, onTick);
          timers.add(t);
          return t;
        },
      );

      final blocking = Completer<Map<String, dynamic>>();
      syncClient.queuedSyncOutcomes.add(blocking.future);

      final run1 = c.syncNow();
      await _pumpUntil(() => syncClient.syncBodies.length == 1);
      expect(c.isRunning, isTrue);

      // Additional triggers while round 1 is running must not start sync #2.
      unawaited(c.syncNow());
      c.onAppResumed();
      await Future<void>.delayed(const Duration(milliseconds: 10));
      expect(syncClient.syncBodies, hasLength(1));

      blocking.complete(<String, dynamic>{'commands': <Object?>[]});
      await run1;
      // Dirty follow-up is scheduled via the debounce timer.
      expect(c.isRunning, isFalse);
      expect(syncClient.syncBodies, hasLength(1));
      expect(timers.any((t) => t.isActive), isTrue);

      // Fire scheduled timer(s) -> exactly one follow-up round runs.
      for (final t in timers) {
        if (t.isActive) t.fire();
      }
      await _pumpUntil(() => syncClient.syncBodies.length >= 2);
      await _pumpUntil(() => !c.isRunning);
      expect(syncClient.syncBodies, hasLength(2));
      expect(syncClient.maxConcurrentSync, 1);
    });

    test('dirty follow-up does not run while paused after onAppPaused',
        () async {
      final timers = <_ManualTimer>[];
      final blocking = Completer<Map<String, dynamic>>();
      final c = buildCoordinator(
        debounce: const Duration(seconds: 2),
        timerFactory: (duration, onTick) {
          final t = _ManualTimer(duration, onTick);
          timers.add(t);
          return t;
        },
      );
      syncClient.queuedSyncOutcomes.add(blocking.future);
      unawaited(c.syncNow());
      await _pumpUntil(() => syncClient.syncBodies.isNotEmpty);

      // Trigger dirty flag while round 1 in flight, then pause before release.
      c.onAppResumed();
      c.onAppPaused();
      blocking.complete(<String, dynamic>{'commands': <Object?>[]});
      await _pumpUntil(() => !c.isRunning);
      await Future<void>.delayed(const Duration(milliseconds: 20));
      expect(syncClient.syncBodies, hasLength(1));
      expect(timers.any((t) => t.isActive), isFalse);
    });

    test(
        'soft budget bounds syncNow caller wait without killing slow apply '
        'transaction or releasing single-flight lock', () async {
      final applyGate = Completer<void>();
      var applyFinished = false;
      final c = buildCoordinator(
        roundSoftBudget: const Duration(milliseconds: 40),
        debounce: const Duration(milliseconds: 10),
        applyStagedOverride: (
            {required updateChannelMeta, required background}) async {
          await applyGate.future;
          applyFinished = true;
          return const UpdateApplyRefreshResult(applied: true);
        },
      );
      enqueueCommands([envOf(applyPayload())]);

      final watch = Stopwatch()..start();
      await c.syncNow();
      final callerElapsed = watch.elapsedMilliseconds;
      expect(callerElapsed, lessThan(500));
      // Apply is still blocked on gate: coordinator is still running single-flight.
      expect(applyFinished, isFalse);
      expect(c.isRunning, isTrue);

      // Trigger while apply is running -> must not start a second round.
      c.onAppResumed();
      await Future<void>.delayed(const Duration(milliseconds: 30));
      expect(syncClient.syncBodies, hasLength(1));
      expect(engine.checkTargetIds, [101]);

      applyGate.complete();
      await _pumpUntil(() => applyFinished);
      await _pumpUntil(() => !c.isRunning);
      expect((await deliveryStore.read()).processed[_kCmdA]!.state, 'applied');
    });

    test(
        'soft budget timeout on hung sync sets sync_failed and recovers '
        'without overlapping rounds', () async {
      final never = Completer<Map<String, dynamic>>();
      syncClient.queuedSyncOutcomes.add(never.future);
      final c = buildCoordinator(
        roundSoftBudget: const Duration(milliseconds: 40),
      );
      await c.syncNow();
      // syncNow may return on its own soft budget before the round's sync
      // timeout handler settles the error state under load.
      await _pumpUntil(() => !c.isRunning);
      expect(c.lastErrorMessage, 'sync_failed');
      expect(c.isRunning, isFalse);

      // Late completion of abandoned future does not crash or apply anything.
      never.complete(<String, dynamic>{
        'commands': <Object?>[envOf(applyPayload())],
      });
      await Future<void>.delayed(const Duration(milliseconds: 20));
      expect(engine.downloadCalls, 0);
      expect((await deliveryStore.read()).processed, isEmpty);
    });

    test('dispose cancels timers, sets disposed and prevents further rounds',
        () async {
      final timers = <_ManualTimer>[];
      final c = buildCoordinator(
        timerFactory: (duration, onTick) {
          final t = _ManualTimer(duration, onTick);
          timers.add(t);
          return t;
        },
      );
      c.onStartupReady();
      final pendingTimer = timers.last;
      expect(pendingTimer.isActive, isTrue);

      disposeEarly(c);
      expect(pendingTimer.isActive, isFalse);
      c.onStartupReady();
      c.onAppResumed();
      await c.syncNow();
      pendingTimer.fire();
      await Future<void>.delayed(Duration.zero);
      expect(syncClient.syncBodies, isEmpty);
    });

    test('null endpoint schedules no timers and skips syncNow quietly',
        () async {
      await channelConfig.saveChannel(ReleaseChannel.staging);
      final timers = <_ManualTimer>[];
      final c = buildCoordinator(
        timerFactory: (duration, onTick) {
          final t = _ManualTimer(duration, onTick);
          timers.add(t);
          return t;
        },
      );

      c.onStartupReady();
      c.onAppResumed();
      expect(timers, isEmpty);
      expect(c.isRunning, isFalse);

      await c.syncNow(force: true);
      expect(syncClient.syncBodies, isEmpty);
      expect(c.lastErrorMessage, isNull);
      expect(timers, isEmpty);
      c.onAppPaused();
    });

    test('SyncNotConfiguredException from sync is a quiet non-error skip',
        () async {
      syncClient.queuedSyncOutcomes
          .add(const SyncNotConfiguredException('no endpoint'));
      final c = buildCoordinator();
      await c.syncNow(force: true);
      expect(c.lastErrorMessage, isNull);
      expect(c.isRunning, isFalse);
      c.onAppPaused();
    });

    test(
        'legacy manifest poll is disabled by default and throttled when '
        'enabled with manualPollFallback on non-dev channel', () async {
      await channelConfig.saveChannel(ReleaseChannel.prod);
      final defaultC = buildCoordinator();
      enqueueCommands(const <Map<String, dynamic>>[]);
      await defaultC.syncNow();
      expect(engine.legacyCheckCalls, 0);

      var fallbackCalls = 0;
      final optInC = buildCoordinator(
        enableLegacyManifestPoll: true,
        manualPollFallback: () async {
          fallbackCalls++;
          return true;
        },
      );
      enqueueCommands(const <Map<String, dynamic>>[]);
      await optInC.syncNow();
      enqueueCommands(const <Map<String, dynamic>>[]);
      await optInC.syncNow();
      expect(fallbackCalls, 1);
      expect(engine.legacyCheckCalls, 0);
    });
  });
}

Future<void> _pumpUntil(bool Function() condition) async {
  for (var i = 0; i < 200; i++) {
    if (condition()) return;
    await Future<void>.delayed(const Duration(milliseconds: 2));
  }
}
