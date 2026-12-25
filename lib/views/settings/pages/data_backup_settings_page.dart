// Dart imports:
import 'dart:async';
import 'dart:io';

// Flutter imports:
import 'package:flutter/material.dart';

// Package imports:
import 'package:auto_route/auto_route.dart';
import 'package:provider/provider.dart';

// Project imports:
import 'package:turna/application/backup/backup_schema.dart';
import 'package:turna/application/game_provider.dart';
import 'package:turna/application/mistake_provider.dart';
import 'package:turna/application/settings/commands/reset_account_command.dart';
import 'package:turna/application/settings/settings_destination.dart';
import 'package:turna/application/migration/turna_migration_import.dart';
import 'package:turna/application/settings/settings_operation_result.dart';
import 'package:turna/core/ohos_target.dart';
import 'package:turna/core/spacing.dart';
import 'package:turna/core/text_styles.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/service/export_service.dart';
import 'package:turna/utils/validated_file_picker.dart';
import 'package:turna/views/settings/components/remote_settings_section.dart';
import 'package:turna/views/settings/components/settings_common.dart';
import 'package:turna/views/settings/pages/settings_category_body.dart';
import 'package:turna/views/widgets/turna_icon.dart';
import 'package:turna/views/widgets/turna_loader.dart';
import 'package:turna/views/widgets/turna_sheet.dart';
import 'package:turna/views/widgets/turna_snack_bar.dart';

/// Data & backup category page (formal route: `/settings/data-backup`).
///
/// Owns the local export / import flow. Import reports only what actually
/// happened: a validated+committed progress restore, an honest "legacy
/// course payload ignored" note for old v1 files, structured error codes
/// for rejections — never a blanket success for skipped work.
@RoutePage()
class DataBackupSettingsPage extends StatelessWidget {
  const DataBackupSettingsPage({super.key});

