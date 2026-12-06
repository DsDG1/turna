// Dart imports:
import 'dart:math';
import 'dart:typed_data';

// Package imports:
import 'package:fsrs/fsrs.dart' as fsrs;

// Project imports:
import 'package:turna/domain/review/review_history.dart';

/// Minimum review events before local weight fitting is allowed.
const int kFsrsOptimizeMinReviews = 300;

/// Result of a local FSRS weight fit attempt (ADR 0029).
class FsrsOptimizeResult {
  final bool accepted;
  final List<double> parameters;
  final double baselineLoss;
  final double optimizedLoss;
  final int reviewCount;
  final int cardCount;
  final String message;

  const FsrsOptimizeResult({
    required this.accepted,
    required this.parameters,
    required this.baselineLoss,
    required this.optimizedLoss,
    required this.reviewCount,
    required this.cardCount,
    required this.message,
  });
}

/// One review step for training (binary: fail/pass).
class FsrsTrainReview {
  final double deltaDays;
  final bool recalled;
  const FsrsTrainReview({required this.deltaDays, required this.recalled});
}

/// Per-card chronological review sequence.
class FsrsTrainCard {
  final List<FsrsTrainReview> reviews;
  const FsrsTrainCard(this.reviews);
}

/// Lite local FSRS parameter fitter (pure Dart, no FFI).
///
/// Uses binary cross-entropy on pass/fail labels and projected gradient
/// descent with package bound constraints. Accepts new weights only when
/// train loss improves by [minRelativeImprove].
///
/// The forward simulation mirrors the fsrs 2.0.1 scheduler the fitted
/// weights are fed back into, formula for formula (see `_simulateCard`):
/// FSRS-5 initial S/D, the damped w[7] mean-reversion difficulty update,
/// the recall/lapse stability recursions including the w[17]·w[18]
/// short-term cap, and the 0.9-anchored forgetting curve. A fit against a
/// divergent model would tune weights that degrade real scheduling.
///
/// Weights the binary model never exercises are neither trained nor
/// consumed: w[15] (hard penalty), w[16] (easy bonus), w[19] (short-term
/// learning-step increase — training deltas are day-scale).
class FsrsLiteOptimizer {
  FsrsLiteOptimizer({
    this.minReviews = kFsrsOptimizeMinReviews,
    this.epochs = 40,
    this.learningRate = 0.02,
    this.minRelativeImprove = 0.005,
  });

  final int minReviews;
  final int epochs;
  final double learningRate;
  final double minRelativeImprove;

  /// Package `stabilityMin` (fsrs 2.0.1).
  static const double _stabilityMin = 0.001;
  static const double _rMin = 1e-6;
  static const double _rMax = 1.0 - 1e-6;
  static final double _ln09 = log(0.9);

  /// Build train cards from flat review history (oldest-first preferred).
  static List<FsrsTrainCard> cardsFromEvents(List<ReviewEventRecord> events) {
    final byCard = <String, List<ReviewEventRecord>>{};
    for (final e in events) {
      byCard.putIfAbsent(e.cardId, () => []).add(e);
    }
    final cards = <FsrsTrainCard>[];
    for (final list in byCard.values) {
      final len = list.length;
      if (len < 2) continue;
      // Avoid O(K log K) sort when events arrive already sorted oldest-first.
      var sorted = true;
      for (var i = 1; i < len; i++) {
        if (list[i].reviewedAt.isBefore(list[i - 1].reviewedAt)) {
          sorted = false;
          break;
        }
      }
      if (!sorted) {
        list.sort((a, b) => a.reviewedAt.compareTo(b.reviewedAt));
      }
      final reviews = List<FsrsTrainReview>.generate(len, (i) {
        final cur = list[i];
        final delta = i == 0
            ? 0.0
            : max(
                0.0,
                cur.reviewedAt.difference(list[i - 1].reviewedAt).inMinutes /
                    1440.0,
              );
        return FsrsTrainReview(
          deltaDays: delta,
          recalled: cur.recalled,
        );
      }, growable: false);
      cards.add(FsrsTrainCard(reviews));
    }
    return cards;
  }

  int countReviews(List<FsrsTrainCard> cards) =>
      cards.fold<int>(0, (n, c) => n + c.reviews.length);

