import 'package:auto_route/auto_route.dart';
import 'package:flutter/material.dart';
import 'package:turna/application/settings/settings_destination.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/service/tab_router.dart';
import 'package:turna/views/widgets/optional_provider.dart';
import 'package:turna/views/widgets/turna_sheet.dart';
import 'package:turna/views/widgets/turna_snack_bar.dart';
import 'package:url_launcher/url_launcher.dart';

/// Executes a whitelisted declarative bundle action inside the view layer.
Future<void> runFeatureAction(
  BuildContext context, {
  required String bundleId,
  required FeatureAction action,
}) async {
  if (action is FeatureOpenPageAction) {
    await context.router.push(
      RemoteFeatureRoute(bundleId: bundleId, pageId: action.pageId),
    );
    return;
  }
  if (action is FeatureOpenRouteAction) {
    await _runCompiledRoute(context, action);
    return;
  }
  if (action is FeatureOpenUrlAction) {
    await _confirmOpenUrl(context, action.url);
    return;
  }
  if (action is FeatureSetSettingAction) {
    await _applyRemoteSetting(context, action);
    return;
  }
  if (action is FeatureStartPracticeAction) {
    await _runPractice(context, action.mode);
  }
}

Future<void> _runCompiledRoute(
  BuildContext context,
  FeatureOpenRouteAction action,
) async {
  switch (action.route) {
    case FeatureCompiledRoute.settings:
      final name = action.settingsDestination;
      if (name == null) {
        if (getIt.isRegistered<TabRouter>()) {
          getIt<TabRouter>().switchTo(TabDestination.settings);
        }
        return;
      }
      SettingsDestination? destination;
      for (final candidate in SettingsDestination.values) {
        if (candidate.name == name) destination = candidate;
      }
      if (destination == null) return;
      await openSettings(context, destination);
    case FeatureCompiledRoute.dictionary:
      await context.router.push(const DictionaryRoute());
    case FeatureCompiledRoute.dailyChallenge:
      await context.router.push(const DailyChallengeRoute());
  }
}

Future<void> _runPractice(
  BuildContext context,
  FeaturePracticeMode mode,
) async {
  switch (mode) {
    case FeaturePracticeMode.srs:
      await context.router.push(const SrsReviewRoute());
    case FeaturePracticeMode.grammar:
      await context.router.push(const GrammarReviewRoute());
    case FeaturePracticeMode.weakWords:
      await context.router.push(const WeakWordsRoute());
    case FeaturePracticeMode.dailyChallenge:
      await context.router.push(const DailyChallengeRoute());
  }
}

Future<void> _confirmOpenUrl(BuildContext context, String url) async {
  final confirmed = await showTurnaConfirmDialog(
    context: context,
    title: AppStrings.featureOpenUrlConfirmTitle,
    message: AppStrings.featureOpenUrlConfirmMessage(url),
    confirmLabel: AppStrings.featureOpenUrlAction,
  );
  if (confirmed != true || !context.mounted) return;
  final uri = Uri.tryParse(url);
  if (uri == null || uri.scheme != 'https') return;
  await launchUrl(uri, mode: LaunchMode.externalApplication);
}

Future<void> _applyRemoteSetting(
  BuildContext context,
  FeatureSetSettingAction action,
) async {
  final store = readOptionalProvider<RemoteConfigStore>(context);
  if (store == null) {
    if (context.mounted) {
      TurnaSnackBar.show(context, AppStrings.featureSettingRejected);
    }
    return;
  }
  try {
    await store.setUserValue(action.settingId, action.value);
    if (context.mounted) {
      TurnaSnackBar.show(context, AppStrings.featureSettingApplied);
    }
  } on RemoteConfigException {
    if (context.mounted) {
      TurnaSnackBar.show(context, AppStrings.featureSettingRejected);
    }
  }
}