  @override
  Widget build(BuildContext context) {
    return SettingsScaffold(
      title: SettingsDestination.dataAndBackup.title,
      body: SettingsCategoryBody(
        pageStorageKey: 'settings-data-backup',
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SettingsSectionTitle(
              iconId: TurnaIconId.storage,
              title: AppStrings.settingsDataSectionTitle,
            ),
            const SizedBox(height: 8),
            SettingsCard(
              children: [
                SettingsActionTile(
                  iconId: TurnaIconId.share,
                  title: AppStrings.settingsExportDataTitle,
                  subtitle: AppStrings.settingsExportDataSubtitle,
                  onTap: (context) => _openExportSheet(context),
                ),
                settingsTileDivider(context),
                SettingsActionTile(
                  iconId: TurnaIconId.upload,
                  title: AppStrings.settingsImportDataTitle,
                  subtitle: AppStrings.settingsImportDataSubtitle,
                  onTap: (context) => _importData(context),
                ),
                settingsTileDivider(context),
                // 远程备份（WebDAV）不在鸿蒙伴生范围（ADR 0047 排除项）：
                // 入口 tile 一并隐藏，页面内的「平台不支持」卡片只是兜底。
                if (!isDegraded(OhosDegradation.remoteBackup)) ...[
                  SettingsActionTile(
                    iconId: TurnaIconId.upload,
                    title: AppStrings.settingsRemoteBackupTitle,
                    subtitle: AppStrings.settingsRemoteBackupSubtitle,
                    onTap: (context) =>
                        context.router.push(const RemoteBackupRoute()),
                  ),
                  settingsTileDivider(context),
                ],
                // Independent migration-package entry (ADR 0043): a
                // turna-migration-v1 zip from another platform (OHOS EOL
                // export) — deliberately separate from the JSON backup
                // import above. Legacy Anki rows land as pending
                // migration and never activate the old scheduler.
                SettingsActionTile(
                  iconId: TurnaIconId.download,
                  title: AppStrings.settingsMigrationPackTileTitle,
                  subtitle: AppStrings.settingsMigrationPackTileSubtitle,
                  onTap: (context) => _importMigrationPackage(context),
                ),
              ],
            ),
            const SizedBox(height: 20),
            SettingsSectionTitle(
              iconId: TurnaIconId.timer,
              title: AppStrings.settingsLearningRecordsTitle,
            ),
            const SizedBox(height: 8),
            SettingsCard(
              children: [
                SettingsActionTile(
                  iconId: TurnaIconId.deleteSweep,
                  title: AppStrings.settingsClearMistakeLogTitle,
                  subtitle: AppStrings.settingsClearMistakeLogSubtitle,
                  iconColor: TurnaTheme.anatolianClay,
                  iconBackground: TurnaTheme.anatolianClay.withValues(
                    alpha: 0.10,
                  ),
                  onTap: (context) => _confirmClearMistakes(context),
                ),
              ],
            ),
            const SizedBox(height: 20),
            SettingsSectionTitle(
              iconId: TurnaIconId.warning,
              title: AppStrings.settingsDangerZoneTitle,
            ),
            const SizedBox(height: 8),
            SettingsCard(
              children: [
                SettingsActionTile(
                  iconId: TurnaIconId.restart,
                  title: AppStrings.settingsResetProgressTitle,
                  subtitle: AppStrings.settingsResetProgressSubtitle,
                  iconColor: TurnaTheme.error,
                  iconBackground: TurnaTheme.error.withValues(alpha: 0.09),
                  onTap: (context) => _confirmResetProgress(context),
                ),
                settingsTileDivider(context),
                SettingsActionTile(
                  iconId: TurnaIconId.delete,
                  title: AppStrings.accountResetTitle,
                  subtitle: AppStrings.accountResetSubtitle,
                  iconColor: TurnaTheme.error,
                  iconBackground: TurnaTheme.error.withValues(alpha: 0.09),
                  onTap: (context) => _confirmResetAccount(context),
                ),
              ],
            ),
            const RemoteSettingsSection(destinationId: 'dataAndBackup'),
          ],
        ),
      ),
    );
  }

  Future<void> _confirmClearMistakes(BuildContext context) async {
    final mistakeProvider = context.read<MistakeProvider>();
    final confirmed = await showTurnaConfirmDialog(
      context: context,
      title: AppStrings.settingsClearMistakeDialogTitle,
      message: AppStrings.settingsClearMistakeDialogMessage,
      confirmLabel: AppStrings.settingsClearMistakeConfirm,
      destructive: true,
    );
    if (confirmed == true) {
      await mistakeProvider.clear();
      if (context.mounted) {
        _showSnack(context, AppStrings.settingsMistakeLogCleared);
      }
    }
  }

  Future<void> _confirmResetProgress(BuildContext context) async {
    final gameProvider = context.read<GameProvider>();
    final confirmed = await showTurnaConfirmDialog(
      context: context,
      title: AppStrings.settingsResetProgressDialogTitle,
      message: AppStrings.settingsResetProgressDialogMessage,
      confirmLabel: AppStrings.settingsResetProgressConfirm,
      destructive: true,
    );
    if (confirmed == true) {
      await gameProvider.resetLessonProgress();
      if (context.mounted) {
        _showSnack(context, AppStrings.settingsProgressReset);
      }
    }
  }

  Future<void> _confirmResetAccount(BuildContext context) async {
    final choice = await showTurnaFormDialog<String>(
      context: context,
      title: AppStrings.accountResetDialogTitle,
      body: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            AppStrings.accountResetDialogMessage,
            style: AppTextStyles.bodyText(context)
                .copyWith(color: TurnaTheme.textSecondaryColor(context)),
          ),
          const SizedBox(height: AppSpacing.md),
          OutlinedButton.icon(
            onPressed: () => Navigator.of(context).pop('export'),
            icon: const TurnaIcon(TurnaIconId.share, size: 16),
            label: Text(AppStrings.accountResetExportFirst),
          ),
        ],
      ),
      actions: [
        TurnaSheetAction(
          label: AppStrings.commonCancel,
          onPressed: () => Navigator.of(context).pop(),
        ),
        TurnaSheetAction(
          label: AppStrings.accountResetConfirm,
          primary: true,
          destructive: true,
          onPressed: () => Navigator.of(context).pop('reset'),
        ),
      ],
    );
    if (!context.mounted) return;
    if (choice == 'export') {
      await _openExportSheet(context);
      return;
    }
    if (choice != 'reset') return;

    unawaited(
      showTurnaFormDialog<void>(
        context: context,
        title: AppStrings.accountResetTitle,
        barrierDismissible: false,
        body: const PopScope(
          canPop: false,
          child: Padding(
            padding: EdgeInsets.symmetric(vertical: AppSpacing.lg),
            child: Center(child: TurnaLoader.inline()),
          ),
        ),
        actions: const [],
      ),
    );

    final result = await getIt<ResetAccountCommand>().execute();
    if (!context.mounted) return;
    Navigator.of(context, rootNavigator: true).pop();
    switch (result) {
      case SettingsOperationSuccess():
        _showSnack(context, AppStrings.accountResetDone);
      case SettingsOperationFailure(:final userMessage):
        _showSnack(context, userMessage);
    }
  }

  void _showSnack(BuildContext context, String message) {
    TurnaSnackBar.show(context, message);
  }

  Future<void> _openExportSheet(BuildContext context) async {
    await showTurnaSheet<void>(
      context: context,
      title: AppStrings.settingsExportSheetTitle,
      subtitle: AppStrings.settingsExportSubtitle,
      body: const _ExportSheet(),
    );
  }

  /// turna-migration-v1 import (ADR 0043). Validation is fail-closed;
  /// the dialog reports exact outcomes, including ignored legacy imports.
  Future<void> _importMigrationPackage(BuildContext context) async {
    String? pickedPath;
    try {
      pickedPath = (await ValidatedFilePicker.pickFiles(
        allowedExtensions: const ['zip'],
      ))
          ?.files
          .single
          .path;
    } on ValidatedFilePickerInvalidExtension {
      if (context.mounted) {
        _showSnack(context, AppStrings.settingsMigrationPackZipOnly);
      }
      return;
    }
    if (pickedPath == null || !context.mounted) return;

    final confirmed = await showTurnaConfirmDialog(
      context: context,
      title: AppStrings.settingsMigrationPackDialogTitle,
      message: AppStrings.settingsMigrationPackDialogMessage,
      confirmLabel: AppStrings.settingsMigrationPackConfirm,
    );
    if (confirmed != true || !context.mounted) return;

    try {
      final importer = getIt<TurnaMigrationImporter>();
      final result = await importer.importFrom(File(pickedPath));
      if (!context.mounted) return;
      if (result.applied) {
        final ignored = result.legacyIgnoredImports.isEmpty
            ? ''
            : AppStrings.settingsMigrationPackIgnoredLegacy(
                result.legacyIgnoredImports.length,
              );
        _showSnack(
          context,
          AppStrings.settingsMigrationPackDone(
            result.restoredSrsStates,
            result.restoredReviewEvents,
            ignored,
          ),
        );
      } else {
        _showSnack(
          context,
          AppStrings.settingsMigrationPackRejected(
            _rejectionText(result.rejection),
          ),
        );
      }
    } catch (e) {
      if (context.mounted) {
        _showSnack(context, AppStrings.settingsMigrationPackFailed(e));
      }
    }
  }

  String _rejectionText(TurnaMigrationImportRejection? rejection) {
    return switch (rejection) {
      TurnaMigrationImportRejection.notAZip =>
        AppStrings.migrationRejectNotAZip,
      TurnaMigrationImportRejection.zipSlipEntry =>
        AppStrings.migrationRejectZipSlip,
      TurnaMigrationImportRejection.missingManifest =>
        AppStrings.migrationRejectMissingManifest,
      TurnaMigrationImportRejection.unknownFormat =>
        AppStrings.migrationRejectUnknownFormat,
      TurnaMigrationImportRejection.schemaTooNew =>
        AppStrings.migrationRejectSchemaTooNew,
      TurnaMigrationImportRejection.missingSha256Sums =>
        AppStrings.migrationRejectMissingSums,
      TurnaMigrationImportRejection.checksumMismatch =>
        AppStrings.migrationRejectChecksumMismatch,
      TurnaMigrationImportRejection.missingRequiredEntry =>
        AppStrings.migrationRejectMissingEntry,
      TurnaMigrationImportRejection.insufficientSpace =>
        AppStrings.migrationRejectInsufficientSpace,
      TurnaMigrationImportRejection.archiveTooLarge =>
        AppStrings.migrationRejectArchiveTooLarge,
      TurnaMigrationImportRejection.applyFailed =>
        AppStrings.migrationRejectApplyFailed,
      null => AppStrings.migrationRejectUnknown,
    };
  }

  Future<void> _importData(BuildContext context) async {
    String? pickedPath;
    try {
      pickedPath = (await ValidatedFilePicker.pickFiles(
        allowedExtensions: const ['json'],
      ))
          ?.files
          .single
          .path;
    } on ValidatedFilePickerInvalidExtension {
      // Non-JSON selection is a user error worth explaining, not a silent
      // return that looks like the import did nothing.
      if (context.mounted) {
        _showSnack(context, AppStrings.settingsImportJsonOnly);
      }
      return;
    }
    if (pickedPath == null) return; // user cancelled
    if (!context.mounted) return;

    final confirmed = await showTurnaConfirmDialog(
      context: context,
      title: AppStrings.settingsImportDataDialogTitle,
      message: AppStrings.settingsImportDataDialogMessage,
      confirmLabel: AppStrings.settingsImportDataConfirm,
    );
    if (confirmed != true) return;
    if (!context.mounted) return;

    unawaited(
      showTurnaFormDialog<void>(
        context: context,
        title: AppStrings.settingsImportDataTitle,
        barrierDismissible: false,
        body: const PopScope(
          canPop: false,
          child: Padding(
            padding: EdgeInsets.symmetric(vertical: AppSpacing.lg),
            child: Center(child: TurnaLoader.inline()),
          ),
        ),
        actions: const [],
      ),
    );

    try {
      final outcome = await getIt<ExportService>().importFromFile(pickedPath);
      if (context.mounted) {
        Navigator.of(context, rootNavigator: true).pop();
      }
      if (!context.mounted) return;
      if (outcome.progressRestored) {
        // Runtime providers were already refreshed through the
        // PostRestoreReloadRegistry; surface any step that still failed.
        if (outcome.reload.failures.isNotEmpty) {
          _showSnack(
            context,
            AppStrings.settingsProgressRestored +
                AppStrings.settingsProgressRestoredPartialSuffix,
          );
        } else {
          _showSnack(context, AppStrings.settingsProgressRestored);
        }
      } else if (outcome.legacyCoursePayloadIgnored) {
        _showSnack(context, AppStrings.settingsImportBuiltinOnly);
      } else {
        _showSnack(context, AppStrings.settingsNothingToImport);
      }
    } on BackupSchemaException catch (error) {
      if (context.mounted) {
        Navigator.of(context, rootNavigator: true).pop();
        _showSnack(context, error.userMessage);
      }
    } on Object catch (error) {
      if (context.mounted) {
        Navigator.of(context, rootNavigator: true).pop();
        _showSnack(context, AppStrings.settingsImportFailed(error));
      }
    }
  }
}

