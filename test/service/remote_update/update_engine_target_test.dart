import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:path/path.dart' as p;
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/locator.dart' show AppPrefs;
import 'package:turna/service/remote_update/config_artifact_handler.dart';
import 'package:turna/service/remote_update/course_artifact_handler.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/release_downloader.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

import '../../helpers/update_fixtures.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  HttpOverrides.global = null;

  final signer = _Ed25519TestSigner(
    Uint8List.fromList(List<int>.generate(32, (i) => (i * 7 + 13) & 0xff)),
  );
  const keyId = 'command-test';
  final keys = UpdatePublicKeys({keyId: signer.publicKey});

  late Directory sandbox;
  late HttpServer server;
  late Map<String, List<int>> served;
  late Map<String, List<String?>> ifNoneMatches;
  late List<String> requestedPaths;
  late UpdateStore store;
  late AppPrefs prefs;
  late http.Client client;

  UpdateChannelConfigStore makeConfig({String? devEndpoint}) {
    return UpdateChannelConfigStore(
      prefs,
      endpoints: UpdateEndpoints(
        dev: devEndpoint ?? 'http://127.0.0.1:${server.port}',
        devEditingEnabled: false,
      ),
    );
  }

  UpdateEngine makeEngine({
    UpdateChannelConfigStore? configStore,
    int Function()? currentBuildNumber,
  }) {
    final policy = UpdateUrlPolicy(allowInsecureHttp: true);
    return UpdateEngine(
      store: store,
      channelConfig: configStore ?? makeConfig(),
      downloader: ReleaseDownloader(client: client, urlPolicy: policy),
      verifier: ReleaseSignatureVerifier(keys),
      handlers: [
        CourseArtifactHandler(
          store: store,
          bundledVersion: (_) async => (index: 3, expressions: 1),
        ),
        ConfigArtifactHandler(),
      ],
      capabilities: UpdateCapabilities.shell,
      urlPolicy: policy,
      currentBuildNumber: currentBuildNumber,
    );
  }

  List<int> signedEnvelopeBytes(Map<String, dynamic> manifest) =>
      signer.envelopeBytes(keyId, utf8.encode(jsonEncode(manifest)));

  Map<String, dynamic> manifestJson({
    int releaseId = 101,
    String channel = 'dev',
    int? minBuild,
    List<Map<String, dynamic>>? artifacts,
  }) {
    return <String, dynamic>{
      'format': kReleaseManifestFormat,
      'channel': channel,
      'releaseId': releaseId,
      'issuedAt': '2026-12-01T00:00:00Z',
      'notes': 'target test',
      'minShell': <String, dynamic>{
        'runtimeSchema': 1,
        if (minBuild != null) 'minBuild': minBuild,
      },
      'artifacts': artifacts ??
          [
            {
              'kind': 'config',
              'id': 'sample',
              'version': 1,
              'url': '/config-sample.json',
              'sha256': crypto.sha256
                  .convert(served['/config-sample.json']!)
                  .toString(),
              'sizeBytes': served['/config-sample.json']!.length,
            },
          ],
    };
  }

  Future<Map<String, dynamic>> configArtifact(
    String id,
    List<int> configBytes,
  ) async {
    return <String, dynamic>{
      'kind': 'config',
      'id': id,
      'version': 1,
      'url': '/config-$id.json',
      'sha256': crypto.sha256.convert(configBytes).toString(),
      'sizeBytes': configBytes.length,
    };
  }

  String pathFor(int releaseId, {String channel = 'dev'}) =>
      '/$channel/releases/$releaseId/release.json';

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('update-target-test-');
    served = <String, List<int>>{};
    ifNoneMatches = <String, List<String?>>{};
    requestedPaths = <String>[];
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((request) async {
      final path = request.uri.path;
      requestedPaths.add(path);
      ifNoneMatches
          .putIfAbsent(path, () => <String?>[])
          .add(request.headers.value(HttpHeaders.ifNoneMatchHeader));
      final body = served[path];
      if (body == null) {
        request.response.statusCode = HttpStatus.notFound;
      } else {
        request.response.headers.set(HttpHeaders.etagHeader, '"etag-$path"');
        request.response.contentLength = body.length;
        request.response.add(body);
      }
      await request.response.close();
    });
    prefs = await createUpdateTestPrefs(port: server.port);
    store = createUpdateStore(sandbox);
    client = http.Client();
    served['/config-sample.json'] =
        await loadUpdateFixture('config-sample.json');
    served['/course-v1.zip'] = await loadUpdateFixture('course-v1.zip');
  });

  tearDown(() async {
    client.close();
    await server.close(force: true);
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  Future<void> seedChannelState({
    Map<String, String> etags = const {'dev': '"channel-etag"'},
    int lastSeen = 0,
  }) async {
    final state = await store.loadState();
    final lastSeenMap = Map<String, int>.from(state.lastSeenReleaseIdByChannel);
    if (lastSeen > 0) lastSeenMap['dev'] = lastSeen;
    await store.saveState(
      UpdateState(
        active: state.active,
        lastKnownGood: state.lastKnownGood,
        lastSeenReleaseIdByChannel: lastSeenMap,
        etagByChannel: etags,
        lastCheckAt: DateTime.utc(2026, 1, 1, 12),
      ),
    );
  }

  test(
      'checkTarget requests immutable URL without If-None-Match and leaves '
      'channel meta untouched', () async {
    await seedChannelState();
    final bytes = signedEnvelopeBytes(manifestJson(releaseId: 101));
    served[pathFor(101)] = bytes;
    final hash = crypto.sha256.convert(bytes).toString();
    final engine = makeEngine();

    final result = await engine.checkTarget(
      releaseId: 101,
      manifestSha256: hash.toUpperCase(),
      channel: ReleaseChannel.dev,
    );
    expect(result.outcome, UpdateCheckOutcome.available);
    expect(result.release?.releaseId, 101);
    expect(engine.pendingManifest?.releaseId, 101);
    expect(ifNoneMatches[pathFor(101)], [isNull]);

    final ref = await engine.downloadAndStage();
    expect(ref.releaseId, 101);
    final applied = await engine.applyStaged(
      updateChannelPointerMeta: false,
    );
    expect(applied.applied, isTrue);
    final state = await store.loadState();
    expect(state.active,
        const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 101));
    expect(state.lastSeenFor(ReleaseChannel.dev), 101);
    expect(state.etagFor(ReleaseChannel.dev), '"channel-etag"');
    expect(state.lastCheckAt, DateTime.utc(2026, 1, 1, 12));

    // Replay of the same target is upToDate and does not re-populate pending.
    final replay = await engine.checkTarget(
      releaseId: 101,
      manifestSha256: hash,
      channel: ReleaseChannel.dev,
    );
    expect(replay.outcome, UpdateCheckOutcome.upToDate);
  });

  test('applyStaged default updates channel meta', () async {
    await seedChannelState(etags: {'dev': '"old-etag"'}, lastSeen: 1);
    final engine = makeEngine();
    final bytes = signedEnvelopeBytes(manifestJson(releaseId: 102));
    served[pathFor(102)] = bytes;
    final hash = crypto.sha256.convert(bytes).toString();
    await engine.checkTarget(
      releaseId: 102,
      manifestSha256: hash,
      channel: ReleaseChannel.dev,
    );
    await engine.downloadAndStage();
    await engine.applyStaged();
    final state = await store.loadState();
    expect(state.lastCheckAt, isNot(DateTime.utc(2026, 1, 1, 12)));
    expect(state.lastSeenFor(ReleaseChannel.dev), 102);
  });

  test('checkTarget returns notConfigured when endpoint missing', () async {
    final config = UpdateChannelConfigStore(
      prefs,
      endpoints: const UpdateEndpoints(devEditingEnabled: false),
    );
    final engine = makeEngine(configStore: config);
    final result = await engine.checkTarget(
      releaseId: 101,
      manifestSha256: 'a' * 64,
      channel: ReleaseChannel.prod,
    );
    expect(result.outcome, UpdateCheckOutcome.notConfigured);
    expect(requestedPaths, isEmpty);
  });

  test(
      'checkTarget verifies sha256 before signature and does not clobber '
      'pending manifest on mismatch', () async {
    final engine = makeEngine();
    final firstBytes = signedEnvelopeBytes(manifestJson(releaseId: 50));
    served[pathFor(50)] = firstBytes;
    final firstHash = crypto.sha256.convert(firstBytes).toString();
    final first = await engine.checkTarget(
      releaseId: 50,
      manifestSha256: firstHash,
      channel: ReleaseChannel.dev,
    );
    expect(first.outcome, UpdateCheckOutcome.available);

    // Valid signature but wrong hash in command: rejected by SHA-256.
    final secondBytes = signedEnvelopeBytes(manifestJson(releaseId: 101));
    served[pathFor(101)] = secondBytes;
    final wrongHash = crypto.sha256.convert(utf8.encode('other')).toString();
    await expectLater(
      engine.checkTarget(
        releaseId: 101,
        manifestSha256: wrongHash,
        channel: ReleaseChannel.dev,
      ),
      throwsA(
        isA<UpdateEngineException>().having(
          (e) => e.message,
          'message',
          contains('SHA-256'),
        ),
      ),
    );
    expect(engine.pendingManifest?.releaseId, 50);

    // Matching hash but bad signature: rejected by signature check.
    final envelope = parseSignedReleaseEnvelope(secondBytes);
    final badSig = Uint8List.fromList(envelope.signature);
    badSig[0] ^= 0x01;
    final badEnvelope = jsonEncode(<String, dynamic>{
      'format': envelope.format,
      'keyId': envelope.keyId,
      'alg': envelope.algorithm,
      'payload': base64UrlEncode(envelope.payloadBytes).replaceAll('=', ''),
      'sig': base64UrlEncode(badSig).replaceAll('=', ''),
    });
    served[pathFor(101)] = utf8.encode(badEnvelope);
    final badHash = crypto.sha256.convert(utf8.encode(badEnvelope)).toString();
    await expectLater(
      engine.checkTarget(
        releaseId: 101,
        manifestSha256: badHash,
        channel: ReleaseChannel.dev,
      ),
      throwsA(
        isA<UpdateEngineException>().having(
          (e) => e.message,
          'message',
          contains('签名'),
        ),
      ),
    );
    expect(engine.pendingManifest?.releaseId, 50);
  });

  test('checkTarget rejects releaseId and channel mismatch', () async {
    final engine = makeEngine();
    final wrongRelease = signedEnvelopeBytes(manifestJson(releaseId: 105));
    served[pathFor(101)] = wrongRelease;
    await expectLater(
      engine.checkTarget(
        releaseId: 101,
        manifestSha256: crypto.sha256.convert(wrongRelease).toString(),
        channel: ReleaseChannel.dev,
      ),
      throwsA(isA<UpdateEngineException>()),
    );

    final wrongChannel =
        signedEnvelopeBytes(manifestJson(releaseId: 101, channel: 'prod'));
    served[pathFor(101)] = wrongChannel;
    await expectLater(
      engine.checkTarget(
        releaseId: 101,
        manifestSha256: crypto.sha256.convert(wrongChannel).toString(),
        channel: ReleaseChannel.dev,
      ),
      throwsA(
        isA<UpdateEngineException>().having(
          (e) => e.message,
          'message',
          contains('通道'),
        ),
      ),
    );
    expect(engine.pendingManifest, isNull);
  });

  test(
      'checkTarget upToDate when releaseId <= lastSeen and does not set '
      '_pendingManifest', () async {
    await seedChannelState(lastSeen: 100);
    final bytes = signedEnvelopeBytes(manifestJson(releaseId: 100));
    served[pathFor(100)] = bytes;
    final engine = makeEngine();
    final result = await engine.checkTarget(
      releaseId: 100,
      manifestSha256: crypto.sha256.convert(bytes).toString(),
      channel: ReleaseChannel.dev,
    );
    expect(result.outcome, UpdateCheckOutcome.upToDate);
    expect(engine.pendingManifest, isNull);
  });

  test('minBuild compatibility is fail-closed and respected before lastSeen',
      () async {
    final configOnly = [
      {
        'kind': 'config',
        'id': 'sample',
        'version': 1,
        'url': '/config-sample.json',
        'sha256': crypto.sha256
            .convert(await loadUpdateFixture('config-sample.json'))
            .toString(),
        'sizeBytes': (await loadUpdateFixture('config-sample.json')).length,
      },
    ];
    final bytes = signedEnvelopeBytes(
      manifestJson(releaseId: 10, minBuild: 120, artifacts: configOnly),
    );
    served[pathFor(10)] = bytes;
    final hash = crypto.sha256.convert(bytes).toString();

    // Build too low -> incompatible.
    final lowEngine = makeEngine(currentBuildNumber: () => 119);
    final low = await lowEngine.checkTarget(
      releaseId: 10,
      manifestSha256: hash,
      channel: ReleaseChannel.dev,
    );
    expect(low.outcome, UpdateCheckOutcome.incompatible);
    expect(low.message, contains('120'));

    // Unknown build -> fail closed.
    final unknownEngine = makeEngine();
    final unknown = await unknownEngine.checkTarget(
      releaseId: 10,
      manifestSha256: hash,
      channel: ReleaseChannel.dev,
    );
    expect(unknown.outcome, UpdateCheckOutcome.incompatible);

    // Matching build -> available.
    final okEngine = makeEngine(currentBuildNumber: () => 120);
    final ok = await okEngine.checkTarget(
      releaseId: 10,
      manifestSha256: hash,
      channel: ReleaseChannel.dev,
    );
    expect(ok.outcome, UpdateCheckOutcome.available);

    // Regular check() also honors minBuild even when releaseId <= lastSeen.
    await seedChannelState(lastSeen: 10);
    final channelCheckConfig = makeConfig();
    final lowCheckEngine = UpdateEngine(
      store: store,
      channelConfig: channelCheckConfig,
      downloader: ReleaseDownloader(
        client: client,
        urlPolicy: const UpdateUrlPolicy(allowInsecureHttp: true),
      ),
      verifier: ReleaseSignatureVerifier(keys),
      handlers: [ConfigArtifactHandler()],
      urlPolicy: const UpdateUrlPolicy(allowInsecureHttp: true),
      currentBuildNumber: () => 100,
    );
    served[testUpdateManifestPath] = bytes;
    // dev pointer URL uses stored deviceId; serve there too.
    served[channelCheckConfig.manifestUri(ReleaseChannel.dev)!.path] = bytes;
    final checkResult = await lowCheckEngine.check(force: true);
    expect(checkResult.outcome, UpdateCheckOutcome.incompatible);
  });

  test(
      'downloadAndStage shouldCancel cleans staging and throws '
      'UpdateCancelledException', () async {
    final configBytes = await loadUpdateFixture('config-sample.json');
    final artA = await configArtifact('alpha', configBytes);
    final artB = await configArtifact('beta', configBytes);
    // Serve both artifact URLs with identical bytes.
    served['/config-alpha.json'] = configBytes;
    served['/config-beta.json'] = configBytes;

    // Case 1: cancel before second package.
    final bytes = signedEnvelopeBytes(
      manifestJson(releaseId: 201, artifacts: [artA, artB]),
    );
    served[pathFor(201)] = bytes;
    final engine = makeEngine();
    await engine.checkTarget(
      releaseId: 201,
      manifestSha256: crypto.sha256.convert(bytes).toString(),
      channel: ReleaseChannel.dev,
    );
    var checks = 0;
    await expectLater(
      engine.downloadAndStage(shouldCancel: () => ++checks > 1),
      throwsA(isA<UpdateCancelledException>()),
    );
    expect(await store.stagingRoot.list(followLinks: false).toList(), isEmpty);
    expect(engine.hasStaged, isFalse);
  });

  test('downloadAndStage pre-commit cancellation aborts cleanly', () async {
    final configBytes = await loadUpdateFixture('config-sample.json');
    final artA = await configArtifact('alpha', configBytes);
    served['/config-alpha.json'] = configBytes;
    final bytes = signedEnvelopeBytes(
      manifestJson(releaseId: 202, artifacts: [artA]),
    );
    served[pathFor(202)] = bytes;
    final engine = makeEngine();
    await engine.checkTarget(
      releaseId: 202,
      manifestSha256: crypto.sha256.convert(bytes).toString(),
      channel: ReleaseChannel.dev,
    );
    var calls = 0;
    await expectLater(
      engine.downloadAndStage(
        // 1st call: before package download (false). 2nd: pre-commit (true).
        shouldCancel: () => ++calls > 1,
      ),
      throwsA(isA<UpdateCancelledException>()),
    );
    expect(await store.stagingRoot.list(followLinks: false).toList(), isEmpty);
    expect(engine.hasStaged, isFalse);
  });

  test(
      'ReleaseDownloader.getRawBytes returns exact bytes without conditional '
      'headers', () async {
    final raw = utf8.encode('{"hello":"world"}');
    served['/raw.json'] = raw;
    final downloader = ReleaseDownloader(
      client: client,
      urlPolicy: const UpdateUrlPolicy(allowInsecureHttp: true),
    );
    final result = await downloader.getRawBytes(
      Uri.parse('http://127.0.0.1:${server.port}/raw.json'),
      limit: 1024,
    );
    expect(result.notModified, isFalse);
    expect(result.bytes, raw);
    expect(ifNoneMatches['/raw.json'], [isNull]);
    expect(p.basename('/raw.json'), 'raw.json');
  });
}

class _Ed25519TestSigner {
  _Ed25519TestSigner(Uint8List seed) : _seed = seed {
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
        _fromLe(crypto.sha512.convert([..._prefix, ...message]).bytes) % _l;
    final rBytes = _encodePoint(_mul(r, _base));
    final k = _fromLe(
          crypto.sha512.convert([...rBytes, ..._publicKey, ...message]).bytes,
        ) %
        _l;
    final s = (r + k * _scalar) % _l;
    return Uint8List.fromList([...rBytes, ..._toLe(s, 32)]);
  }

  List<int> envelopeBytes(String keyId, List<int> payload) {
    final sig = sign(payload);
    return utf8.encode(
      jsonEncode(<String, dynamic>{
        'format': kReleaseManifestFormat,
        'keyId': keyId,
        'alg': 'ed25519',
        'payload': base64UrlEncode(payload).replaceAll('=', ''),
        'sig': base64UrlEncode(sig).replaceAll('=', ''),
      }),
    );
  }
}