  /// Fit weights. Returns [FsrsOptimizeResult]; never throws on empty data.
  ///
  /// Uses exact reverse-mode automatic differentiation (BPTT) over flat
  /// typed-data buffers with hoisted per-epoch constants — mathematically
  /// mirroring the fsrs 2.0.1 forward recursion while avoiding 18× redundant
  /// finite-difference simulations and per-card list allocations.
  FsrsOptimizeResult optimize(List<ReviewEventRecord> events) {
    final cards = cardsFromEvents(events);
    final nReviews = countReviews(cards);
    final defaults = List<double>.from(fsrs.defaultParameters);

    if (nReviews < minReviews) {
      return FsrsOptimizeResult(
        accepted: false,
        parameters: defaults,
        baselineLoss: 0,
        optimizedLoss: 0,
        reviewCount: nReviews,
        cardCount: cards.length,
        message: 'need_more_reviews',
      );
    }

    // Flatten card sequences once into contiguous typed arrays for cache
    // locality and zero per-step object indirection.
    final cardCount = cards.length;
    final cardStarts = Int32List(cardCount + 1);
    final deltaDays = Float64List(nReviews);
    final recalled = Uint8List(nReviews);
    var offset = 0;
    var maxCardLen = 0;
    for (var c = 0; c < cardCount; c++) {
      cardStarts[c] = offset;
      final revs = cards[c].reviews;
      final len = revs.length;
      if (len > maxCardLen) maxCardLen = len;
      for (var i = 0; i < len; i++) {
        deltaDays[offset] = revs[i].deltaDays;
        recalled[offset] = revs[i].recalled ? 1 : 0;
        offset++;
      }
    }
    cardStarts[cardCount] = offset;

    final wLen = defaults.length;
    final w = Float64List.fromList(defaults);
    final lower = Float64List.fromList(fsrs.lowerBoundsParameters);
    final upper = Float64List.fromList(fsrs.upperBoundsParameters);
    final grad = Float64List(wLen);

    // Reusable per-step forward-trace scratch buffers (sized to longest card).
    final sBuf = Float64List(maxCardLen);
    final dBuf = Float64List(maxCardLen);
    final uBuf = Float64List(maxCardLen);
    final lnUBuf = Float64List(maxCardLen);
    final rRawBuf = Float64List(maxCardLen);
    final rBuf = Float64List(maxCardLen);
    final lnSsBuf = Float64List(maxCardLen);
    final aux1Buf = Float64List(maxCardLen); // recall: sPow | lapse: dPow
    final aux2Buf = Float64List(maxCardLen); // recall: expR | lapse: s1Pow
    final aux3Buf = Float64List(maxCardLen); // recall: inc  | lapse: expR
    final aux4Buf = Float64List(maxCardLen); // lapse: longTerm
    final aux5Buf = Float64List(maxCardLen); // lapse: lnD
    final aux6Buf = Float64List(maxCardLen); // lapse: lnS1
    final sNextRawBuf = Float64List(maxCardLen);
    final dTargetBuf = Float64List(maxCardLen);
    final dNextRawBuf = Float64List(maxCardLen);
    final lapseUseLongBuf = Uint8List(maxCardLen);

    double? baselineLoss;
    final invCardCount = 1.0 / cardCount;

    for (var epoch = 0; epoch < epochs; epoch++) {
      grad.fillRange(0, wLen, 0.0);

      // Hoist all weight-only terms once per epoch.
      final w0 = w[0];
      final w2 = w[2];
      final w4 = w[4];
      final w5 = w[5];
      final w6 = w[6];
      final w7 = w[7];
      final w9 = w[9];
      final w10 = w[10];
      final w11 = w[11];
      final w12 = w[12];
      final w13 = w[13];
      final w14 = w[14];
      final w17 = w[17];
      final w18 = w[18];
      final w20 = w[20];

      final exp2w5 = exp(2.0 * w5);
      final exp3w5 = exp(3.0 * w5);
      final rawD0Good = w4 - exp2w5 + 1.0;
      final d0Good = rawD0Good.clamp(1.0, 10.0);
      final d0GoodActive = rawD0Good > 1.0 && rawD0Good < 10.0;
      final rawD0Again = w4;
      final d0Again = rawD0Again.clamp(1.0, 10.0);
      final d0AgainActive = rawD0Again > 1.0 && rawD0Again < 10.0;
      final rawD0Easy = w4 - exp3w5 + 1.0;
      final d0Easy = rawD0Easy.clamp(1.0, 10.0);
      final d0EasyActive = rawD0Easy > 1.0 && rawD0Easy < 10.0;

      final w7Easy = w7 * d0Easy;
      final oneMinusW7 = 1.0 - w7;
      final deltaAgain = 2.0 * w6 / 9.0;
      final expW8 = exp(w[8]);
      final shortCapMul = exp(-w17 * w18);

      final w20Clamped = w20.clamp(0.1, 0.8);
      final w20Active = w20 > 0.1 && w20 < 0.8;
      final decay = -w20Clamped;
      final factorPlus1 = exp(_ln09 / decay);
      final factor = factorPlus1 - 1.0;
      final dFactorDDecay = factorPlus1 * (-_ln09 / (decay * decay));

      var epochLoss = 0.0;
      var epochSamples = 0;
      var gD0Easy = 0.0;
      var gDecayTotal = 0.0;

      for (var c = 0; c < cardCount; c++) {
        final start = cardStarts[c];
        final len = cardStarts[c + 1] - start;
        if (len < 2) continue;

        // Forward pass for card c.
        final firstRec = recalled[start] != 0;
        var s = firstRec ? w2 : w0;
        var d = firstRec ? d0Good : d0Again;
        sBuf[0] = s;
        dBuf[0] = d;

        final lastIdx = len - 1;
        for (var i = 1; i < len; i++) {
          final idx = start + i;
          final t = deltaDays[idx];
          final rec = recalled[idx] != 0;

          final ss = s > _stabilityMin ? s : _stabilityMin;
          final u = 1.0 + factor * t / ss;
          final lnU = u == 1.0 ? 0.0 : log(u);
          final rRaw = u == 1.0 ? 1.0 : exp(decay * lnU);
          final r = rRaw < _rMin ? _rMin : (rRaw > _rMax ? _rMax : rRaw);

          epochLoss += rec ? -log(r) : -log(1.0 - r);
          epochSamples++;

          uBuf[i] = u;
          lnUBuf[i] = lnU;
          rRawBuf[i] = rRaw;
          rBuf[i] = r;

          if (i < lastIdx) {
            final oneMinusR = 1.0 - r;
            double sNextRaw;
            if (rec) {
              final lnSs = log(ss);
              final sPow = exp(-w9 * lnSs);
              final expR = exp(w10 * oneMinusR);
              final inc = expW8 * (11.0 - d) * sPow * (expR - 1.0);
              sNextRaw = s * (1.0 + inc);
              lnSsBuf[i] = lnSs;
              aux1Buf[i] = sPow;
              aux2Buf[i] = expR;
              aux3Buf[i] = inc;
            } else {
              final lnD = log(d);
              final lnS1 = log(s + 1.0);
              final dPow = exp(-w12 * lnD);
              final s1Pow = exp(w13 * lnS1);
              final expR = exp(w14 * oneMinusR);
              final longTerm = w11 * dPow * (s1Pow - 1.0) * expR;
              final shortTerm = s * shortCapMul;
              final useLong = longTerm <= shortTerm;
              sNextRaw = useLong ? longTerm : shortTerm;
              lapseUseLongBuf[i] = useLong ? 1 : 0;
              aux1Buf[i] = dPow;
              aux2Buf[i] = s1Pow;
              aux3Buf[i] = expR;
              aux4Buf[i] = longTerm;
              aux5Buf[i] = lnD;
              aux6Buf[i] = lnS1;
            }
            sNextRawBuf[i] = sNextRaw;
            s = sNextRaw > _stabilityMin ? sNextRaw : _stabilityMin;

            final target = rec ? d : d + (10.0 - d) * deltaAgain;
            final dNextRaw = w7Easy + oneMinusW7 * target;
            dTargetBuf[i] = target;
            dNextRawBuf[i] = dNextRaw;
            d = dNextRaw < 1.0 ? 1.0 : (dNextRaw > 10.0 ? 10.0 : dNextRaw);

            sBuf[i] = s;
            dBuf[i] = d;
          }
        }

        // Backward pass (BPTT) for card c.
        var gS = 0.0;
        var gD = 0.0;
        for (var i = lastIdx; i >= 1; i--) {
          final idx = start + i;
          final rec = recalled[idx] != 0;
          final sPrev = sBuf[i - 1];
          final dPrev = dBuf[i - 1];
          final r = rBuf[i];

          var gSPrev = 0.0;
          var gDPrev = 0.0;
          var gR = rec ? (-1.0 / r) : (1.0 / (1.0 - r));

          if (i < lastIdx) {
            // Backprop through d[i].
            final dNextRaw = dNextRawBuf[i];
            if (gD != 0.0 && dNextRaw > 1.0 && dNextRaw < 10.0) {
              final target = dTargetBuf[i];
              grad[7] += gD * (d0Easy - target);
              gD0Easy += gD * w7;
              final gTarget = gD * oneMinusW7;
              if (rec) {
                gDPrev += gTarget;
              } else {
                grad[6] += gTarget * (10.0 - dPrev) * (2.0 / 9.0);
                gDPrev += gTarget * (1.0 - deltaAgain);
              }
            }

            // Backprop through s[i].
            if (gS != 0.0 && sNextRawBuf[i] > _stabilityMin) {
              final oneMinusR = 1.0 - r;
              if (rec) {
                final sPow = aux1Buf[i];
                final expR = aux2Buf[i];
                final inc = aux3Buf[i];
                final gInc = gS * sPrev;
                gSPrev += gS * (1.0 + inc);
                grad[8] += gInc * inc;
                gDPrev += -gInc * expW8 * sPow * (expR - 1.0);
                if (sPrev > _stabilityMin) {
                  gSPrev += gInc * inc * (-w9 / sPrev);
                }
                grad[9] += gInc * inc * (-lnSsBuf[i]);
                final gExpR = gInc * expW8 * (11.0 - dPrev) * sPow * expR;
                grad[10] += gExpR * oneMinusR;
                gR += gExpR * (-w10);
              } else if (lapseUseLongBuf[i] != 0) {
                final dPow = aux1Buf[i];
                final s1Pow = aux2Buf[i];
                final expR = aux3Buf[i];
                final longTerm = aux4Buf[i];
                grad[11] += gS * dPow * (s1Pow - 1.0) * expR;
                gDPrev += gS * longTerm * (-w12 / dPrev);
                grad[12] += gS * longTerm * (-aux5Buf[i]);
                final gS1Pow = gS * w11 * dPow * expR * s1Pow;
                gSPrev += gS1Pow * (w13 / (sPrev + 1.0));
                grad[13] += gS1Pow * aux6Buf[i];
                grad[14] += gS * longTerm * oneMinusR;
                gR += gS * longTerm * (-w14);
              } else {
                final shortTerm = sPrev * shortCapMul;
                gSPrev += gS * shortCapMul;
                final gCap = gS * shortTerm;
                grad[17] += gCap * (-w18);
                grad[18] += gCap * (-w17);
              }
            }
          }

          // Backprop through retrievability r[i].
          final rRaw = rRawBuf[i];
          if (rRaw > _rMin && rRaw < _rMax) {
            final t = deltaDays[idx];
            final ss = sPrev > _stabilityMin ? sPrev : _stabilityMin;
            final u = uBuf[i];
            final gU = gR * decay * rRaw / u;
            if (sPrev > _stabilityMin) {
              gSPrev += gU * (-factor * t / (ss * ss));
            }
            if (w20Active) {
              final gFactor = gU * (t / ss);
              gDecayTotal += gR * rRaw * lnUBuf[i] + gFactor * dFactorDDecay;
            }
          }

          gS = gSPrev;
          gD = gDPrev;
        }

        // Backprop into initial state (i == 0).
        if (firstRec) {
          grad[2] += gS;
          if (d0GoodActive) {
            grad[4] += gD;
            grad[5] += gD * (-2.0 * exp2w5);
          }
        } else {
          grad[0] += gS;
          if (d0AgainActive) {
            grad[4] += gD;
          }
        }
      }

      baselineLoss ??= epochSamples == 0 ? 0.0 : epochLoss / epochSamples;
      if (epochSamples == 0) break;

      if (d0EasyActive) {
        grad[4] += gD0Easy;
        grad[5] += gD0Easy * (-3.0 * exp3w5);
      }
      if (w20Active) {
        grad[20] += -gDecayTotal;
      }

      final step = learningRate * invCardCount;
      for (var i = 0; i < wLen; i++) {
        final next = w[i] - step * grad[i];
        final lo = lower[i];
        final hi = upper[i];
        w[i] = next < lo ? lo : (next > hi ? hi : next);
      }
    }

    final resolvedBaseline =
        baselineLoss ?? _meanLossFlat(cardStarts, deltaDays, recalled, w);
    final optimizedLoss = _meanLossFlat(cardStarts, deltaDays, recalled, w);
    final improved =
        optimizedLoss < resolvedBaseline * (1.0 - minRelativeImprove);

    return FsrsOptimizeResult(
      accepted: improved,
      parameters: improved ? List<double>.from(w) : defaults,
      baselineLoss: resolvedBaseline,
      optimizedLoss: optimizedLoss,
      reviewCount: nReviews,
      cardCount: cardCount,
      message: improved ? 'accepted' : 'no_improvement',
    );
  }

