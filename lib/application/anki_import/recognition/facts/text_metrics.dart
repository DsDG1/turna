import '../config.dart';

/// Pure-Dart string and media parsing helpers for recognition and
/// projection (absorbs the old `anki_practice/card_text.dart`).
class CardText {
  static final RegExp _soundMarkerRegex = RegExp(
    r'\[sound:[^\]]+\]|\[anki:play:[^\]]+\]',
    caseSensitive: false,
  );

  static final RegExp _htmlTagRegex = RegExp(r'<[^>]+>');
  static final RegExp _brTagRegex = RegExp(r'<br\s*/?>', caseSensitive: false);
  static final RegExp _numericEntityRegex =
      RegExp(r'&#(?:x([0-9a-fA-F]+)|([0-9]+));');
  static final RegExp _soundTagOnlyRegex = RegExp(r'\[sound:[^\]]+\]');
  static final RegExp _multiSpaceRegex = RegExp(r'\s+');
  static final RegExp _pathSepRegex = RegExp(r'[/\\]');
  static final RegExp _soundExtractRegex = RegExp(
    r'\[sound:([^\]\r\n]+)\]',
    caseSensitive: false,
  );
  static final RegExp _avPlayExtractRegex = RegExp(
    r'\[anki:play:[^\]]*?:([^\]\r\n]+)\]',
    caseSensitive: false,
  );
  static final RegExp _imgExtractRegex = RegExp(
    r'''<img[^>]+src=["']([^"'>\s]+)["']''',
    caseSensitive: false,
  );
  static final RegExp _customImgExtractRegex = RegExp(
    r'\[image:([^\]\r\n]+)\]',
    caseSensitive: false,
  );
  static final RegExp _sentencePunctRegex = RegExp(r'[。！？!?]');

  static String _decodeNumericEntity(Match m) {
    final hex = m.group(1);
    final codePoint =
        hex != null ? int.tryParse(hex, radix: 16) : int.tryParse(m.group(2)!);
    if (codePoint == null ||
        codePoint <= 0 ||
        codePoint > 0x10FFFF ||
        (codePoint >= 0xD800 && codePoint <= 0xDFFF)) {
      return m.group(0)!;
    }
    return String.fromCharCode(codePoint);
  }

  /// Strip HTML tags and decode common HTML entities.
  static String stripHtml(String html) {
    if (html.isEmpty) return '';
    var t = html;
    if (t.contains('[')) {
      t = t.replaceAll(_soundMarkerRegex, '');
    }
    if (t.contains('<')) {
      t = t.replaceAll(_brTagRegex, '\n').replaceAll(_htmlTagRegex, '');
    }
    if (t.contains('&')) {
      // Mirror core stripHtml's numeric decoding (İ = &#304; / &#x130;):
      // recognition metrics must see the same text TTS reads.
      t = t
          .replaceAllMapped(_numericEntityRegex, _decodeNumericEntity)
          .replaceAll('&nbsp;', ' ')
          .replaceAll('&lt;', '<')
          .replaceAll('&gt;', '>')
          .replaceAll('&quot;', '"')
          .replaceAll('&#39;', "'")
          .replaceAll('&apos;', "'")
          // &amp; decodes LAST: decoding it earlier would double-unescape
          // sequences like `&amp;lt;` (literal "&lt;") into "<".
          .replaceAll('&amp;', '&');
    }
    return t.trim();
  }

  /// Whether [text] contains HTML tags or sound markers.
  static bool hasHtml(String text) {
    return text.contains('<') ||
        text.contains('[sound:') ||
        text.contains('[anki:play:');
  }

  /// Collapse whitespace and strip tags/sound markers to one plain line.
  static String shortText(String raw) {
    var t = raw;
    if (t.contains('<')) t = t.replaceAll(_htmlTagRegex, ' ');
    if (t.contains('[sound:')) t = t.replaceAll(_soundTagOnlyRegex, '');
    return t.replaceAll(_multiSpaceRegex, ' ').trim();
  }

  /// Safe media basename without directory traversal or schemes.
  static String? safeMediaName(String raw) {
    final name = raw.trim().split(_pathSepRegex).last;
    if (name.isEmpty) return null;
    if (name.contains('://') || name.startsWith('file:')) return null;
    if (name.contains('..')) return null;
    return name;
  }

  /// Extract audio filename from `[sound:...]` or `[anki:play:...]`.
  static String? extractAudioFilename(String raw) {
    if (!raw.contains('[')) return null;
    final sound = _soundExtractRegex.firstMatch(raw);
    if (sound != null) return safeMediaName(sound.group(1)!);
    final av = _avPlayExtractRegex.firstMatch(raw);
    if (av != null) return safeMediaName(av.group(1)!);
    return null;
  }

  /// Extract image filename from `<img src="...">` or `[image:...]`.
  static String? extractImageFilename(String raw) {
    if (raw.contains('<')) {
      final img = _imgExtractRegex.firstMatch(raw);
      if (img != null) return safeMediaName(img.group(1)!);
    }
    if (raw.contains('[')) {
      final customImg = _customImgExtractRegex.firstMatch(raw);
      if (customImg != null) return safeMediaName(customImg.group(1)!);
    }
    return null;
  }

  /// First audio or image filename, whichever appears.
  static String? extractMediaFilename(String raw) {
    return extractAudioFilename(raw) ?? extractImageFilename(raw);
  }

  /// Check whether an answer is short enough to grade objectively.
  static bool isShortAnswer(
    String answer, {
    int maxLength = shortAnswerMaxLength,
  }) {
    final trimmed = answer.trim();
    return trimmed.isNotEmpty &&
        trimmed.length <= maxLength &&
        !trimmed.contains('\n');
  }

  /// Check whether text looks like a sentence rather than an isolated
  /// word/phrase.
  static bool isSentence(String text) {
    final trimmed = text.trim();
    if (trimmed.isEmpty) return false;
    if (trimmed.length > 50) return true;
    if (_sentencePunctRegex.hasMatch(trimmed)) return true;
    var words = 0;
    for (final part in trimmed.split(_multiSpaceRegex)) {
      if (part.isNotEmpty && ++words >= 6) return true;
    }
    return false;
  }

  /// Plain, non-empty, tag-free single run of text.
  static bool isPlainTextSample(String value) {
    final trimmed = value.trim();
    if (trimmed.isEmpty) return false;
    if (trimmed.contains('<') || trimmed.contains('[sound:')) return false;
    return true;
  }

  /// Split Anki space-separated tag string.
  static List<String> splitTags(String tags) {
    if (tags.trim().isEmpty) return const [];
    return tags
        .split(' ')
        .map((t) => t.trim())
        .where((t) => t.isNotEmpty)
        .toList();
  }
}