/// Export bottom sheet body rendered inside [showTurnaSheet]. The legacy
/// "include course content" option is gone — it only ever exported copies of
/// bundled course assets (no user data) and the import path could never
/// honestly apply them.
class _ExportSheet extends StatefulWidget {
  const _ExportSheet();

  @override
  State<_ExportSheet> createState() => _ExportSheetState();
}

class _ExportSheetState extends State<_ExportSheet> {
  bool _exporting = false;

  Future<void> _export() async {
    setState(() => _exporting = true);
    try {
      final service = getIt<ExportService>();
      final file = await service.export();
      await service.share(file);
      if (mounted) unawaited(Navigator.of(context).maybePop());
    } catch (e) {
      if (mounted) {
        TurnaSnackBar.show(context, AppStrings.settingsExportFailed(e));
      }
    } finally {
      if (mounted) setState(() => _exporting = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return SingleChildScrollView(
      padding: const EdgeInsets.fromLTRB(
        AppSpacing.pageMargin,
        AppSpacing.xs,
        AppSpacing.pageMargin,
        AppSpacing.lg,
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            AppStrings.settingsExportIncludes,
            style: AppTextStyles.caption(context)
                .copyWith(color: TurnaTheme.textHintColor(context)),
          ),
          const SizedBox(height: AppSpacing.lg),
          SizedBox(
            width: double.infinity,
            child: FilledButton.icon(
              onPressed: _exporting ? null : _export,
              icon: _exporting
                  ? const TurnaLoader.button(color: TurnaTheme.textOnPrimary)
                  : const TurnaIcon(
                      TurnaIconId.share,
                      size: 18,
                      color: TurnaTheme.textOnPrimary,
                    ),
              label: Text(
                _exporting
                    ? AppStrings.settingsExporting
                    : AppStrings.settingsExportButton,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
