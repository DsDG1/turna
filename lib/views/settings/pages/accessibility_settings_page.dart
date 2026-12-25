// Flutter imports:
import 'package:flutter/material.dart';

// Package imports:
import 'package:auto_route/auto_route.dart';

// Project imports:
import 'package:turna/application/settings/settings_destination.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/views/settings/components/remote_settings_section.dart';
import 'package:turna/views/settings/components/settings_accessibility_section.dart';
import 'package:turna/views/settings/components/settings_common.dart';
import 'package:turna/views/settings/pages/settings_category_body.dart';

/// Accessibility category page (formal route: `/settings/accessibility`).
@RoutePage()
class AccessibilitySettingsPage extends StatelessWidget {
  const AccessibilitySettingsPage({super.key});

  @override
  Widget build(BuildContext context) {
    return SettingsScaffold(
      title: SettingsDestination.accessibility.title,
      body: SettingsCategoryBody(
        pageStorageKey: 'settings-accessibility',
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SettingsSectionTitle(
              iconId: TurnaIconId.accessibility,
              title: AppStrings.settingsA11ySectionTitle,
            ),
            const SizedBox(height: 8),
            SettingsCard(
              children: [
                const SettingsTextScaleTile(),
                settingsTileDivider(context),
                const SettingsCardTextScaleTile(),
                settingsTileDivider(context),
                const SettingsReducedMotionTile(),
                settingsTileDivider(context),
                const SettingsHighContrastTile(),
                settingsTileDivider(context),
                const SettingsSensoryReduceTile(),
                settingsTileDivider(context),
                const SettingsFocusModeTile(),
              ],
            ),
            const RemoteSettingsSection(destinationId: 'accessibility'),
          ],
        ),
      ),
    );
  }
}
