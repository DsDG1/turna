import 'dart:io';

import 'package:archive/archive.dart';
import 'package:path/path.dart' as p;

class UpdateArchiveException implements Exception {
  const UpdateArchiveException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'UpdateArchiveException: $message'
      : 'UpdateArchiveException: $message ($cause)';
}

/// Safe ZIP extraction for update artifacts.
///
/// Rejects path traversal, absolute/drive paths, duplicate entries, control
/// characters and unsupported extensions; enforces an uncompressed byte cap
/// before each write.
class SafeArchiveExtractor {
  const SafeArchiveExtractor({
    required this.label,
    required this.allowedExtensions,
    required this.maxUncompressedBytes,
  });

  final String label;
  final Set<String> allowedExtensions;
  final int maxUncompressedBytes;

  Future<void> extractZip(File package, Directory destination) async {
    final Archive archive;
    try {
      archive = ZipDecoder().decodeBytes(await package.readAsBytes());
    } catch (error) {
      throw UpdateArchiveException('$label不是有效 ZIP', cause: error);
    }
    final names = <String>{};
    var totalBytes = 0;
    for (final entry in archive) {
      if (!entry.isFile) continue;
      final name = entry.name;
      _validateEntryName(name);
      final lower = name.toLowerCase();
      if (!allowedExtensions.any(lower.endsWith)) {
        if (allowedExtensions.length == 1 &&
            allowedExtensions.contains('.json')) {
          throw UpdateArchiveException('$label只能包含 JSON 文件: $name');
        }
        throw UpdateArchiveException('$label包含不允许的文件类型: $name');
      }
      if (!names.add(lower)) {
        throw UpdateArchiveException('$label包含重复路径: $name');
      }
      final content = entry.content as List<int>;
      totalBytes += content.length;
      if (totalBytes > maxUncompressedBytes) {
        final limitMb = maxUncompressedBytes ~/ (1024 * 1024);
        throw UpdateArchiveException('$label解压后超过 $limitMb MB 限制');
      }
      final output = File(p.joinAll([destination.path, ...name.split('/')]));
      if (!p.isWithin(destination.path, output.path)) {
        throw UpdateArchiveException('$label路径越界');
      }
      await output.parent.create(recursive: true);
      await output.writeAsBytes(content, flush: true);
    }
  }

  void _validateEntryName(String name) {
    if (name.isEmpty ||
        name.startsWith('/') ||
        name.contains('\\') ||
        name.contains(':') ||
        name.codeUnits.any((unit) => unit < 32) ||
        name
            .split('/')
            .any((part) => part.isEmpty || part == '.' || part == '..')) {
      throw UpdateArchiveException('$label包含不安全路径: $name');
    }
  }
}
