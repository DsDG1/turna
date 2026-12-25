// Flutter imports:
import 'package:flutter/material.dart';

// Package imports:
import 'package:auto_route/auto_route.dart';

// Project imports:
import 'package:turna/application/settings/settings_destination.dart';
import 'package:turna/views/settings/components/remote_settings_section.dart';
import 'package:turna/views/settings/pages/settings_category_body.dart';
import 'package:turna/views/settings/components/settings_account_section.dart';
import 'package:turna/views/settings/components/settings_common.dart';

/// Account category page (formal route: `/settings/account`).
@RoutePage()
class AccountSettingsPage extends StatelessWidget {
  const AccountSettingsPage({super.key});

  @override
  Widget build(BuildContext context) {
    return SettingsScaffold(
      title: SettingsDestination.account.title,
      body: SettingsCategoryBody(
        pageStorageKey: 'settings-account',
        child: const Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SettingsAccountSection(),
            RemoteSettingsSection(destinationId: 'account'),
          ],
        ),
      ),
    );
  }
}
