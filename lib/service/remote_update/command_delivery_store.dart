import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/core/logger.dart';

const String kCommandDeliveryFormat = 'turna-command-delivery/1';
const int kMaxProcessedCommands = 200;
const int kMaxOutboxReceipts = 500;
const String kCommandStateInFlight = 'inFlight';

const Set<String> _terminalStates = <String>{
  'applied',
  'failed',
  'rejected',
  'rejected_replay',
  'rolled_back',
  'cancelled',
  'already_applied',
};

/// Durable per-command execution record.
class ProcessedCommandEntry {
  const ProcessedCommandEntry({
    required this.state,
    required this.updatedAt,
    this.payloadHash,
    this.receipt,
  });

  final String state;
  final String? payloadHash;
  final DateTime updatedAt;
  final Map<String, dynamic>? receipt;

  bool get isTerminal => state != kCommandStateInFlight;

  ProcessedCommandEntry copyWith({
    String? state,
    DateTime? updatedAt,
    String? payloadHash,
    Map<String, dynamic>? receipt,
  }) =>
      ProcessedCommandEntry(
        state: state ?? this.state,
        updatedAt: updatedAt ?? this.updatedAt,
        payloadHash: payloadHash ?? this.payloadHash,
        receipt: receipt ?? this.receipt,
      );

  Map<String, dynamic> toJson() => <String, dynamic>{
        'state': state,
        if (payloadHash != null) 'payloadHash': payloadHash,
        'updatedAt': updatedAt.toUtc().toIso8601String(),
        if (receipt != null) 'receipt': receipt,
      };

  static ProcessedCommandEntry? fromJson(Object? value) {
    if (value is! Map) return null;
    final map = <String, dynamic>{};
    for (final entry in value.entries) {
      if (entry.key is! String) return null;
      map[entry.key as String] = entry.value;
    }
    final state = map['state'];
    final updatedRaw = map['updatedAt'];
    if (state is! String || updatedRaw is! String) return null;
    final updatedAt = DateTime.tryParse(updatedRaw);
    if (updatedAt == null) return null;
    final payloadHash = map['payloadHash'];
    Map<String, dynamic>? receipt;
    final rawReceipt = map['receipt'];
    if (rawReceipt is Map) {
      receipt = _toStringMap(rawReceipt);
    }
    return ProcessedCommandEntry(
      state: state,
      updatedAt: updatedAt.toUtc(),
      payloadHash: payloadHash is String ? payloadHash : null,
      receipt: receipt,
    );
  }
}

/// Immutable view of the persisted command delivery state.
class CommandDeliverySnapshot {
  const CommandDeliverySnapshot({
    this.lastSeqByChannel = const <String, int>{},
    this.processed = const <String, ProcessedCommandEntry>{},
    this.inFlightCommandId,
    this.outboxReceipts = const <Map<String, dynamic>>[],
  });

  final Map<String, int> lastSeqByChannel;
  final Map<String, ProcessedCommandEntry> processed;
  final String? inFlightCommandId;
  final List<Map<String, dynamic>> outboxReceipts;

  CommandDeliverySnapshot copyWith({
    Map<String, int>? lastSeqByChannel,
    Map<String, ProcessedCommandEntry>? processed,
    String? inFlightCommandId,
    bool clearInFlight = false,
    List<Map<String, dynamic>>? outboxReceipts,
  }) =>
      CommandDeliverySnapshot(
        lastSeqByChannel: lastSeqByChannel ?? this.lastSeqByChannel,
        processed: processed ?? this.processed,
        inFlightCommandId: clearInFlight
            ? null
            : (inFlightCommandId ?? this.inFlightCommandId),
        outboxReceipts: outboxReceipts ?? this.outboxReceipts,
      );

  Map<String, dynamic> toJson() => <String, dynamic>{
        'format': kCommandDeliveryFormat,
        'lastSeqByChannel': lastSeqByChannel,
        'processed': <String, dynamic>{
          for (final entry in processed.entries)
            entry.key: entry.value.toJson(),
        },
        if (inFlightCommandId != null) 'inFlightCommandId': inFlightCommandId,
        'outboxReceipts': outboxReceipts,
      };
}

/// Durable store for command monotonicity, dedupe, crash recovery and receipts.
///
/// Every public read-modify-write runs through a serialized in-process Future
/// chain and persists via write-to-`.tmp` + atomic rename, so concurrent callers
/// never lose updates.
class CommandDeliveryStore {
  CommandDeliveryStore({
    Directory? rootDir,
    Future<Directory> Function()? directoryProvider,
  })  : assert(rootDir != null || directoryProvider != null,
            'rootDir or directoryProvider is required'),
        _rootDir = rootDir,
        _directoryProvider = directoryProvider;

  final Directory? _rootDir;
  final Future<Directory> Function()? _directoryProvider;

  Future<void> _tail = Future<void>.value();

  Future<File> _file() async {
    final provider = _directoryProvider;
    final root = _rootDir;
    final dir = provider != null ? await provider() : root!;
    return File(p.join(dir.path, 'command_delivery.json'));
  }

