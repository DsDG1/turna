// Code conventions guard: executable rules for
// (debugPrint ban, SQL LIKE discipline, *_page.dart / components/ ratchets,
// views/ Color(0x...) & peacock* ban) into hard CI gates.
//
// Allowlists for surviving legacy sites are bidirectionally checked: any new
// unapproved occurrence fails, and removing an existing legacy site without
// shrinking its allowlist fails so ratchets only tighten over time.

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

bool _isGeneratedDart(String normalizedPath) {
  return normalizedPath.endsWith('.g.dart') ||
      normalizedPath.endsWith('.gr.dart') ||
      normalizedPath.endsWith('.freezed.dart') ||
      normalizedPath.startsWith('lib/gen/');
}

/// Splits Dart [source] into `(codeOnly, stringLiterals)` while stripping both
/// `//` line comments and `/* ... */` block comments cleanly across quotes,
/// triple-quotes, and raw string literals (`r'...'`).
({String codeOnly, String stringLiterals}) _tokenizeDart(String source) {
  final code = StringBuffer();
  final strings = StringBuffer();
  final n = source.length;
  var i = 0;

  while (i < n) {
    final c = source[i];
    final next = i + 1 < n ? source[i + 1] : '';

    // Line comment
    if (c == '/' && next == '/') {
      i += 2;
      while (i < n && source[i] != '\n') {
        i++;
      }
      code.write('\n');
      continue;
    }

    // Block comment
    if (c == '/' && next == '*') {
      i += 2;
      while (i + 1 < n && !(source[i] == '*' && source[i + 1] == '/')) {
        if (source[i] == '\n') code.write('\n');
        i++;
      }
      i += 2;
      code.write(' ');
      continue;
    }

    // Raw string prefix: r'...' / r"..." / r'''...''' / r"""..."""
    var isRaw = false;
    var quoteStart = i;
    if (c == 'r' &&
        (next == "'" || next == '"') &&
        (i == 0 || !RegExp(r'[A-Za-z0-9_$]').hasMatch(source[i - 1]))) {
      isRaw = true;
      quoteStart = i + 1;
    }

    if (source[quoteStart] == "'" || source[quoteStart] == '"') {
      final quoteChar = source[quoteStart];
      final triple = quoteChar * 3;
      final isTriple =
          quoteStart + 2 < n &&
          source.substring(quoteStart, quoteStart + 3) == triple;
      final delimLen = isTriple ? 3 : 1;
      var j = quoteStart + delimLen;
      final lit = StringBuffer();
      while (j < n) {
        if (!isRaw && source[j] == '\\' && j + 1 < n) {
          lit.write(source.substring(j, j + 2));
          j += 2;
          continue;
        }
        if (isTriple) {
          if (j + 2 < n && source.substring(j, j + 3) == triple) {
            j += 3;
            break;
          }
        } else if (source[j] == quoteChar) {
          j += 1;
          break;
        }
        lit.write(source[j]);
        j++;
      }
      strings
        ..write(lit.toString())
        ..write('\n');
      code.write(' "" ');
      i = j;
      continue;
    }

    code.write(c);
    i++;
  }

  return (codeOnly: code.toString(), stringLiterals: strings.toString());
}

List<File> _allLibDartFiles() {
  final root = Directory('lib');
  if (!root.existsSync()) {
    throw StateError('Run flutter test from repo root (missing lib/).');
  }
  return root
      .listSync(recursive: true)
      .whereType<File>()
      .where((f) => f.path.endsWith('.dart'))
      .toList()
    ..sort((a, b) => a.path.compareTo(b.path));
}

String _norm(String path) => path.replaceAll('\\', '/');

/// Surviving constant-pattern SQL LIKE sites; parameterized LIKE must use
/// `lib/data/sql_like.dart` (`escapeLikePattern` / `containsLike` / `prefixLike`).
const Set<String> _allowedConstantLikeFiles = {
  'lib/application/anki_official/storage/official_anki_database.dart',
  'lib/data/course_database.dart',
};

/// Surviving *_screen.dart files locked in under this ratchet.
/// Any new screen/page must use `*_page.dart`; legacy screens are retired.
const Set<String> _legacyScreenFiles = {};

/// Surviving feature-scoped `widgets/` folders (excluding `lib/views/widgets`).
/// New feature folders must use `components/`.
const Set<String> _legacyFeatureWidgetsDirs = {};

