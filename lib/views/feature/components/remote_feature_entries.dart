import 'dart:async';

import 'package:auto_route/auto_route.dart';
import 'package:flutter/material.dart';
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/views/settings/components/primitives/settings_section.dart';
import 'package:turna/views/widgets/optional_provider.dart';

/// Appends remote feature entries for one fixed entry surface.
class RemoteFeatureEntries extends StatelessWidget {
  const RemoteFeatureEntries({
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
        final refs = resolved.entriesForSurface(surface);
        if (refs.isEmpty) return const SizedBox.shrink();
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const SizedBox(height: 20),
            SettingsSectionTitle(
              iconId: TurnaIconId.spark,
              title: AppStrings.featureEntriesSectionTitle,
            ),
            const SizedBox(height: 8),
            SettingsCard(
              children: [
                for (var index = 0; index < refs.length; index++) ...[
                  if (index > 0) settingsTileDivider(context),
                  SettingsNavigationTile(
                    iconId: _resolveIcon(refs[index].entry.icon),
                    title: refs[index].entry.title,
                    subtitle: refs[index].entry.subtitle,
                    onTap: (ctx) {
                      unawaited(
                        ctx.router.push(
                          RemoteFeatureRoute(
                            bundleId: refs[index].bundleId,
                            pageId: refs[index].entry.pageId,
                          ),
                        ),
                      );
                    },
                  ),
                ],
              ],
            ),
            const SizedBox(height: 24),
          ],
        );
      },
    );
  }
}

TurnaIconId _resolveIcon(String? name) {
  if (name != null && name.isNotEmpty) {
    for (final icon in TurnaIconId.values) {
      if (icon.name == name || icon.slug == name) return icon;
    }
  }
  return TurnaIconId.spark;
}