  Future<CommandDeliverySnapshot> read() => _synchronized(_readUnsafe);

  Future<CommandDeliverySnapshot> load() => read();

  Future<void> beginCommand({
    required String commandId,
    required String channel,
    required int seq,
    required String payloadSha256,
    Map<String, dynamic>? initialReceipt,
  }) =>
      _synchronized(() async {
        final current = await _readUnsafe();
        final processed = Map<String, ProcessedCommandEntry>.from(
          current.processed,
        );
        final lastSeq = Map<String, int>.from(current.lastSeqByChannel);
        final previous = lastSeq[channel] ?? 0;
        lastSeq[channel] = seq > previous ? seq : previous;
        processed[commandId] = ProcessedCommandEntry(
          state: kCommandStateInFlight,
          payloadHash: payloadSha256,
          updatedAt: DateTime.now().toUtc(),
        );
        final outbox = <Map<String, dynamic>>[
          for (final r in current.outboxReceipts) Map<String, dynamic>.from(r),
        ];
        if (initialReceipt != null) {
          _appendDeduped(outbox, initialReceipt);
        }
        _evictProcessed(processed, pinnedCommandId: commandId);
        final trimmed = _trimOutbox(outbox);
        await _writeUnsafe(
          CommandDeliverySnapshot(
            lastSeqByChannel: lastSeq,
            processed: processed,
            inFlightCommandId: commandId,
            outboxReceipts: trimmed,
          ),
        );
      });

  Future<void> completeCommand({
    required String commandId,
    required String channel,
    required int seq,
    required String state,
    Map<String, dynamic>? terminalReceipt,
  }) =>
      _synchronized(() async {
        final current = await _readUnsafe();
        final processed = Map<String, ProcessedCommandEntry>.from(
          current.processed,
        );
        final lastSeq = Map<String, int>.from(current.lastSeqByChannel);
        final previous = lastSeq[channel] ?? 0;
        lastSeq[channel] = seq > previous ? seq : previous;
        final prior = processed[commandId];
        processed[commandId] = ProcessedCommandEntry(
          state: state,
          payloadHash: prior?.payloadHash,
          updatedAt: DateTime.now().toUtc(),
          receipt: terminalReceipt ?? prior?.receipt,
        );
        final outbox = <Map<String, dynamic>>[
          for (final r in current.outboxReceipts) Map<String, dynamic>.from(r),
        ];
        if (terminalReceipt != null) {
          _appendDeduped(outbox, terminalReceipt);
        }
        _evictProcessed(processed, pinnedCommandId: null);
        final trimmed = _trimOutbox(outbox);
        await _writeUnsafe(
          CommandDeliverySnapshot(
            lastSeqByChannel: lastSeq,
            processed: processed,
            inFlightCommandId: current.inFlightCommandId == commandId
                ? null
                : current.inFlightCommandId,
            outboxReceipts: trimmed,
          ),
        );
      });

  Future<void> enqueueReceipt(Map<String, dynamic> receipt) =>
      _synchronized(() async {
        final current = await _readUnsafe();
        final outbox = <Map<String, dynamic>>[
          for (final r in current.outboxReceipts) Map<String, dynamic>.from(r),
        ];
        _appendDeduped(outbox, receipt);
        final trimmed = _trimOutbox(outbox);
        await _writeUnsafe(current.copyWith(outboxReceipts: trimmed));
      });

  Future<void> removeAckedReceipts(Iterable<String> ackedIds) =>
      _synchronized(() async {
        final ids = ackedIds.toSet();
        if (ids.isEmpty) return;
        final current = await _readUnsafe();
        final remaining = <Map<String, dynamic>>[
          for (final r in current.outboxReceipts)
            if (!ids.contains(r['receiptId'])) r,
        ];
        await _writeUnsafe(current.copyWith(outboxReceipts: remaining));
      });

  /// Clears a stale in-flight marker without altering command history.
  Future<void> clearInFlightCommand() => _synchronized(() async {
        final current = await _readUnsafe();
        if (current.inFlightCommandId == null) return;
        await _writeUnsafe(current.copyWith(clearInFlight: true));
      });

  Future<T> _synchronized<T>(Future<T> Function() action) {
    final completer = Completer<T>();
    _tail = _tail.then((_) async {
      try {
        completer.complete(await action());
      } catch (error, stackTrace) {
        completer.completeError(error, stackTrace);
      }
    });
    return completer.future;
  }

  Future<CommandDeliverySnapshot> _readUnsafe() async {
    final file = await _file();
    if (!await file.exists()) return const CommandDeliverySnapshot();
    try {
      final raw = await file.readAsString();
      final decoded = jsonDecode(raw);
      if (decoded is! Map || decoded['format'] != kCommandDeliveryFormat) {
        throw const FormatException('Unsupported command delivery document');
      }
      return _snapshotFromMap(decoded);
    } catch (error) {
      logger.w('Corrupt command delivery store; backing up and resetting',
          error: error);
      try {
        final backup = File('${file.path}.corrupt');
        if (await backup.exists()) await backup.delete();
        await file.copy(backup.path);
        await file.delete();
      } catch (backupError) {
        logger.w('Failed to back up corrupt command store', error: backupError);
      }
      return const CommandDeliverySnapshot();
    }
  }