  /// Forward-only mean BCE loss on flattened card arrays, mirroring the
  /// fsrs 2.0.1 scheduler formula for formula.
  double _meanLossFlat(
    Int32List cardStarts,
    Float64List deltaDays,
    Uint8List recalled,
    Float64List w,
  ) {
    final w0 = w[0];
    final w2 = w[2];
    final w4 = w[4];
    final w5 = w[5];
    final w6 = w[6];
    final w7 = w[7];
    final w9 = w[9];
    final w10 = w[10];
    final w11 = w[11];
    final w12 = w[12];
    final w13 = w[13];
    final w14 = w[14];

    final d0Good = (w4 - exp(2.0 * w5) + 1.0).clamp(1.0, 10.0);
    final d0Again = w4.clamp(1.0, 10.0);
    final d0Easy = (w4 - exp(3.0 * w5) + 1.0).clamp(1.0, 10.0);
    final w7Easy = w7 * d0Easy;
    final oneMinusW7 = 1.0 - w7;
    final deltaAgain = 2.0 * w6 / 9.0;
    final expW8 = exp(w[8]);
    final shortCapMul = exp(-w[17] * w[18]);
    final decay = -w[20].clamp(0.1, 0.8);
    final factor = exp(_ln09 / decay) - 1.0;

    var loss = 0.0;
    var n = 0;
    final cardCount = cardStarts.length - 1;
    for (var c = 0; c < cardCount; c++) {
      final start = cardStarts[c];
      final len = cardStarts[c + 1] - start;
      if (len < 2) continue;

      final firstRec = recalled[start] != 0;
      var s = firstRec ? w2 : w0;
      var d = firstRec ? d0Good : d0Again;
      final lastIdx = len - 1;

      for (var i = 1; i < len; i++) {
        final idx = start + i;
        final t = deltaDays[idx];
        final rec = recalled[idx] != 0;
        final ss = s > _stabilityMin ? s : _stabilityMin;
        final u = 1.0 + factor * t / ss;
        final rRaw = u == 1.0 ? 1.0 : exp(decay * log(u));
        final r = rRaw < _rMin ? _rMin : (rRaw > _rMax ? _rMax : rRaw);
        loss += rec ? -log(r) : -log(1.0 - r);
        n++;

        if (i < lastIdx) {
          final oneMinusR = 1.0 - r;
          double sNextRaw;
          if (rec) {
            final inc = expW8 *
                (11.0 - d) *
                exp(-w9 * log(ss)) *
                (exp(w10 * oneMinusR) - 1.0);
            sNextRaw = s * (1.0 + inc);
          } else {
            final longTerm = w11 *
                exp(-w12 * log(d)) *
                (exp(w13 * log(s + 1.0)) - 1.0) *
                exp(w14 * oneMinusR);
            final shortTerm = s * shortCapMul;
            sNextRaw = longTerm <= shortTerm ? longTerm : shortTerm;
          }
          s = sNextRaw > _stabilityMin ? sNextRaw : _stabilityMin;
          final target = rec ? d : d + (10.0 - d) * deltaAgain;
          final dNextRaw = w7Easy + oneMinusW7 * target;
          d = dNextRaw < 1.0 ? 1.0 : (dNextRaw > 10.0 ? 10.0 : dNextRaw);
        }
      }
    }
    return n == 0 ? 0.0 : loss / n;
  }
}
