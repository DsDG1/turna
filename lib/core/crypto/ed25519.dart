import 'dart:typed_data';

import 'package:crypto/crypto.dart' show sha512;

/// Pure-Dart Ed25519 signature verification following RFC 8032 §5.1.7.
///
/// Only verification is implemented; the shell never signs. Kept dependency
/// free so the verify path works on every target (including OHOS) without a
/// native crypto plugin.
abstract final class Ed25519 {
  static final BigInt _p = BigInt.parse(
    '7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed',
    radix: 16,
  );
  static final BigInt _l = BigInt.parse(
    '1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed',
    radix: 16,
  );
  static final BigInt _d = _field(
    -BigInt.from(121665) * _inverse(BigInt.from(121666)),
  );
  static final BigInt _twoD = _field(BigInt.from(2) * _d);
  static final BigInt _sqrtMinusOne = _pow(
    BigInt.from(2),
    (_p - BigInt.from(1)) ~/ BigInt.from(4),
  );
  static final _Point _identity = _Point(
    BigInt.zero,
    BigInt.one,
    BigInt.one,
    BigInt.zero,
  );
  static final _Point _base = _Point(
    BigInt.parse(
      '15112221349535400772501151409588531511454012693041857206046113283949847762202',
    ),
    BigInt.parse(
      '46316835694926478169428394003475163141307993866256225615783033603165251855960',
    ),
    BigInt.one,
    _field(
      BigInt.parse(
        '15112221349535400772501151409588531511454012693041857206046113283949847762202',
      ) *
          BigInt.parse(
            '46316835694926478169428394003475163141307993866256225615783033603165251855960',
          ),
    ),
  );

  /// Whether [signature] (64 bytes) is a valid Ed25519 signature of [message]
  /// under the 32-byte [publicKey]. Malformed inputs return `false`.
  static bool verify(
    Uint8List message,
    Uint8List signature,
    Uint8List publicKey,
  ) {
    if (signature.length != 64 || publicKey.length != 32) return false;
    final pointA = _decodePoint(publicKey);
    if (pointA == null || _isSmallOrder(pointA)) return false;
    final rBytes = Uint8List.fromList(signature.sublist(0, 32));
    final pointR = _decodePoint(rBytes);
    if (pointR == null || _isSmallOrder(pointR)) return false;
    final s = _littleEndianToBigInt(signature.sublist(32, 64));
    if (s >= _l) return false;

    final digestInput = BytesBuilder(copy: false)
      ..add(rBytes)
      ..add(publicKey)
      ..add(message);
    final digest = sha512.convert(digestInput.takeBytes()).bytes;
    final k = _littleEndianToBigInt(Uint8List.fromList(digest)) % _l;

    final left = _scalarMultiply(s, _base);
    final right = _add(pointR, _scalarMultiply(k, pointA));
    return _samePoint(left, right);
  }

  static BigInt _field(BigInt value) {
    final reduced = value % _p;
    return reduced.isNegative ? reduced + _p : reduced;
  }

  static BigInt _pow(BigInt base, BigInt exponent) {
    var result = BigInt.one;
    var b = _field(base);
    var e = exponent;
    while (e > BigInt.zero) {
      if ((e & BigInt.one) == BigInt.one) {
        result = _field(result * b);
      }
      b = _field(b * b);
      e >>= 1;
    }
    return result;
  }

  static BigInt _inverse(BigInt value) =>
      _pow(value, _p - BigInt.from(2));

  static BigInt _littleEndianToBigInt(List<int> bytes) {
    var result = BigInt.zero;
    for (var i = bytes.length - 1; i >= 0; i--) {
      result = (result << 8) | BigInt.from(bytes[i]);
    }
    return result;
  }

  static _Point? _decodePoint(Uint8List bytes) {
    if (bytes.length != 32) return null;
    final raw = _littleEndianToBigInt(bytes);
    final sign = (raw >> 255) & BigInt.one;
    final y = raw & ((BigInt.one << 255) - BigInt.one);
    if (y >= _p) return null;

    final y2 = _field(y * y);
    final u = _field(y2 - BigInt.one);
    final v = _field(_d * y2 + BigInt.one);
    if (v == BigInt.zero) return null;

    var x = _field(
      _field(u * _pow(v, BigInt.from(3))) *
          _pow(
            _field(u * _pow(v, BigInt.from(7))),
            (_p - BigInt.from(5)) ~/ BigInt.from(8),
          ),
    );
    final check = _field(v * x * x);
    if (check == _field(-u)) {
      x = _field(x * _sqrtMinusOne);
    } else if (check != u) {
      return null;
    }

    if (x == BigInt.zero && sign == BigInt.one) return null;
    if (x.isOdd != (sign == BigInt.one)) {
      x = _p - x;
    }
    return _Point(x, y, BigInt.one, _field(x * y));
  }

  static bool _isSmallOrder(_Point point) {
    var doubled = point;
    for (var i = 0; i < 3; i++) {
      doubled = _add(doubled, doubled);
    }
    return doubled.x == BigInt.zero && doubled.y == doubled.z;
  }

  static _Point _add(_Point p, _Point q) {
    final a = _field((p.y - p.x) * (q.y - q.x));
    final b = _field((p.y + p.x) * (q.y + q.x));
    final c = _field(p.t * _twoD * q.t);
    final d = _field(p.z * BigInt.from(2) * q.z);
    final e = _field(b - a);
    final f = _field(d - c);
    final g = _field(d + c);
    final h = _field(b + a);
    return _Point(
      _field(e * f),
      _field(g * h),
      _field(f * g),
      _field(e * h),
    );
  }

  static _Point _scalarMultiply(BigInt scalar, _Point point) {
    var result = _identity;
    var addend = point;
    var k = scalar;
    while (k > BigInt.zero) {
      if ((k & BigInt.one) == BigInt.one) {
        result = _add(result, addend);
      }
      addend = _add(addend, addend);
      k >>= 1;
    }
    return result;
  }

  static bool _samePoint(_Point p, _Point q) {
    final px = _field(p.x * q.z);
    final qx = _field(q.x * p.z);
    if (px != qx) return false;
    return _field(p.y * q.z) == _field(q.y * p.z);
  }
}

class _Point {
  const _Point(this.x, this.y, this.z, this.t);

  final BigInt x;
  final BigInt y;
  final BigInt z;
  final BigInt t;
}
