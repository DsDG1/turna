import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/domain/repositories/i_credential_store.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_sync_client.dart';

class _FakeCredentialStore implements ICredentialStore {
  _FakeCredentialStore({this.persistent = true, this.failWrites = false});

  final bool persistent;
  final bool failWrites;
  final Map<String, String> values = <String, String>{};
  final List<String> deletedKeys = <String>[];
  int deleteAllCalls = 0;

  @override
  bool get isPersistent => persistent;

  @override
  Future<void> delete(String id) async {
    deletedKeys.add(id);
    values.remove(id);
  }

  @override
  Future<void> deleteAll() async {
    deleteAllCalls++;
    values.clear();
  }

  @override
  Future<String?> read(String id) async => values[id];

  @override
  Future<void> write(String id, String value) async {
    if (failWrites) throw StateError('secure storage unavailable');
    values[id] = value;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late AppPrefs prefs;
  late _FakeCredentialStore credentials;

  Future<void> resetPrefs([Map<String, Object> initial = const {}]) async {
    SharedPreferences.setMockInitialValues(initial);
    debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
    debugResetStreamingSharedPreferencesInstance();
    final sp = await StreamingSharedPreferences.instance;
    prefs = AppPrefs(sp);
  }

  setUp(() async {
    await resetPrefs();
    credentials = _FakeCredentialStore();
  });

  UpdateChannelConfigStore configWith(
          {String? prod = 'https://updates.example.com/updates'}) =>
      UpdateChannelConfigStore(
        prefs,
        endpoints: UpdateEndpoints(prod: prod),
      );

  group('UpdateSyncClient', () {
    test(
        'enroll happy path persists token, syncs with Bearer and never deleteAll',
        () async {
      final requests = <http.Request>[];
      var enrollToken = '';
      final mock = MockClient((request) async {
        requests.add(request);
        final body = jsonDecode(request.body) as Map<String, dynamic>;
        if (request.url.path.endsWith('/api/v1/devices/enroll')) {
          expect(request.headers['content-type'], 'application/json');
          expect(body.keys.toSet(),
              containsAll(<String>['deviceId', 'token', 'platform']));
          enrollToken = body['token'] as String;
          expect(enrollToken, hasLength(43));
          return http.Response('{"ok":true}', 200);
        }
        expect(request.url.path, '/updates/api/v1/sync');
        expect(request.headers['authorization'], 'Bearer $enrollToken');
        expect(body['deviceId'], isA<String>());
        return http.Response('{"ok":true,"commands":[]}', 200);
      });
      final client = UpdateSyncClient(
        httpClient: mock,
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );

      final result = await client.sync(<String, dynamic>{'version': '1.2.3'});
      expect(result['ok'], isTrue);
      expect(requests, hasLength(2));
      expect(credentials.deleteAllCalls, 0);
      expect(credentials.values, hasLength(1));
      final key = credentials.values.keys.single;
      expect(key, startsWith('turna.update.syncToken.'));
      expect(credentials.values[key], enrollToken);

      final persistedDeviceId = prefs.preferences
          .getString(LocalStateKeys.updateSyncDeviceId, defaultValue: '')
          .getValue();
      expect(RegExp(r'^[a-f0-9]{32}$').hasMatch(persistedDeviceId), isTrue);

      // Second sync reuses enrolled token without re-enrolling.
      await client.sync(<String, dynamic>{'version': '1.2.4'});
      expect(requests, hasLength(3));
      expect(credentials.deleteAllCalls, 0);
    });

    test('uses persisted syncDeviceId and validates malformed stored value',
        () async {
      await prefs.setString(LocalStateKeys.updateSyncDeviceId, 'BAD-ID');
      final client = UpdateSyncClient(
        httpClient: MockClient((_) async => http.Response('{}', 200)),
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );
      final id = await client.syncDeviceId();
      expect(RegExp(r'^[a-f0-9]{32}$').hasMatch(id), isTrue);
    });

    test(
        'throws SyncNotConfiguredException when endpoint missing and rejects non-HTTPS',
        () async {
      final notConfigured = UpdateSyncClient(
        httpClient: MockClient((_) async => http.Response('{}', 200)),
        channelConfig: configWith(prod: null),
        credentialStore: credentials,
        prefs: prefs,
      );
      expect(
        () => notConfigured.ensureEnrolled(channel: ReleaseChannel.prod),
        throwsA(isA<SyncNotConfiguredException>()),
      );

      final insecure = UpdateSyncClient(
        httpClient: MockClient((_) async => http.Response('{}', 200)),
        channelConfig: configWith(prod: 'http://updates.example.com/updates'),
        credentialStore: credentials,
        prefs: prefs,
      );
      expect(
        () => insecure.ensureEnrolled(channel: ReleaseChannel.prod),
        throwsA(isA<UpdateSyncException>()),
      );
    });

    test('allows debug loopback HTTP endpoints', () async {
      final client = UpdateSyncClient(
        httpClient: MockClient((request) async {
          expect(request.url.host, '127.0.0.1');
          return http.Response('{}', 200);
        }),
        channelConfig: configWith(prod: 'http://127.0.0.1:8789/updates/'),
        credentialStore: credentials,
        prefs: prefs,
      );
      expect(await client.authHeaders(), contains('Authorization'));
      expect(client.syncUri().path, '/updates/api/v1/sync');
      expect(client.receiptsUri().path, '/updates/api/v1/receipts');
      expect(client.enrollUri().path, '/updates/api/v1/devices/enroll');
    });

    test(
        '409 device_id_conflict rotates syncDeviceId and token and retries once',
        () async {
      final deviceIds = <String>[];
      var enrollCalls = 0;
      final mock = MockClient((request) async {
        if (request.url.path.endsWith('/api/v1/devices/enroll')) {
          enrollCalls++;
          final body = jsonDecode(request.body) as Map<String, dynamic>;
          deviceIds.add(body['deviceId'] as String);
          if (enrollCalls == 1) {
            return http.Response('{"error":"device_id_conflict"}', 409);
          }
          return http.Response('{"ok":true}', 200);
        }
        final body = jsonDecode(request.body) as Map<String, dynamic>;
        expect(body['deviceId'], deviceIds.last);
        return http.Response('{"ok":true}', 200);
      });
      final client = UpdateSyncClient(
        httpClient: mock,
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );

      final originalDeviceId = prefs.preferences
          .getString(LocalStateKeys.updateSyncDeviceId, defaultValue: '')
          .getValue();
      final result = await client.sync(<String, dynamic>{'a': 1});
      expect(result['ok'], isTrue);
      expect(enrollCalls, 2);
      expect(deviceIds, hasLength(2));
      expect(deviceIds[0], isNot(deviceIds[1]));
      expect(deviceIds[1], hasLength(32));
      final stored = prefs.preferences
          .getString(LocalStateKeys.updateSyncDeviceId, defaultValue: '')
          .getValue();
      expect(stored, deviceIds[1]);
      expect(stored, isNot(originalDeviceId.isEmpty ? '___' : deviceIds[0]));
      // Original channelConfig.deviceId() (updateDeviceId key) untouched.
      expect(
          prefs.preferences
              .getString(LocalStateKeys.updateDeviceId, defaultValue: '')
              .getValue(),
          isNot(deviceIds[1]));
      expect(credentials.deleteAllCalls, 0);
    });

    test('persistent 409 on conflict retry throws UpdateSyncException',
        () async {
      final mock = MockClient((request) async {
        return http.Response('{"error":"device_id_conflict"}', 409);
      });
      final client = UpdateSyncClient(
        httpClient: mock,
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );
      try {
        await client.ensureEnrolled();
        fail('Expected UpdateSyncException');
      } on UpdateSyncException catch (e) {
        expect(e.statusCode, 409);
      }
      expect(credentials.deleteAllCalls, 0);
    });

    test('401 on sync deletes token key, re-enrolls once and retries',
        () async {
      var enrollCount = 0;
      var syncCount = 0;
      final tokens = <String>[];
      final mock = MockClient((request) async {
        if (request.url.path.endsWith('/api/v1/devices/enroll')) {
          enrollCount++;
          final body = jsonDecode(request.body) as Map<String, dynamic>;
          tokens.add(body['token'] as String);
          return http.Response('{}', 200);
        }
        syncCount++;
        final bearer = request.headers['authorization'];
        if (bearer != 'Bearer ${tokens.last}') {
          return http.Response('{"error":"bad_token"}', 401);
        }
        if (syncCount == 1) {
          return http.Response('{"error":"expired_token"}', 401);
        }
        return http.Response('{"pong":true}', 200);
      });
      final client = UpdateSyncClient(
        httpClient: mock,
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );

      final result = await client.sync(<String, dynamic>{});
      expect(result['pong'], isTrue);
      expect(enrollCount, 2);
      expect(syncCount, 2);
      expect(credentials.deletedKeys, hasLength(1));
      expect(credentials.deleteAllCalls, 0);
    });

    test('repeated 401 throws UpdateSyncException without deleteAll', () async {
      final mock = MockClient((request) async {
        if (request.url.path.endsWith('/enroll')) {
          return http.Response('{}', 200);
        }
        return http.Response('{"error":"unauthorized"}', 401);
      });
      final client = UpdateSyncClient(
        httpClient: mock,
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );
      try {
        await client.sync(<String, dynamic>{});
        fail('Expected UpdateSyncException');
      } on UpdateSyncException catch (e) {
        expect(e.statusCode, 401);
      }
      expect(credentials.deleteAllCalls, 0);
    });

    test('500 and network exceptions throw UpdateSyncException', () async {
      final server500 = UpdateSyncClient(
        httpClient: MockClient((request) async {
          if (request.url.path.endsWith('/enroll')) {
            return http.Response('{}', 200);
          }
          return http.Response('{"error":"internal"}', 500);
        }),
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );
      expect(
        () => server500.sync(<String, dynamic>{}),
        throwsA(isA<UpdateSyncException>()
            .having((e) => e.statusCode, 'statusCode', 500)),
      );

      final networkFail = UpdateSyncClient(
        httpClient:
            MockClient((_) async => throw http.ClientException('offline')),
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );
      expect(
        () => networkFail.sync(<String, dynamic>{}),
        throwsA(isA<UpdateSyncException>()),
      );
    });

    test('postReceipts returns acceptedIds and throws on non-2xx', () async {
      final mock = MockClient((request) async {
        if (request.url.path.endsWith('/enroll')) {
          return http.Response('{}', 201);
        }
        expect(request.url.path, '/updates/api/v1/receipts');
        expect(request.headers['authorization'], startsWith('Bearer '));
        final body = jsonDecode(request.body) as Map<String, dynamic>;
        expect(body['currentPatch'], 12);
        return http.Response('{"acceptedIds":["r1","r2",5]}', 200);
      });
      final client = UpdateSyncClient(
        httpClient: mock,
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );
      final accepted = await client.postReceipts(
        reports: <Map<String, dynamic>>[
          <String, dynamic>{'receiptId': 'r1'},
          <String, dynamic>{'receiptId': 'r2'},
        ],
        currentPatch: 12,
      );
      expect(accepted, <String>['r1', 'r2']);

      final failing = UpdateSyncClient(
        httpClient: MockClient((request) async {
          if (request.url.path.endsWith('/enroll')) {
            return http.Response('{}', 200);
          }
          return http.Response('nope', 503);
        }),
        channelConfig: configWith(),
        credentialStore: credentials,
        prefs: prefs,
      );
      expect(
        () => failing.postReceipts(),
        throwsA(isA<UpdateSyncException>()),
      );
    });

    test(
        'works in-memory when credential store is non-persistent or write fails',
        () async {
      var enrolls = 0;
      final mock = MockClient((request) async {
        if (request.url.path.endsWith('/enroll')) {
          enrolls++;
          return http.Response('{}', 200);
        }
        expect(request.headers['authorization'], startsWith('Bearer '));
        return http.Response('{}', 200);
      });
      final client = UpdateSyncClient(
        httpClient: mock,
        channelConfig: configWith(),
        credentialStore:
            _FakeCredentialStore(persistent: false, failWrites: true),
        prefs: prefs,
      );
      await client.ensureEnrolled();
      await client.sync(<String, dynamic>{});
      expect(enrolls, 1);
      expect(credentials.deleteAllCalls, 0);
    });
  });
}