void main() {
  group('code conventions guard', () {
    final libFiles = _allLibDartFiles();

    test('debugPrint is restricted to lib/core/log_capture.dart', () {
      const allowedPath = 'lib/core/log_capture.dart';
      final debugPrintCall = RegExp(r'\bdebugPrint\s*\(');
      final hits = <String>{};

      for (final file in libFiles) {
        final rel = _norm(file.path);
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (debugPrintCall.hasMatch(tokens.codeOnly)) {
          hits.add(rel);
        }
      }

      expect(
        hits,
        equals({allowedPath}),
        reason:
            'Use Turna logger (lib/core/logger.dart) instead of debugPrint. '
            'Only $allowedPath recursion guards may call debugPrint directly.',
      );
    });

    test('raw .like() / SQL LIKE is restricted to sql_like.dart and constant ratchet', () {
      const helperPath = 'lib/data/sql_like.dart';
      final driftLikeCall = RegExp(r'\.like\s*\(');
      final sqlLikeKeyword = RegExp(r'\bLIKE\b');
      final sqlLowerLike = RegExp(
        r'(?:\bnot\s+like\b|\blike\s+[\x27?])',
        caseSensitive: false,
      );

      final hits = <String>{};
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel) || rel == helperPath) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (driftLikeCall.hasMatch(tokens.codeOnly) ||
            sqlLikeKeyword.hasMatch(tokens.stringLiterals) ||
            sqlLowerLike.hasMatch(tokens.stringLiterals)) {
          hits.add(rel);
        }
      }

      final unapproved = hits.difference(_allowedConstantLikeFiles);
      final stale = _allowedConstantLikeFiles.difference(hits);
      expect(
        unapproved,
        isEmpty,
        reason:
            'New SQL LIKE queries must use escapeLikePattern / containsLike / '
            'prefixLike from $helperPath.',
      );
      expect(
        stale,
        isEmpty,
        reason:
            'Shrink _allowedConstantLikeFiles: these files no longer use '
            'raw LIKE directly.',
      );
    });

    test('*_screen.dart and feature widgets/ dir ratchets stay exact', () {
      final actualScreens = libFiles
          .map((f) => _norm(f.path))
          .where((p) => p.endsWith('_screen.dart'))
          .toSet();
      expect(
        actualScreens.difference(_legacyScreenFiles),
        isEmpty,
        reason: 'New UI routes/screens must be named *_page.dart, not *_screen.dart.',
      );
      expect(
        _legacyScreenFiles.difference(actualScreens),
        isEmpty,
        reason:
            'Shrink _legacyScreenFiles when existing *_screen.dart files '
            'are migrated or removed.',
      );

      final viewsDir = Directory('lib/views');
      final actualFeatureWidgets = viewsDir
          .listSync(recursive: true)
          .whereType<Directory>()
          .map((d) => _norm(d.path))
          .where((p) => p != 'lib/views/widgets' && p.endsWith('/widgets'))
          .toSet();
      expect(
        actualFeatureWidgets.difference(_legacyFeatureWidgetsDirs),
        isEmpty,
        reason:
            'Feature-private widgets belong under <feature>/components/, '
            'not <feature>/widgets/.',
      );
      expect(
        _legacyFeatureWidgetsDirs.difference(actualFeatureWidgets),
        isEmpty,
        reason:
            'Shrink _legacyFeatureWidgetsDirs when legacy feature widgets/ '
            'folders are retired.',
      );
    });

    test('lib/views/ has zero bare Color(0x...) and lib/ has zero peacock* aliases', () {
      final bareHexColor = RegExp(r'\bColor\s*\(\s*0[xX][0-9a-fA-F]+\s*\)');
      final peacockAlias = RegExp(
        r'\bpeacock[A-Za-z0-9_]*\b',
        caseSensitive: false,
      );
      final leagueAlias = RegExp(r'\bleague[A-Z][A-Za-z0-9_]*\b');
      final bareColorHits = <String>[];
      final peacockHits = <String>[];
      final leagueHits = <String>[];

      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (rel.startsWith('lib/views/') &&
            bareHexColor.hasMatch(tokens.codeOnly)) {
          bareColorHits.add(rel);
        }
        if (peacockAlias.hasMatch(tokens.codeOnly)) {
          peacockHits.add(rel);
        }
        if (leagueAlias.hasMatch(tokens.codeOnly)) {
          leagueHits.add(rel);
        }
      }

      expect(
        bareColorHits,
        isEmpty,
        reason:
            'Use TurnaTheme tokens in lib/core/theme.dart instead of bare '
            'Color(0x...) literals in lib/views/.',
      );
      expect(
        peacockHits,
        isEmpty,
        reason:
            'Legacy peacock* palette aliases are retired; use TurnaTheme '
            'brand tokens.',
      );
      expect(
        leagueHits,
        isEmpty,
        reason:
            'Retired league* palette tokens must not be used; use TurnaTheme '
            'semantic tokens.',
      );
    });

    test('ADR 0075: lib/views/ enforces uniform 4px geometry (no StadiumBorder, '
        'BorderRadius.circular, or legacy radius tokens)', () {
      final stadiumBorder = RegExp(r'\bStadiumBorder\b');
      final rawBorderRadius = RegExp(r'\bBorderRadius\.circular\s*\(');
      final legacyRadius = RegExp(
        r'\b(?:radiusSmall|radiusMedium|radiusOption|radiusLarge|radiusXLarge|radiusRound)\b',
      );
      final hits = <String>[];

      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel) || !rel.startsWith('lib/views/')) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (stadiumBorder.hasMatch(tokens.codeOnly)) {
          hits.add('$rel: StadiumBorder');
        }
        if (rawBorderRadius.hasMatch(tokens.codeOnly)) {
          hits.add('$rel: BorderRadius.circular(...)');
        }
        if (legacyRadius.hasMatch(tokens.codeOnly)) {
          hits.add('$rel: legacy radius* token');
        }
      }

      expect(
        hits,
        isEmpty,
        reason:
            'ADR 0075 enforces uniform 4px geometry via TurnaTheme.radius / '
            'borderRadius / sheetTopBorderRadius / shape (and BoxShape.circle '
            'for true circles). Violations:\n${hits.join('\n')}',
      );
    });

    test('ADR 0075: lib/ has zero Material Icons.* references', () {
      final materialIcon = RegExp(r'\bIcons\.[A-Za-z0-9_]+\b');
      final hits = <String>[];

      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (materialIcon.hasMatch(tokens.codeOnly)) {
          hits.add(rel);
        }
      }

      expect(
        hits,
        isEmpty,
        reason:
            'Use TurnaIcon + TurnaIconId (assets/icons/*.svg) instead of '
            'Material Icons.*:\n${hits.join('\n')}',
      );
    });

    test('ADR 0075: lib/views/ uses shared TurnaTopBar, TurnaSheet/Dialog, '
        'and TurnaLoader primitives', () {
      const allowedAppBar = {'lib/views/widgets/turna_top_bar.dart'};
      const allowedBottomSheet = {'lib/views/widgets/turna_sheet.dart'};
      final bareAppBar = RegExp(r'(?<![A-Za-z_])AppBar\s*\(');
      final bareAlertDialog = RegExp(r'\bAlertDialog\s*\(');
      final bareBottomSheet = RegExp(r'\bshowModalBottomSheet\b');
      final bareSpinner = RegExp(r'\bCircularProgressIndicator\b');

      final appBarHits = <String>{};
      final alertDialogHits = <String>[];
      final bottomSheetHits = <String>{};
      final spinnerHits = <String>[];

      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel) || !rel.startsWith('lib/views/')) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (bareAppBar.hasMatch(tokens.codeOnly)) appBarHits.add(rel);
        if (bareAlertDialog.hasMatch(tokens.codeOnly)) alertDialogHits.add(rel);
        if (bareBottomSheet.hasMatch(tokens.codeOnly)) bottomSheetHits.add(rel);
        if (bareSpinner.hasMatch(tokens.codeOnly)) spinnerHits.add(rel);
      }

      expect(
        appBarHits,
        equals(allowedAppBar),
        reason:
            'Use TurnaTopBar (or SessionProgressBand) instead of bare AppBar.',
      );
      expect(
        alertDialogHits,
        isEmpty,
        reason:
            'Use showTurnaConfirmDialog / showTurnaInfoDialog / '
            'showTurnaFormDialog / TurnaDialogPanel instead of AlertDialog.',
      );
      expect(
        bottomSheetHits,
        equals(allowedBottomSheet),
        reason: 'Use showTurnaSheet instead of bare showModalBottomSheet.',
      );
      expect(
        spinnerHits,
        isEmpty,
        reason: 'Use TurnaLoader instead of CircularProgressIndicator.',
      );
    });

    test('ADR 0075: lib/views/ avoids bare Colors.white / Colors.black', () {
      const allowedSpecular = {'lib/views/widgets/glass_surface.dart'};
      final bareBw = RegExp(r'\bColors\.(?:white|black)\b');
      final hits = <String>{};

      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel) || !rel.startsWith('lib/views/')) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (bareBw.hasMatch(tokens.codeOnly)) hits.add(rel);
      }

      expect(
        hits,
        equals(allowedSpecular),
        reason:
            'Use TurnaTheme semantic tokens (textOnPrimary, cardBg, '
            'dividerBg, etc.) instead of bare Colors.white / Colors.black.',
      );
    });

    test('empty catch blocks must explain why silencing is safe', () {
      final offenders = <String>[];
      final catchPattern = RegExp(r'\bcatch\s*\([^)]*\)\s*\{');
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final src = file.readAsStringSync();
        for (final match in catchPattern.allMatches(src)) {
          // Verify the `catch` is not inside a comment line.
          final lineStart = src.lastIndexOf('\n', match.start) + 1;
          final prefix = src.substring(lineStart, match.start).trimLeft();
          if (prefix.startsWith('//') || prefix.startsWith('*')) continue;

          // Scan balanced braces for the catch body.
          var i = match.end;
          var depth = 1;
          while (i < src.length && depth > 0) {
            final ch = src[i];
            if (ch == '{') {
              depth++;
            } else if (ch == '}') {
              depth--;
            }
            i++;
          }
          if (depth != 0) continue;
          final body = src.substring(match.end, i - 1).trim();
          if (body.isEmpty) {
            final line = '\n'.allMatches(src.substring(0, match.start)).length + 1;
            offenders.add('$rel:$line');
          }
        }
      }
      expect(
        offenders,
        isEmpty,
        reason:
            'Empty catch blocks must include a comment explaining why silencing '
            'is safe (or log with logger.w):\n${offenders.join('\n')}',
      );
    });

    test('manual GetIt registrations are restricted to lib/di/ and locator.dart', () {
      const allowed = {'lib/service/locator.dart'};
      final registerCall = RegExp(
        r'\bregister(?:Lazy)?Singleton(?:Async)?\s*[<(]|\bregisterFactory(?:Async)?\s*[<(]',
      );
      final offenders = <String>[];
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel) ||
            rel.startsWith('lib/di/') ||
            allowed.contains(rel)) {
          continue;
        }
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (registerCall.hasMatch(tokens.codeOnly)) {
          offenders.add(rel);
        }
      }
      expect(
        offenders,
        isEmpty,
        reason:
            'Use @injectable/@lazySingleton under lib/di/ instead of manual '
            'GetIt.register* calls:\n${offenders.join('\n')}',
      );
    });

    test('static-only utility classes must be declared abstract final class', () {
      final classDecl = RegExp(
        r'(?:^|\n)((?:abstract\s+|final\s+|sealed\s+|base\s+|interface\s+|mixin\s+)*)class\s+([A-Za-z_]\w*)(?:\s+extends\s+\w+|\s+with\s+\w+|\s+implements\s+\w+)?\s*\{',
      );
      final offenders = <String>[];
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final src = file.readAsStringSync();
        for (final m in classDecl.allMatches(src)) {
          final header = m.group(0)!;
          final mods = m.group(1)!;
          final name = m.group(2)!;
          if (header.contains(' extends ') ||
              header.contains(' implements ') ||
              header.contains(' with ') ||
              mods.contains('abstract final') ||
              mods.contains('sealed')) {
            continue;
          }
          var i = m.end;
          var depth = 1;
          while (i < src.length && depth > 0) {
            if (src[i] == '{') {
              depth++;
            } else if (src[i] == '}') {
              depth--;
            }
            i++;
          }
          if (depth != 0) continue;
          final body = _tokenizeDart(src.substring(m.end, i - 1)).codeOnly;
          final memberLines = body
              .split('\n')
              .map((l) => l.trim())
              .where((l) => l.isNotEmpty && l != '}')
              .toList();
          if (memberLines.isEmpty) continue;
          final hasCtor = RegExp('\\b$name\\s*(?:\\.|\\()').hasMatch(body);
          final allStatic = memberLines.every(
            (l) => l.startsWith('static ') || l.startsWith('@'),
          );
          if (!hasCtor && allStatic) {
            offenders.add('$rel: class $name');
          }
        }
      }
      expect(
        offenders,
        isEmpty,
        reason:
            'Static-only namespace/utility classes must use `abstract final class`:\n'
            '${offenders.join('\n')}',
      );
    });

    test('cardTextScale is consumed only by Anki card renderers and settings/backup', () {
      const allowed = {
        'lib/application/accessibility_provider.dart',
        'lib/application/accessibility_capabilities.dart',
        'lib/application/backup/backup_manifest_policy.dart',
        'lib/application/backup/backup_validator.dart',
        'lib/service/locator.dart',
        'lib/views/settings/components/settings_accessibility_section.dart',
        'lib/views/review/components/official_template_webview_body.dart',
        'lib/views/anki_official/official_anki_reviewer_stage.dart',
      };
      final needle = RegExp(r'\bcardTextScale(?:Of)?\b');
      final offenders = <String>[];
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel) || allowed.contains(rel)) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (needle.hasMatch(tokens.codeOnly)) {
          offenders.add(rel);
        }
      }
      expect(
        offenders,
        isEmpty,
        reason:
            'cardTextScale is scoped to Anki card renderers only:\n'
            '${offenders.join('\n')}',
      );
    });

    test('google_fonts and dyslexiaFont remain banned (ANR regression guard)', () {
      final pubspec = File('pubspec.yaml').readAsStringSync();
      expect(
        pubspec.contains('google_fonts'),
        isFalse,
        reason: 'Use system fonts; google_fonts caused runtime ANR.',
      );
      final fontPattern = RegExp(r'\b(?:google_fonts|GoogleFonts|dyslexiaFont)\b');
      final offenders = <String>[];
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (fontPattern.hasMatch(tokens.codeOnly) ||
            fontPattern.hasMatch(tokens.stringLiterals)) {
          offenders.add(rel);
        }
      }
      expect(
        offenders,
        isEmpty,
        reason: 'google_fonts / dyslexiaFont must not be reintroduced:\n'
            '${offenders.join('\n')}',
      );
    });

    test('MaterialPageRoute / CupertinoPageRoute stay behind platform_page_route.dart and pageTransitionsTheme is untouched', () {
      const allowedRoute = {'lib/routing/platform_page_route.dart'};
      final pageRouteCall = RegExp(r'\b(?:MaterialPageRoute|CupertinoPageRoute)\b');
      final transitionsTheme = RegExp(r'\bpageTransitionsTheme\b');
      final routeHits = <String>{};
      final themeHits = <String>[];

      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (pageRouteCall.hasMatch(tokens.codeOnly)) routeHits.add(rel);
        if (transitionsTheme.hasMatch(tokens.codeOnly)) themeHits.add(rel);
      }

      expect(
        routeHits,
        equals(allowedRoute),
        reason: 'Use AutoRoute (@RoutePage) or platformAdaptiveRoute instead of direct MaterialPageRoute/CupertinoPageRoute.',
      );
      expect(
        themeHits,
        isEmpty,
        reason: 'Do not override ThemeData.pageTransitionsTheme; adaptive routing is configured on AppRouter.',
      );
    });

    test('lib/ uses sealed classes instead of base class hierarchies', () {
      final baseClassDecl = RegExp(r'^\s*(?:abstract\s+)?base\s+class\b', multiLine: true);
      final offenders = <String>[];
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final tokens = _tokenizeDart(file.readAsStringSync());
        if (baseClassDecl.hasMatch(tokens.codeOnly)) {
          offenders.add(rel);
        }
      }
      expect(
        offenders,
        isEmpty,
        reason: 'Prefer sealed class + pattern matching over base class inheritance trees:\n'
            '${offenders.join('\n')}',
      );
    });

    test('high-contrast themes wire every button family through shared builders', () {
      final src = File('lib/core/theme.dart').readAsStringSync();
      for (final marker in [
        'static ThemeData _buildHighContrastLight()',
        'static ThemeData _buildHighContrastDark()',
      ]) {
        final start = src.indexOf(marker);
        final end = src.indexOf('    cardTheme: CardThemeData', start);
        expect(start, isNonNegative, reason: '$marker missing');
        expect(end, greaterThan(start), reason: '$marker cardTheme boundary missing');
        final block = src.substring(start, end);
        for (final wiring in [
          'elevatedButtonTheme: elevatedButtonTheme(',
          'filledButtonTheme: filledButtonTheme(',
          'textButtonTheme: textButtonTheme(',
          'outlinedButtonTheme: outlinedButtonTheme(',
          'floatingActionButtonTheme: floatingActionButtonTheme(',
        ]) {
          expect(
            block,
            contains(wiring),
            reason: '$marker must wire $wiring via the shared button-theme builder',
          );
        }
      }
    });

    test('Dart brand palette matches Rust theme.rs', () {
      final rustFile = File('tool/gui_rs/crates/turna-gui/src/theme.rs');
      expect(rustFile.existsSync(), isTrue, reason: 'missing Rust theme source');
      final dartSrc = File('lib/core/theme.dart').readAsStringSync();
      final rustSrc = rustFile.readAsStringSync();

      final dartColors = <String, String>{};
      for (final m in RegExp(r'static\s+const\s+Color\s+(\w+)\s*=\s*Color\(0x([0-9A-Fa-f]{8})\)\s*;')
          .allMatches(dartSrc)) {
        dartColors[m.group(1)!] = '#${m.group(2)!.substring(2).toUpperCase()}';
      }

      final rustColors = <String, String>{};
      for (final m in RegExp(
        r'pub\s+const\s+([A-Z0-9_]+)\s*:\s*Color32\s*=\s*Color32::from_rgb\(\s*'
        r'0x([0-9A-Fa-f]{2})\s*,\s*0x([0-9A-Fa-f]{2})\s*,\s*0x([0-9A-Fa-f]{2})\s*\)',
      ).allMatches(rustSrc)) {
        final r = m.group(2)!.toUpperCase();
        final g = m.group(3)!.toUpperCase();
        final b = m.group(4)!.toUpperCase();
        rustColors[m.group(1)!] = '#$r$g$b';
      }

      const pairs = <String, String>{
        'brandNavy': 'BRAND_NAVY',
        'brandTeal': 'BRAND_TEAL',
        'brandTealLight': 'BRAND_TEAL_LIGHT',
        'brandTealDark': 'BRAND_TEAL_DARK',
        'brandSky': 'BRAND_SKY',
        'brandReed': 'BRAND_REED',
        'anatolianClay': 'BRAND_CLAY',
        'warmSand': 'BRAND_SAND',
      };

      for (final entry in pairs.entries) {
        expect(dartColors[entry.key], isNotNull, reason: 'missing ${entry.key} in theme.dart');
        expect(rustColors[entry.value], isNotNull, reason: 'missing ${entry.value} in theme.rs');
        expect(
          dartColors[entry.key],
          equals(rustColors[entry.value]),
          reason: 'Palette drift between ${entry.key} and ${entry.value}',
        );
      }
    });

    test('lib/ and live docs contain no stale Varnamala/Firebase relics', () {
      final relicPattern = RegExp(r'\b(?:words625|VarnamalaColors|FirebaseFirestore|FirebaseAuth)\b');
      final offenders = <String>[];
      for (final file in libFiles) {
        final rel = _norm(file.path);
        if (_isGeneratedDart(rel)) continue;
        final src = file.readAsStringSync();
        if (relicPattern.hasMatch(src)) offenders.add(rel);
      }
      final docsDir = Directory('docs');
      if (docsDir.existsSync()) {
        for (final entity in docsDir.listSync(recursive: true).whereType<File>()) {
          if (!entity.path.endsWith('.md')) continue;
          final rel = _norm(entity.path);
          if (relicPattern.hasMatch(entity.readAsStringSync())) {
            offenders.add(rel);
          }
        }
      }
      expect(
        offenders,
        isEmpty,
        reason: 'Retired Varnamala/Firebase symbols must not appear in live code or docs:\n'
            '${offenders.join('\n')}',
      );
    });
  });
}
