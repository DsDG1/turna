import 'package:flutter/material.dart';
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/views/feature/components/remote_block_renderer.dart';
import 'package:turna/views/widgets/optional_provider.dart';

/// Renders remote blocks directly inside an existing page for inline surfaces.
class RemoteInlineSlot extends StatelessWidget {
  const RemoteInlineSlot({
    super.key,
    required this.surface,
    this.runtime,
  });

  final FeatureSurface surface;
  final FeatureRuntime? runtime;

  @override
  Widget build(BuildContext context) {
    final resolved = runtime ?? readOptionalProvider<FeatureRuntime>(context);
    if (resolved == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: resolved,
      builder: (context, _) {
        final sections = <Widget>[];
        for (final ref in resolved.entriesForSurface(surface)) {
          final blocks = resolved.page(ref.bundleId, ref.entry.pageId)?.blocks;
          if (blocks == null || blocks.isEmpty) continue;
          if (sections.isNotEmpty) {
            sections.add(const SizedBox(height: 16));
          }
          sections.addAll([
            for (final block in blocks)
              RemoteBlockRenderer(bundleId: ref.bundleId, block: block),
          ]);
        }
        if (sections.isEmpty) return const SizedBox.shrink();
        return Padding(
          padding: const EdgeInsets.only(top: 12, bottom: 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: sections,
          ),
        );
      },
    );
  }
}
