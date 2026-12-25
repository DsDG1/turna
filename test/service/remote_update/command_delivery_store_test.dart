import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/service/remote_update/command_delivery_store.dart';

void main() {
  late Directory sandbox;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('command_delivery_test');
  });

  tearDown(() async {
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  test('beginCommand and completeCommand persist seq, state and in-flight',
      () async {
    final store = CommandDeliveryStore(rootDir: sandbox);
    await store.beginCommand(
      commandId: 'cmd-00000001',
      channel: 'prod',
      seq: 5,
      payloadSha256: 'a' * 64,
      initialReceipt: <String, dynamic>{
        'receiptId': 'r-start',
        'state': 'downloading',
      },
    );
    await store.beginCommand(
      commandId: 'cmd-00000002',
      channel: 'prod',
      seq: 3,
      payloadSha256: 'b' * 64,
    );

    // Fresh instance proves on-disk persistence, and inFlight survives reload.
    final reloaded = await CommandDeliveryStore(rootDir: sandbox).load();
    expect(reloaded.lastSeqByChannel['prod'], 5);
    expect(reloaded.inFlightCommandId, 'cmd-00000002');
    expect(reloaded.processed['cmd-00000001']!.state, 'inFlight');
    expect(reloaded.processed['cmd-00000001']!.payloadHash, 'a' * 64);
    expect(reloaded.outboxReceipts, hasLength(1));

    await store.completeCommand(
      commandId: 'cmd-00000001',
      channel: 'prod',
      seq: 5,
      state: 'applied',
      terminalReceipt: <String, dynamic>{
        'receiptId': 'r-done-1',
        'state': 'applied',
        'terminal': true,
      },
    );
    final afterFirstComplete = await store.read();
    // Only matching inFlightCommandId is cleared.
    expect(afterFirstComplete.inFlightCommandId, 'cmd-00000002');
    expect(afterFirstComplete.processed['cmd-00000001']!.state, 'applied');
    expect(afterFirstComplete.processed['cmd-00000001']!.isTerminal, isTrue);

    await store.completeCommand(
      commandId: 'cmd-00000002',
      channel: 'prod',
      seq: 3,
      state: 'failed',
      terminalReceipt: <String, dynamic>{
        'receiptId': 'r-done-2',
        'state': 'failed',
        'terminal': true,
      },
    );
    final afterSecond = await store.read();
    expect(afterSecond.inFlightCommandId, isNull);
    expect(afterSecond.lastSeqByChannel['prod'], 5);
    expect(afterSecond.outboxReceipts.map((r) => r['receiptId']),
        containsAll(<String>['r-start', 'r-done-1', 'r-done-2']));
  });

  test('concurrent mutations are serialized without lost updates', () async {
    final store = CommandDeliveryStore(rootDir: sandbox);
    final futures = <Future<void>>[];
    for (var i = 1; i <= 50; i++) {
      final id = 'cmd-${i.toString().padLeft(4, '0')}';
      futures.add(
        store.beginCommand(
          commandId: id,
          channel: 'staging',
          seq: i,
          payloadSha256: 'c' * 64,
        ),
      );
      futures.add(
        store.enqueueReceipt(<String, dynamic>{
          'receiptId': 'receipt-$i',
          'state': 'progress',
          'terminal': false,
        }),
      );
    }
    await Future.wait(futures);

    final snapshot = await CommandDeliveryStore(rootDir: sandbox).read();
    expect(snapshot.processed, hasLength(50));
    expect(snapshot.lastSeqByChannel['staging'], 50);
    expect(snapshot.outboxReceipts, hasLength(50));
    // The last beginCommand call wrote an inFlight marker that matches an entry.
    expect(snapshot.processed.containsKey(snapshot.inFlightCommandId), isTrue);
  });

  test('processed LRU cap evicts 200 oldest terminal entries and pins inFlight',
      () async {
    final store = CommandDeliveryStore(rootDir: sandbox);
    for (var i = 0; i < 215; i++) {
      final id = 'cmd-${i.toString().padLeft(4, '0')}';
      await store.beginCommand(
        commandId: id,
        channel: 'prod',
        seq: i + 1,
        payloadSha256: 'd' * 64,
      );
      await store.completeCommand(
        commandId: id,
        channel: 'prod',
        seq: i + 1,
        state: 'applied',
      );
    }
    final snap = await store.read();
    expect(snap.processed, hasLength(kMaxProcessedCommands));
    expect(snap.processed.containsKey('cmd-0000'), isFalse);
    expect(snap.processed.containsKey('cmd-0214'), isTrue);

    // In-flight entries are pinned even when over the LRU budget.
    for (var i = 0; i < 10; i++) {
      await store.beginCommand(
        commandId: 'pin-$i',
        channel: 'dev',
        seq: 100 + i,
        payloadSha256: 'e' * 64,
      );
    }
    final pinnedSnap = await store.read();
    for (var i = 0; i < 10; i++) {
      expect(pinnedSnap.processed.containsKey('pin-$i'), isTrue);
    }
    expect(pinnedSnap.processed['pin-9']!.state, 'inFlight');
  });

  test('outbox dedupes receiptIds, prefers dropping progress and removes acks',
      () async {
    final store = CommandDeliveryStore(rootDir: sandbox);
    for (var i = 0; i < 495; i++) {
      await store.enqueueReceipt(<String, dynamic>{
        'receiptId': 'term-$i',
        'state': 'applied',
      });
    }
    for (var i = 0; i < 10; i++) {
      await store.enqueueReceipt(<String, dynamic>{
        'receiptId': 'prog-$i',
        'state': 'downloading',
      });
    }
    var snap = await store.read();
    expect(snap.outboxReceipts, hasLength(kMaxOutboxReceipts));
    final ids = snap.outboxReceipts.map((r) => r['receiptId']).toSet();
    // Only 5 of the 10 progress receipts should have been dropped first.
    expect(ids.where((id) => id.toString().startsWith('prog-')), hasLength(5));
    expect(ids.contains('term-0'), isTrue);

    // Dedupe on receiptId.
    await store.enqueueReceipt(<String, dynamic>{
      'receiptId': 'term-0',
      'state': 'failed',
    });
    snap = await store.read();
    expect(snap.outboxReceipts.where((r) => r['receiptId'] == 'term-0'),
        hasLength(1));

    await store.removeAckedReceipts(<String>['term-0', 'prog-0', 'missing']);
    snap = await store.read();
    expect(snap.outboxReceipts.any((r) => r['receiptId'] == 'term-0'), isFalse);
  });

  test('corrupt JSON is backed up to .corrupt and reset to empty state',
      () async {
    final file = File(p.join(sandbox.path, 'command_delivery.json'));
    await file.writeAsString('{ broken json ,,,');
    final store = CommandDeliveryStore(rootDir: sandbox);
    final snap = await store.read();
    expect(snap.processed, isEmpty);
    expect(snap.outboxReceipts, isEmpty);
    expect(snap.lastSeqByChannel, isEmpty);
    expect(await File('${file.path}.corrupt').exists(), isTrue);
    expect(await file.exists(), isFalse);

    await store.beginCommand(
      commandId: 'cmd-after-corrupt',
      channel: 'prod',
      seq: 1,
      payloadSha256: 'f' * 64,
    );
    expect((await store.read()).inFlightCommandId, 'cmd-after-corrupt');
    expect(jsonDecode(await file.readAsString()), isA<Map<String, dynamic>>());
  });
}
