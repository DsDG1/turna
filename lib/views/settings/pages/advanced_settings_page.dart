// Flutter imports:
import 'package:flutter/material.dart';

// Package imports:
import 'package:auto_route/auto_route.dart';

// Project imports:
import 'package:turna/application/settings/settings_destination.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/views/feature/components/remote_feature_entries.dart';
import 'package:turna/views/settings/pages/settings_category_body.dart';
import 'package:turna/views/settings/components/remote_settings_section.dart';
import 'package:turna/views/settings/components/settings_advanced_section.dart';
import 'package:turna/views/settings/components/settings_common.dart';

/// Advanced hub page (formal route: `/settings/advanced`). The
/// legacy-compatibility sub-page is its own route (`/settings/advanced/
/// legacy`) — pushed via [onOpenLegacy], never an in-page anchor enum.
@RoutePage()
class AdvancedSettingsPage extends StatelessWidget {
  const AdvancedSettingsPage({super.key});

  @override
  Widget build(BuildContext context) {
    return SettingsScaffold(
      title: SettingsDestination.advanced.title,
      body: SettingsCategoryBody(
        pageStorageKey: 'settings-advanced',
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SettingsAdvancedSection(
              onOpenLegacy: () =>
                  context.router.push(const LegacyCompatibilityRoute()),
            ),
            const RemoteFeatureEntries(surface: FeatureSurface.settings),
            const RemoteSettingsSection(destinationId: 'advanced'),
          ],
        ),
      ),
    );
  }
}

/// Legacy compatibility sub-page of Advanced (formal route:
/// `/settings/advanced/legacy`).
@RoutePage()
class LegacyCompatibilityPage extends StatelessWidget {
  const LegacyCompatibilityPage({super.key});

  @override
  Widget build(BuildContext context) {
    return SettingsScaffold(
      title: AppStrings.settingsAdvancedLegacyTitle,
      body: SettingsCategoryBody(
        pageStorageKey: 'settings-advanced-legacy',
        child: SettingsAdvancedSection(showLegacy: true),
      ),
    );
  }
}
