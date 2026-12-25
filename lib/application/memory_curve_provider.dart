// Dart imports:

// Package imports:
import 'package:injectable/injectable.dart';

// Project imports:
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/srs_provider.dart';
import 'package:turna/core/fsrs_engine.dart';
import 'package:turna/domain/repositories/i_review_history_store.dart';
import 'package:turna/domain/review/review_history.dart';
import 'package:turna/domain/course/srs_word.dart';

/// Computes the memory-curve / retention snapshot shown on the profile stats
/// dashboard. Reads current SRS state from [SrsProvider] + [GrammarReviewProvider]
/// (in-memory caches) and per-card review history from [IReviewHistoryStore].
///
/// Retention model (ADR 0028): for each reviewed card, \(R = R_{\text{FSRS}}(t,S)\)
/// using true [SrsWord.stability] when present (fallback: intervalDays). The
/// aggregate is the mean \(R\) across reviewed cards. Maturity chips are
/// **workload buckets only** — not a four-stage “mastered” graduation.
@lazySingleton
class MemoryCurveProvider {
  MemoryCurveProvider(this._reviewDao, this._srs, this._grammar);

  final IReviewHistoryStore _reviewDao;
  final SrsProvider _srs;
  final GrammarReviewProvider _grammar;

  /// Shared FSRS math for \(R(t,S)\) (no fuzz / no side effects).
  final FsrsEngine _scheduler = FsrsEngine(enableFuzzing: false);

  /// Interval buckets (days) used to bin the empirical retention curve.
  static const List<int> intervalBuckets = [1, 4, 7, 14, 21, 30, 60, 90, 180];

  Future<MemoryCurveSnapshot> snapshot() => _snapshotForPrefix(null);

  /// Compute the same metrics for one imported Anki deck. The prefix filter
  /// keeps the deck panel a true subset of the global dashboard.
  Future<MemoryCurveSnapshot> snapshotForImportId(String importId) =>
      _snapshotForPrefix('anki-$importId-');

  Future<MemoryCurveSnapshot> _snapshotForPrefix(String? prefix) async {
    final now = DateTime.now();

    // Start SQL-side retention bucket aggregation immediately (O(9 rows) instead
    // of loading the entire review_events table into Dart memory).
    final Future<({List<RetentionPoint> curve, int totalReviews})>
        retentionFuture = prefix == null
            ? _reviewDao
                .retentionByIntervalBucket(
                  DateTime.fromMillisecondsSinceEpoch(0),
                  now.add(const Duration(days: 1)),
                  filter: ReviewHistoryFilter(languageCode: _srs.languageFilter),
                )
                .then((rows) => (
                      curve: [
                        for (final row in rows)
                          RetentionPoint(
                            intervalBucketDays: row.intervalBucketDays,
                            retention:
                                row.total == 0 ? 0 : row.recalled / row.total,
                            sampleSize: row.total,
                          ),
                      ],
                      totalReviews:
                          rows.fold<int>(0, (n, row) => n + row.total),
                    ))
            : _reviewDao.allEvents().then((allEvents) {
                final bucketRecalled = <int, int>{};
                final bucketTotal = <int, int>{};
                var matchedCount = 0;
                for (final e in allEvents) {
                  if (!e.cardId.startsWith(prefix)) continue;
                  matchedCount++;
                  final b = _bucketFor(e.prevIntervalDays);
                  bucketTotal[b] = (bucketTotal[b] ?? 0) + 1;
                  if (e.recalled) {
                    bucketRecalled[b] = (bucketRecalled[b] ?? 0) + 1;
                  }
                }
                final curve = <RetentionPoint>[];
                for (final b in intervalBuckets) {
                  final total = bucketTotal[b] ?? 0;
                  if (total == 0) continue;
                  final recalled = bucketRecalled[b] ?? 0;
                  curve.add(RetentionPoint(
                    intervalBucketDays: b,
                    retention: recalled / total,
                    sampleSize: total,
                  ));
                }
                return (curve: curve, totalReviews: matchedCount);
              });

    // Single pass across all SRS + grammar cards for retention, mastery,
    // forecast, and maturity buckets.
    var retentionSum = 0.0;
    var masterySum = 0.0;
    var tracked = 0;
    var totalCards = 0;
    var dueToday = 0;
    var due7Days = 0;
    var due30Days = 0;
    var newCards = 0;
    var young = 0;
    var mature = 0;
    var leech = 0;

    void visit(Iterable<SrsWord> words) {
      for (final w in words) {
        if (prefix != null && !w.wordId.startsWith(prefix)) continue;
        totalCards++;
        if (w.lastReviewedAt != null) {
          final rm = _scheduler.retrievabilityAndMastery(w, now: now);
          retentionSum += rm.retrievability;
          masterySum += rm.mastery;
          tracked++;
        }
        final diffDays = w.dueAt.difference(now).inMinutes / 1440.0;
        if (diffDays <= 0) dueToday++;
        if (diffDays <= 7) due7Days++;
        if (diffDays <= 30) due30Days++;

        if (w.isLeech) {
          leech++;
        } else if (w.reps == 0) {
          newCards++;
        } else if (w.intervalDays < 21) {
          young++;
        } else {
          mature++;
        }
      }
    }

    visit(_srs.state.values);
    visit(_grammar.state.values);

    final currentRetention = tracked > 0 ? retentionSum / tracked : 1.0;
    final meanMastery = tracked > 0 ? masterySum / tracked : 0.0;
    final retention = await retentionFuture;

    return MemoryCurveSnapshot(
      currentRetention: currentRetention,
      meanMastery: meanMastery,
      trackedCards: tracked,
      totalCards: totalCards,
      forecast: Forecast(
          dueToday: dueToday, due7Days: due7Days, due30Days: due30Days),
      maturity: MaturityBreakdown(
        newCards: newCards,
        young: young,
        mature: mature,
        leech: leech,
      ),
      retentionByInterval: retention.curve,
      totalReviews: retention.totalReviews,
    );
  }

  int _bucketFor(int intervalDays) {
    for (final b in intervalBuckets) {
      if (intervalDays <= b) return b;
    }
    return intervalBuckets.last;
  }
}

/// Immutable snapshot of memory-curve metrics for the stats dashboard.
class MemoryCurveSnapshot {
  final double currentRetention; // 0..1 predicted recall (mean R)
  /// Continuous mastery mean in [0,1] — not a discrete stage fraction.
  final double meanMastery;
  final int trackedCards; // cards with a lastReviewedAt
  final int totalCards; // all registered SRS items
  final Forecast forecast;
  final MaturityBreakdown maturity;
  final List<RetentionPoint> retentionByInterval;
  final int totalReviews;

  const MemoryCurveSnapshot({
    required this.currentRetention,
    this.meanMastery = 0.0,
    required this.trackedCards,
    required this.totalCards,
    required this.forecast,
    required this.maturity,
    required this.retentionByInterval,
    required this.totalReviews,
  });
}

class Forecast {
  final int dueToday;
  final int due7Days;
  final int due30Days;
  const Forecast({
    required this.dueToday,
    required this.due7Days,
    required this.due30Days,
  });
}

class MaturityBreakdown {
  final int newCards;
  final int young;
  final int mature;
  final int leech;
  const MaturityBreakdown({
    required this.newCards,
    required this.young,
    required this.mature,
    required this.leech,
  });
}

class RetentionPoint {
  final int intervalBucketDays;
  final double retention; // 0..1
  final int sampleSize;
  const RetentionPoint({
    required this.intervalBucketDays,
    required this.retention,
    required this.sampleSize,
  });
}
