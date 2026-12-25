import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart' as crypto;
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:turna/service/remote_update/native_package_downloader.dart';

String shaHex(List<int> bytes) => crypto.sha256.convert(bytes).toString();

http.StreamedResponse streamResponse(
  List<int> bytes, {
  int statusCode = 200,
  Map<String, String> headers = const <String, String>{},
  int chunkSize = 16384,
}) {
  final chunks = <List<int>>[];
  for (var i = 0; i < bytes.length; i += chunkSize) {
    final end = (i + chunkSize < bytes.length) ? i + chunkSize : bytes.length;
    chunks.add(bytes.sublist(i, end));
  }
  final merged = <String, String>{
    'content-length': '${bytes.length}',
    ...headers,
  };
  return http.StreamedResponse(
    Stream<List<int>>.fromIterable(chunks),
    statusCode,
    headers: merged,
    contentLength: bytes.length,
  );
}

void main() {
  late Directory tempDir;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('apk_downloader_test_');
  });

  tearDown(() async {
    if (await tempDir.exists()) await tempDir.delete(recursive: true);
  });

  NativePackageDownloader makeDownloader(
    MockClient mock, {
    bool? allowInsecureHttp,
  }) {
    return NativePackageDownloader(
      httpClient: mock,
      directoryProvider: () async => tempDir,
      allowInsecureHttp: allowInsecureHttp,
    );
  }

  test('full 200 download writes <sha>.apk and cleans old apk files', () async {
    final bytes = List<int>.generate(180000, (i) => i % 251);
    final sha = shaHex(bytes);
    final oldApk = File('${tempDir.path}/old.apk')..writeAsBytesSync(bytes);
    final oldPart = File('${tempDir.path}/deadbeef.apk.part')
      ..writeAsBytesSync([1, 2]);

    final requestedUrls = <Uri>[];
    final mock = MockClient.streaming((request, body) async {
      requestedUrls.add(request.url);
      expect(request.headers['accept-encoding'], 'identity');
      expect(request.headers.containsKey('range'), isFalse);
      return streamResponse(bytes);
    });

    final progress = <double>[];
    final file = await makeDownloader(mock).download(
      downloadUrl: 'https://updates.example.com/native/$sha.apk',
      expectedSha256: sha.toUpperCase(),
      expectedSizeBytes: bytes.length,
      onProgress: progress.add,
    );

    expect(file.path, '${tempDir.path}/$sha.apk');
    expect(await file.readAsBytes(), bytes);
    expect(requestedUrls.single.path, '/native/$sha.apk');
    expect(await oldApk.exists(), isFalse);
    expect(await oldPart.exists(), isFalse);
    expect(await File('${tempDir.path}/$sha.apk.part').exists(), isFalse);
    expect(progress.last, 1.0);
  });

  test('resume from existing .part sends Range and If-Range and appends 206',
      () async {
    final bytes = List<int>.generate(100000, (i) => (i * 7) % 256);
    final sha = shaHex(bytes);
    const offset = 40000;
    final partFile = File('${tempDir.path}/$sha.apk.part')
      ..writeAsBytesSync(bytes.sublist(0, offset));
    expect(partFile.lengthSync(), offset);

    final mock = MockClient.streaming((request, body) async {
      expect(request.headers['range'], 'bytes=$offset-');
      expect(request.headers['if-range'], '"$sha"');
      return streamResponse(
        bytes.sublist(offset),
        statusCode: 206,
        headers: <String, String>{
          'content-range': 'bytes $offset-${bytes.length - 1}/${bytes.length}',
          'content-length': '${bytes.length - offset}',
        },
      );
    });

    final file = await makeDownloader(mock).download(
      downloadUrl: 'https://updates.example.com/pkg.apk',
      expectedSha256: sha,
      expectedSizeBytes: bytes.length,
    );
    expect(await file.readAsBytes(), bytes);
    expect(await partFile.exists(), isFalse);
  });

  test('server ignoring Range returning 200 truncates and rewrites cleanly',
      () async {
    final bytes = List<int>.generate(50000, (i) => i % 199);
    final sha = shaHex(bytes);
    final partFile = File('${tempDir.path}/$sha.apk.part')
      ..writeAsBytesSync(bytes.sublist(0, 20000));

    var sawRange = false;
    final mock = MockClient.streaming((request, body) async {
      sawRange = request.headers.containsKey('range');
      return streamResponse(bytes, statusCode: 200);
    });

    final file = await makeDownloader(mock).download(
      downloadUrl: 'https://updates.example.com/pkg.apk',
      expectedSha256: sha,
      expectedSizeBytes: bytes.length,
    );
    expect(sawRange, isTrue);
    expect(await file.readAsBytes(), bytes);
    expect(await partFile.exists(), isFalse);
  });

  test('416 deletes .part and retries full download once', () async {
    final bytes = List<int>.generate(30000, (i) => (i * 3) % 256);
    final sha = shaHex(bytes);
    File('${tempDir.path}/$sha.apk.part')
        .writeAsBytesSync(bytes.sublist(0, 25000));

    final ranges = <String?>[];
    final mock = MockClient.streaming((request, body) async {
      final range = request.headers['range'];
      ranges.add(range);
      if (ranges.length == 1) {
        expect(range, isNotNull);
        return streamResponse(const <int>[], statusCode: 416);
      }
      expect(range, isNull);
      return streamResponse(bytes, statusCode: 200);
    });

    final file = await makeDownloader(mock).download(
      downloadUrl: 'https://updates.example.com/pkg.apk',
      expectedSha256: sha,
      expectedSizeBytes: bytes.length,
    );
    expect(ranges.length, 2);
    expect(await file.readAsBytes(), bytes);
  });

  test('bad Content-Range on 206 deletes .part and throws badContentRange',
      () async {
    final bytes = List<int>.generate(10000, (i) => i % 100);
    final sha = shaHex(bytes);
    final partFile = File('${tempDir.path}/$sha.apk.part')
      ..writeAsBytesSync(bytes.sublist(0, 1000));

    final mock = MockClient.streaming((request, body) async {
      return streamResponse(
        bytes.sublist(500),
        statusCode: 206,
        headers: <String, String>{
          'content-range': 'bytes 500-9999/10000',
        },
      );
    });

    await expectLater(
      makeDownloader(mock).download(
        downloadUrl: 'https://updates.example.com/pkg.apk',
        expectedSha256: sha,
        expectedSizeBytes: bytes.length,
      ),
      throwsA(
        isA<NativePackageDownloadException>()
            .having((e) => e.code, 'code', 'badContentRange'),
      ),
    );
    expect(await partFile.exists(), isFalse);
  });

  test('sha256 mismatch deletes .part and throws sha256Mismatch', () async {
    final bytes = List<int>.filled(4096, 1);
    final wrongSha = shaHex(List<int>.filled(4096, 2));
    final mock =
        MockClient.streaming((request, body) async => streamResponse(bytes));

    await expectLater(
      makeDownloader(mock).download(
        downloadUrl: 'https://updates.example.com/pkg.apk',
        expectedSha256: wrongSha,
        expectedSizeBytes: bytes.length,
      ),
      throwsA(
        isA<NativePackageDownloadException>()
            .having((e) => e.code, 'code', 'sha256Mismatch'),
      ),
    );
    expect(await File('${tempDir.path}/$wrongSha.apk').exists(), isFalse);
    expect(await File('${tempDir.path}/$wrongSha.apk.part').exists(), isFalse);
  });

  test('size mismatch and invalid size fail cleanly', () async {
    final bytes = List<int>.filled(1000, 3);
    final sha = shaHex(bytes);
    final mock =
        MockClient.streaming((request, body) async => streamResponse(bytes));

    await expectLater(
      makeDownloader(mock).download(
        downloadUrl: 'https://updates.example.com/pkg.apk',
        expectedSha256: sha,
        expectedSizeBytes: 999,
      ),
      throwsA(isA<NativePackageDownloadException>()),
    );

    await expectLater(
      makeDownloader(mock).download(
        downloadUrl: 'https://updates.example.com/pkg.apk',
        expectedSha256: sha,
        expectedSizeBytes: 0,
      ),
      throwsA(
        isA<NativePackageDownloadException>()
            .having((e) => e.code, 'code', 'invalidSize'),
      ),
    );
  });

  test('cancel via shouldCancel deletes .part and throws cancelled', () async {
    final bytes = List<int>.generate(100000, (i) => i % 128);
    final sha = shaHex(bytes);
    final mock = MockClient.streaming((request, body) async {
      final controller = StreamController<List<int>>();
      controller.add(bytes.sublist(0, 10000));
      controller.add(bytes.sublist(10000, 20000));
      unawaited(controller.close());
      return http.StreamedResponse(controller.stream, 200);
    });

    var checks = 0;
    await expectLater(
      makeDownloader(mock).download(
        downloadUrl: 'https://updates.example.com/pkg.apk',
        expectedSha256: sha,
        expectedSizeBytes: bytes.length,
        shouldCancel: () => ++checks >= 3,
      ),
      throwsA(isA<NativePackageCancelledException>()),
    );
    expect(await File('${tempDir.path}/$sha.apk.part').exists(), isFalse);
    expect(await File('${tempDir.path}/$sha.apk').exists(), isFalse);
  });

  test('non-HTTPS non-loopback URL, query strings and userInfo are rejected',
      () async {
    var called = 0;
    final mock = MockClient.streaming((request, body) async {
      called++;
      return streamResponse(<int>[1]);
    });
    final dl = makeDownloader(mock, allowInsecureHttp: false);
    for (final badUrl in <String>[
      'http://example.com/pkg.apk',
      'http://192.168.1.5/pkg.apk',
      'https://user:pass@example.com/pkg.apk',
      'https://example.com/pkg.apk?token=abc',
      'https://example.com/pkg.apk#frag',
    ]) {
      await expectLater(
        dl.download(
          downloadUrl: badUrl,
          expectedSha256: shaHex(<int>[1]),
          expectedSizeBytes: 1,
        ),
        throwsA(isA<NativePackageDownloadException>()),
      );
    }
    expect(called, 0);
  });

  test('loopback HTTP allowed when allowInsecureHttp is enabled', () async {
    final bytes = utf8.encode('hello-apk');
    final sha = shaHex(bytes);
    final mock =
        MockClient.streaming((request, body) async => streamResponse(bytes));
    final dl = makeDownloader(mock, allowInsecureHttp: true);
    final file = await dl.download(
      downloadUrl: 'http://127.0.0.1:8789/pkg.apk',
      expectedSha256: sha,
      expectedSizeBytes: bytes.length,
    );
    expect(await file.readAsBytes(), bytes);
  });

  test('401 throws unauthorized code and cached final file skips network',
      () async {
    final bytes = utf8.encode('cached');
    final sha = shaHex(bytes);
    final cached = File('${tempDir.path}/$sha.apk')..writeAsBytesSync(bytes);

    var networkCalls = 0;
    final mock = MockClient.streaming((request, body) async {
      networkCalls++;
      return streamResponse(<int>[0], statusCode: 401);
    });
    final dl = makeDownloader(mock);

    final hit = await dl.download(
      downloadUrl: 'https://updates.example.com/pkg.apk',
      expectedSha256: sha,
      expectedSizeBytes: bytes.length,
    );
    expect(hit.path, cached.path);
    expect(networkCalls, 0);

    await expectLater(
      dl.download(
        downloadUrl: 'https://updates.example.com/other.apk',
        expectedSha256: shaHex(<int>[99]),
        expectedSizeBytes: 1,
      ),
      throwsA(
        isA<NativePackageDownloadException>()
            .having((e) => e.code, 'code', 'unauthorized'),
      ),
    );
    expect(networkCalls, 1);
  });
}