  CommandDeliverySnapshot _snapshotFromMap(Map<dynamic, dynamic> decoded) {
    final lastSeq = <String, int>{};
    final rawLastSeq = decoded['lastSeqByChannel'];
    if (rawLastSeq is Map) {
      for (final entry in rawLastSeq.entries) {
        if (entry.key is String &&
            entry.value is int &&
            (entry.value as int) >= 0) {
          lastSeq[entry.key as String] = entry.value as int;
        }
      }
    }
    final processed = <String, ProcessedCommandEntry>{};
    final rawProcessed = decoded['processed'];
    if (rawProcessed is Map) {
      for (final entry in rawProcessed.entries) {
        final key = entry.key;
        final parsed = ProcessedCommandEntry.fromJson(entry.value);
        if (key is String && parsed != null) {
          processed[key] = parsed;
        }
      }
    }
    final inFlight = decoded['inFlightCommandId'];
    final outbox = <Map<String, dynamic>>[];
    final rawOutbox = decoded['outboxReceipts'];
    if (rawOutbox is List) {
      for (final item in rawOutbox) {
        final map = item is Map ? _toStringMap(item) : null;
        if (map != null) _appendDeduped(outbox, map);
      }
    }
    _evictProcessed(processed,
        pinnedCommandId: inFlight is String ? inFlight : null);
    return CommandDeliverySnapshot(
      lastSeqByChannel: Map<String, int>.unmodifiable(lastSeq),
      processed: Map<String, ProcessedCommandEntry>.unmodifiable(processed),
      inFlightCommandId: inFlight is String ? inFlight : null,
      outboxReceipts: List<Map<String, dynamic>>.unmodifiable(
        outbox.map((r) => Map<String, dynamic>.unmodifiable(r)),
      ),
    );
  }

  Future<void> _writeUnsafe(CommandDeliverySnapshot snapshot) async {
    final file = await _file();
    await file.parent.create(recursive: true);
    final temp = File('${file.path}.tmp');
    await temp.writeAsString(jsonEncode(snapshot.toJson()), flush: true);
    await temp.rename(file.path);
  }

  static void _evictProcessed(
    Map<String, ProcessedCommandEntry> processed, {
    required String? pinnedCommandId,
  }) {
    if (processed.length <= kMaxProcessedCommands) return;
    final candidates = processed.entries
        .where(
          (entry) =>
              entry.value.state != kCommandStateInFlight &&
              entry.key != pinnedCommandId,
        )
        .toList()
      ..sort((a, b) {
        final cmp = a.value.updatedAt.compareTo(b.value.updatedAt);
        return cmp != 0 ? cmp : a.key.compareTo(b.key);
      });
    var overflow = processed.length - kMaxProcessedCommands;
    for (final entry in candidates) {
      if (overflow <= 0) break;
      processed.remove(entry.key);
      overflow--;
    }
  }

  static void _appendDeduped(
    List<Map<String, dynamic>> outbox,
    Map<String, dynamic> receipt,
  ) {
    final copy = Map<String, dynamic>.from(receipt);
    final receiptId = copy['receiptId'];
    if (receiptId is String && receiptId.isNotEmpty) {
      for (final existing in outbox) {
        if (existing['receiptId'] == receiptId) return;
      }
    }
    outbox.add(copy);
  }

  static List<Map<String, dynamic>> _trimOutbox(
    List<Map<String, dynamic>> outbox,
  ) {
    if (outbox.length <= kMaxOutboxReceipts) return outbox;
    final overflow = outbox.length - kMaxOutboxReceipts;
    final dropIndexes = <int>{};
    for (var i = 0; i < outbox.length && dropIndexes.length < overflow; i++) {
      if (!_isTerminalReceipt(outbox[i])) dropIndexes.add(i);
    }
    if (dropIndexes.length < overflow) {
      for (var i = 0; i < outbox.length && dropIndexes.length < overflow; i++) {
        dropIndexes.add(i);
      }
    }
    return <Map<String, dynamic>>[
      for (var i = 0; i < outbox.length; i++)
        if (!dropIndexes.contains(i)) outbox[i],
    ];
  }

  static bool _isTerminalReceipt(Map<String, dynamic> receipt) {
    if (receipt['terminal'] == true) return true;
    if (receipt['terminal'] == false) return false;
    final state = receipt['state'];
    if (state is String) return _terminalStates.contains(state);
    return true;
  }
}

Map<String, dynamic>? _toStringMap(Map<dynamic, dynamic> value) {
  final result = <String, dynamic>{};
  for (final entry in value.entries) {
    if (entry.key is! String) return null;
    result[entry.key as String] = entry.value;
  }
  return result;
}
