import 'package:turna/core/turkish_text.dart';

const String _ignoredPunctuation = '.,!?;:\\"\'’‘“”«»()[]{}…—–-';
final Set<int> _ignoredPunctuationRunes = _ignoredPunctuation.runes.toSet();

bool _isWhitespaceRune(int rune) =>
    rune == 0x20 ||
    (rune >= 0x09 && rune <= 0x0D) ||
    rune == 0xA0 ||
    rune == 0x1680 ||
    (rune >= 0x2000 && rune <= 0x200A) ||
    rune == 0x2028 ||
    rune == 0x2029 ||
    rune == 0x202F ||
    rune == 0x205F ||
    rune == 0x3000 ||
    rune == 0xFEFF;

String normalizeCourseAnswer(String value) {
  final trimmed = value.trim();
  if (trimmed.isEmpty) return '';
  final buffer = StringBuffer();
  var pendingSpace = false;
  for (final rune in foldTurkish(trimmed).runes) {
    if (_ignoredPunctuationRunes.contains(rune)) continue;
    if (_isWhitespaceRune(rune)) {
      pendingSpace = buffer.isNotEmpty;
      continue;
    }
    if (pendingSpace) buffer.writeCharCode(0x20);
    buffer.writeCharCode(rune);
    pendingSpace = false;
  }
  return buffer.toString();
}

bool matchesCourseAnswer(
  String input,
  String canonical,
  Iterable<String> acceptedAnswers,
) {
  final normalized = normalizeCourseAnswer(input);
  if (normalized.isEmpty) return false;
  return normalizeCourseAnswer(canonical) == normalized ||
      acceptedAnswers.any(
        (answer) => normalizeCourseAnswer(answer) == normalized,
      );
}
