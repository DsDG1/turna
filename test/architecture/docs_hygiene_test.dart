import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

void main() {
  group('agent text hygiene', () {
    test('root agent instructions stay minimal and undated', () {
      final file = File('AGENTS.md');
      expect(file.existsSync(), isTrue);
      final bytes = file.readAsBytesSync();
      expect(
        bytes.length,
        lessThanOrEqualTo(1024),
        reason: 'Root instructions are always injected; keep them minimal.',
      );
      final text = utf8.decode(bytes);
      expect(
        RegExp(r'\b20\d\d-\d\d-\d\d\b').hasMatch(text),
        isFalse,
        reason: 'Dates in always-injected instructions rot; use git history.',
      );
    });

    test('retired unstructured agent-text surfaces stay absent', () {
      for (final path in [
        '.agents/skills',
        '.claude/agents',
        'docs',
        'tool/gui/docs',
        'tool/gui/tests/BASELINE.md',
        'test/BASELINE.md',
        'WHITEBOARD.md',
        'research/README.md',
      ]) {
        expect(
          FileSystemEntity.typeSync(path),
          FileSystemEntityType.notFound,
          reason: '$path was removed by the measured text-surface pruning; '
              'prefer executable guards or git history instead of restoring it.',
        );
      }
    });
  });
}
