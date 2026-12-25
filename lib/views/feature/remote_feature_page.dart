import 'package:flutter/material.dart';
import 'package:auto_route/auto_route.dart';
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/views/feature/components/remote_block_renderer.dart';
import 'package:turna/views/settings/components/feedback/settings_feedback.dart';
import 'package:turna/views/settings/components/settings_common.dart';
import 'package:turna/views/settings/pages/settings_category_body.dart';
import 'package:turna/views/widgets/optional_provider.dart';

/// Page rendered from a declarative `turna-feature-bundle/1` page.
@RoutePage()
class RemoteFeaturePage extends StatelessWidget {
  const RemoteFeaturePage({
    super.key,
    required this.bundleId,
    required this.pageId,
  });

  final String bundleId;
  final String pageId;

  @override
  Widget build(BuildContext context) {
    final runtime = readOptionalProvider<FeatureRuntime>(context);
    if (runtime == null) {
      return SettingsScaffold(
        title: AppStrings.featurePageUnavailableTitle,
        body: Padding(
          padding: const EdgeInsets.symmetric(vertical: 24),
          child: SettingsInfoCard(
            text: AppStrings.featurePageMissingBody,
            iconId: TurnaIconId.info,
          ),
        ),
      );
    }
    return ListenableBuilder(
      listenable: runtime,
      builder: (context, _) {
        final page = runtime.page(bundleId, pageId);
        if (page == null) {
          return SettingsScaffold(
            title: AppStrings.featurePageMissingTitle,
            body: Padding(
              padding: const EdgeInsets.symmetric(vertical: 24),
              child: SettingsInfoCard(
                text: AppStrings.featurePageMissingBody,
                iconId: TurnaIconId.info,
              ),
            ),
          );
        }
        return SettingsScaffold(
          title: page.title,
          body: SettingsCategoryBody(
            pageStorageKey: 'remote-feature-$bundleId-$pageId',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const SizedBox(height: 12),
                for (final block in page.blocks)
                  RemoteBlockRenderer(
                    bundleId: bundleId,
                    block: block,
                  ),
                const SizedBox(height: 24),
              ],
            ),
          ),
        );
      },
    );
  }
}
