import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';

import '../../helpers/update_fixtures.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('fixture manifest parses channel, release, artifact and notes',
      () async {
    final manifest = await loadFixtureManifest('dev_release_1.json');
    expect(manifest.channel, ReleaseChannel.dev);
    expect(manifest.releaseId, 1);
    expect(manifest.minRuntimeSchema, 1);
    expect(manifest.notes, '测试更新');
    expect(manifest.artifacts, hasLength(1));
    final artifact = manifest.artifacts.single;
    expect(artifact.kind, ReleaseArtifactKind.course);
    expect(artifact.id, 'tr');
    expect(artifact.version, 4);
    expect(artifact.requires, ['runtime:1']);
    expect(artifact.url, '/course-v1.zip');
    expect(artifact.sha256, hasLength(64));
    expect(artifact.sizeBytes, greaterThan(0));
  });

  test('capability gate accepts supported and rejects unknown requirements',
      () async {
    final compatible = await loadFixtureManifest('dev_release_1.json');
    expect(UpdateCapabilities.shell.supports(compatible), isTrue);

    final incompatible =
        await loadFixtureManifest('dev_release_incompatible_requires.json');
    expect(UpdateCapabilities.shell.supports(incompatible), isFalse);
    const wider = UpdateCapabilities(
      runtimeSchema: 1,
      capabilities: {'runtime:1', 'block:unknown@1'},
    );
    expect(wider.supports(incompatible), isTrue);
  });

  test('envelope rejects malformed format, signature and payload', () async {
    final raw = await loadUpdateFixtureText('dev_release_1.json');
    expect(
      () => parseSignedReleaseEnvelope(utf8.encode('not json')),
      throwsA(isA<ReleaseManifestException>()),
    );
    final map = jsonDecode(raw) as Map<String, dynamic>;
    expect(
      () => parseSignedReleaseEnvelope(
        utf8.encode(jsonEncode({...map, 'format': 'turna-release/2'})),
      ),
      throwsA(isA<ReleaseManifestException>()),
    );
    expect(
      () => parseSignedReleaseEnvelope(
        utf8.encode(jsonEncode({...map, 'sig': 'AAAA'})),
      ),
      throwsA(isA<ReleaseManifestException>()),
    );
    expect(
      () => parseSignedReleaseEnvelope(
          List<int>.filled(kMaxReleaseManifestBytes + 1, 32)),
      throwsA(isA<ReleaseManifestException>()),
    );
  });

  test('payload validation rejects bad fields and duplicates', () async {
    final envelope = await loadFixtureEnvelope('dev_release_1.json');
    final decoded =
        jsonDecode(utf8.decode(envelope.payloadBytes)) as Map<String, dynamic>;

    Uint8List encode(Map<String, dynamic> value) =>
        Uint8List.fromList(utf8.encode(jsonEncode(value)));

    expect(
      () => parseReleaseManifest(
        encode({...decoded, 'releaseId': 0}),
      ),
      throwsA(isA<ReleaseManifestException>()),
    );
    expect(
      () => parseReleaseManifest(
        encode({...decoded, 'channel': 'beta'}),
      ),
      throwsA(isA<ReleaseManifestException>()),
    );
    expect(
      () => parseReleaseManifest(
        encode({...decoded, 'issuedAt': '2026-12-23 00:00:00'}),
      ),
      throwsA(isA<ReleaseManifestException>()),
    );
    final artifacts = (decoded['artifacts'] as List<dynamic>);
    expect(
      () => parseReleaseManifest(
        encode({
          ...decoded,
          'artifacts': artifacts + artifacts,
        }),
      ),
      throwsA(isA<ReleaseManifestException>()),
    );
    final artifact = Map<String, dynamic>.from(artifacts.single as Map);
    expect(
      () => parseReleaseManifest(
        encode({
          ...decoded,
          'artifacts': [
            {...artifact, 'sha256': 'bad'},
          ],
        }),
      ),
      throwsA(isA<ReleaseManifestException>()),
    );
  });
}
