// Dart imports:
import 'dart:io';

// Flutter imports:
import 'package:flutter/material.dart';

// Package imports:
import 'package:flutter_svg/flutter_svg.dart';

// Project imports:
import 'package:turna/application/course_pack/course_pack_media.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/service/remote_update/media_resolver.dart';

/// A memory-bounded image for interaction prompts.
///
/// Bundled assets use [Image.asset]. Imported `.turnapack` media
/// (`turnapack://<code>/file`) resolves to an on-disk file.
///
/// Decodes the image capped to the display width (clamped to 600 logical px)
/// so a multi-megapixel image is never decoded for a column-width slot.
class CachedAssetImage extends StatefulWidget {
  final String asset;
  final double maxHeight;

  const CachedAssetImage({
    super.key,
    required this.asset,
    this.maxHeight = 300,
  });

  @override
  State<CachedAssetImage> createState() => _CachedAssetImageState();
}

class _CachedAssetImageState extends State<CachedAssetImage> {
  Future<String?>? _localPath;

  @override
  void initState() {
    super.initState();
    _resolveLocalPath();
  }

  @override
  void didUpdateWidget(covariant CachedAssetImage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.asset != widget.asset) _resolveLocalPath();
  }

  void _resolveLocalPath() {
    final asset = widget.asset;
    _localPath =
        CoursePackMedia.isPackAsset(asset) || MediaResolver.isRemoteMedia(asset)
            ? MediaResolver.resolveFile(asset)
            : null;
  }

  @override
  Widget build(BuildContext context) {
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final cacheWidth =
        (MediaQuery.sizeOf(context).width.clamp(0, 600) * dpr).round();
    final cacheHeight = (widget.maxHeight * dpr).round();
    final isSvg = widget.asset.toLowerCase().endsWith('.svg');
    final localPath = _localPath;
    if (localPath != null) {
      return FutureBuilder<String?>(
        future: localPath,
        builder: (context, snapshot) {
          final path = snapshot.data;
          if (path == null) return const SizedBox.shrink();
          if (isSvg) {
            return SvgPicture.file(File(path), fit: BoxFit.cover);
          }
          return Image.file(
            File(path),
            fit: BoxFit.cover,
            cacheWidth: cacheWidth,
            cacheHeight: cacheHeight,
            errorBuilder: (_, __, ___) => const SizedBox.shrink(),
          );
        },
      );
    }
    if (isSvg) {
      return SvgPicture.asset(widget.asset, fit: BoxFit.cover);
    }
    return Image.asset(
      widget.asset,
      fit: BoxFit.cover,
      cacheWidth: cacheWidth,
      cacheHeight: cacheHeight,
    );
  }
}

/// Convenience wrapper that clips the [CachedAssetImage] to the theme's medium
/// radius — the shared visual treatment used by the prompt image renderers.
class RoundedCachedAssetImage extends StatelessWidget {
  final String asset;
  final double maxHeight;

  const RoundedCachedAssetImage({
    super.key,
    required this.asset,
    this.maxHeight = 300,
  });

  @override
  Widget build(BuildContext context) {
    return ClipRRect(
      borderRadius: TurnaTheme.borderRadius,
      child: CachedAssetImage(asset: asset, maxHeight: maxHeight),
    );
  }
}
