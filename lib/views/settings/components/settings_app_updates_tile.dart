import 'dart:async';

import 'package:auto_route/auto_route.dart';
import 'package:flutter/material.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:provider/provider.dart';
import 'package:turna/application/update/code_patch_coordinator.dart';
import 'package:turna/application/update/foreground_update_coordinator.dart';
import 'package:turna/application/update/native_update_service.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/core/spacing.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/service/remote_update/code_patch_client.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';
import 'package:turna/views/settings/components/primitives/settings_section.dart';
import 'package:turna/views/widgets/turna_icon.dart';
import 'package:turna/views/widgets/turna_loader.dart';
import 'package:turna/views/widgets/turna_sheet.dart';
import 'package:turna/views/widgets/turna_snack_bar.dart';

T? _maybeProviderRead<T>(BuildContext context) {
  try {
    return context.read<T>();
  } on ProviderNotFoundException {
    return null;
  }
}

T? _maybeProviderWatch<T>(BuildContext context) {
  try {
    return context.watch<T>();
  } on ProviderNotFoundException {
    return null;
  }
}

bool get _isCodePatchUpdaterAvailable {
  try {
    return getIt.isRegistered<CodePatchClient>() &&
        getIt<CodePatchClient>().isAvailable;
  } on Object {
    return false;
  }
}

typedef _PatchSnapshot = ({int? currentPatch, int? nextPatch});

Future<_PatchSnapshot> _readPatchSnapshot() async {
  if (!getIt.isRegistered<CodePatchCoordinator>()) {
    return (currentPatch: null, nextPatch: null);
  }
  try {
    final info = await getIt<CodePatchCoordinator>().heartbeatInfo();
    final rawCurrent = info['currentPatch'];
    final rawNext = info['nextPatch'];
    return (
      currentPatch: rawCurrent is int ? rawCurrent : null,
      nextPatch: rawNext is int ? rawNext : null,
    );
  } on Object {
    // Local patch probe failure falls back to unknown patch numbers.
    return (currentPatch: null, nextPatch: null);
  }
}

Future<String?> _loadBaseVersionLabel() async {
  try {
    final info = getIt.isRegistered<PackageInfo>()
        ? getIt<PackageInfo>()
        : await PackageInfo.fromPlatform();
    if (info.version.isEmpty) return null;
    return info.buildNumber.isEmpty
        ? info.version
        : '${info.version}+${info.buildNumber}';
  } on Object {
    // PackageInfo channel is unavailable in bare harnesses / exotic platforms.
    return null;
  }
}

/// Formats `appVersion+build · 代码补丁 #P · 内容 rN` (or built-in content).
/// The code-patch segment is omitted on builds without Shorebird code push.
String buildAppUpdatesCompositeVersion({
  required String baseVersion,
  required bool patchAvailable,
  required int? currentPatch,
  required int? activeReleaseId,
}) {
  final contentLabel = activeReleaseId == null
      ? AppStrings.appUpdatesBuiltinContentLabel
      : AppStrings.appUpdatesContentReleaseLabel(activeReleaseId);
  final patchLabel = patchAvailable
      ? AppStrings.appUpdatesCodePatchLabel(currentPatch ?? 0)
      : null;
  return AppStrings.appUpdatesCompositeVersion(
    baseVersion,
    patchLabel,
    contentLabel,
  );
}

/// Advanced-settings entry for signed remote updates.
class SettingsAppUpdatesTile extends StatelessWidget {
  const SettingsAppUpdatesTile({super.key});

  @override
  Widget build(BuildContext context) {
    final native = _maybeProviderWatch<NativeUpdateService>(context);
    if (!getIt.isRegistered<UpdateController>()) {
      return const SizedBox.shrink();
    }
    final subtitle = native != null &&
            native.mandatory &&
            native.status != 'satisfied' &&
            native.status != 'idle'
        ? AppStrings.appUpdatesNativeMandatoryTileBadge
        : (native != null && native.readyToInstall
            ? AppStrings.appUpdatesNativeReadyTileBadge
            : AppStrings.settingsAdvancedAppUpdatesSubtitle);
    return SettingsNavigationTile(
      iconId: TurnaIconId.download,
      title: AppStrings.settingsAdvancedAppUpdatesTitle,
      subtitle: subtitle,
      onTap: (_) {
        unawaited(_openUpdatesSheet(context));
      },
    );
  }

  static Future<void> _openUpdatesSheet(BuildContext context) {
    return showTurnaSheet<void>(
      context: context,
      title: AppStrings.appUpdatesTitle,
      subtitle: AppStrings.appUpdatesSubtitle,
      isScrollControlled: true,
      body: const AppUpdatesSheetBody(),
    );
  }
}

class AppUpdatesSheetBody extends StatefulWidget {
  const AppUpdatesSheetBody({super.key});

  @override
  State<AppUpdatesSheetBody> createState() => _AppUpdatesSheetBodyState();
}

class _AppUpdatesSheetBodyState extends State<AppUpdatesSheetBody> {
  final _endpointController = TextEditingController();
  bool _endpointInitialized = false;
  String? _endpointError;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_endpointInitialized) return;
    _endpointInitialized = true;
    final controller = context.read<UpdateController>();
    unawaited(controller.init());
    _endpointController.text = controller.storedDevEndpoint ??
        (controller.channel == ReleaseChannel.dev
            ? (controller.endpoint ?? '')
            : '');
  }

  @override
  void dispose() {
    _endpointController.dispose();
    super.dispose();
  }

  Future<void> _previewUpdate() async {
    final controller = context.read<UpdateController>();
    final preview = await controller.previewStaged();
    if (!mounted || preview == null) return;
    final targets = preview.featureTargets;
    if (targets.isEmpty) return;
    final target = targets.first;
    await context.router.push(
      RemoteFeatureRoute(bundleId: target.bundleId, pageId: target.pageId),
    );
    if (mounted) controller.clearStagedPreview();
  }

  Future<void> _saveEndpoint() async {
    final controller = context.read<UpdateController>();
    try {
      await controller.saveDevEndpoint(_endpointController.text);
      if (!mounted) return;
      setState(() {
        _endpointError = null;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _endpointError =
            error is UpdateUrlException ? error.message : error.toString();
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final controller = context.watch<UpdateController>();
    final manifest = controller.availableManifest;
    final lastCheck = controller.lastCheckAt;
    return SingleChildScrollView(
      padding: const EdgeInsets.fromLTRB(16, 8, 16, 28),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const AppUpdatesNativeSection(),
          _InfoRow(
            label: AppStrings.appUpdatesChannelLabel,
            value: controller.channelId,
          ),
          _InfoRow(
            label: AppStrings.appUpdatesActiveVersionLabel,
            value: controller.activeRelease?.toString() ??
                AppStrings.appUpdatesBuiltinVersion,
          ),
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 6),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  AppStrings.appUpdatesCompositeVersionLabel,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
                const SizedBox(height: 2),
                AppUpdatesCompositeVersion(
                  activeRelease: controller.activeRelease,
                ),
              ],
            ),
          ),
          if (manifest != null && manifest.notes.isNotEmpty)
            _InfoRow(
              label: AppStrings.appUpdatesNotesLabel,
              value: manifest.notes,
            ),
          _InfoRow(
            label: AppStrings.appUpdatesLastCheckLabel,
            value: lastCheck == null
                ? AppStrings.appUpdatesNotChecked
                : _formatTime(lastCheck),
          ),
          _InfoRow(
            label: AppStrings.appUpdatesMediaCacheLabel,
            value: AppStrings.appUpdatesMediaCacheSize(
              controller.mediaCacheBytes,
            ),
          ),
          const SizedBox(height: 8),
          if (controller.phase != UpdateJobPhase.idle) ...[
            LinearProgressIndicator(
              value: controller.phase == UpdateJobPhase.downloading &&
                      controller.totalBytes > 0
                  ? (controller.receivedBytes / controller.totalBytes)
                      .clamp(0.0, 1.0)
                  : null,
            ),
            const SizedBox(height: 6),
            Text(
              _phaseLabel(controller.phase),
              style: Theme.of(context).textTheme.bodySmall,
            ),
            if (controller.phase == UpdateJobPhase.downloading &&
                controller.totalBytes > 0)
              Text(
                AppStrings.appUpdatesProgress(
                  controller.receivedBytes,
                  controller.totalBytes,
                ),
                style: Theme.of(context).textTheme.bodySmall,
              ),
            const SizedBox(height: 8),
          ],
          if (controller.statusMessage != null) ...[
            Text(
              controller.statusMessage!,
              style: Theme.of(context).textTheme.bodyMedium,
            ),
            const SizedBox(height: 8),
          ],
          if (controller.lastError != null) ...[
            Text(
              controller.lastError!,
              style: TextStyle(
                color: Theme.of(context).colorScheme.error,
              ),
            ),
            const SizedBox(height: 8),
          ],
          const AppUpdatesCodePatchSection(),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              FilledButton(
                onPressed: controller.isBusy
                    ? null
                    : () {
                        unawaited(controller.checkNow());
                      },
                child: Text(AppStrings.appUpdatesCheckNow),
              ),
              if (controller.hasStaged)
                OutlinedButton(
                  key: const Key('app-updates-preview'),
                  onPressed: controller.isBusy
                      ? null
                      : () {
                          unawaited(_previewUpdate());
                        },
                  child: Text(AppStrings.appUpdatesPreview),
                ),
              if (controller.hasStaged)
                OutlinedButton(
                  onPressed: controller.isBusy
                      ? null
                      : () {
                          unawaited(controller.applyPending());
                        },
                  child: Text(AppStrings.appUpdatesApplyPending),
                ),
              if (controller.hasRollback)
                OutlinedButton(
                  onPressed: controller.isBusy
                      ? null
                      : () {
                          unawaited(controller.rollbackToPrevious());
                        },
                  child: Text(AppStrings.appUpdatesRollback),
                ),
            ],
          ),
          const SizedBox(height: 12),
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            title: Text(AppStrings.appUpdatesAutoApply),
            value: controller.autoApply,
            onChanged: (value) {
              unawaited(controller.setAutoApply(value));
            },
          ),
          if (controller.devEditingAllowed) ...[
            const SizedBox(height: 8),
            Text(
              AppStrings.appUpdatesDevSection,
              style: Theme.of(context).textTheme.titleSmall,
            ),
            const SizedBox(height: 8),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final channel in ReleaseChannel.values)
                  ChoiceChip(
                    label: Text(channel.id),
                    selected: controller.channel == channel,
                    onSelected: controller.isBusy
                        ? null
                        : (_) {
                            unawaited(controller.setChannel(channel));
                          },
                  ),
              ],
            ),
            const SizedBox(height: 12),
            TextField(
              controller: _endpointController,
              keyboardType: TextInputType.url,
              autocorrect: false,
              decoration: InputDecoration(
                labelText: AppStrings.appUpdatesDevEndpointLabel,
                border: const OutlineInputBorder(),
              ),
            ),
            if (_endpointError != null)
              Padding(
                padding: const EdgeInsets.only(top: 6),
                child: Text(
                  _endpointError!,
                  style: TextStyle(
                    color: Theme.of(context).colorScheme.error,
                  ),
                ),
              ),
            const SizedBox(height: 8),
            Align(
              alignment: Alignment.centerLeft,
              child: OutlinedButton(
                onPressed: controller.isBusy ? null : _saveEndpoint,
                child: Text(AppStrings.appUpdatesSaveEndpoint),
              ),
            ),
            const SizedBox(height: 8),
            _InfoRow(
              label: AppStrings.appUpdatesDeviceIdLabel,
              value: controller.deviceId,
            ),
          ],
        ],
      ),
    );
  }

  static String _phaseLabel(UpdateJobPhase phase) => switch (phase) {
        UpdateJobPhase.idle => '',
        UpdateJobPhase.checking => AppStrings.appUpdatesPhaseChecking,
        UpdateJobPhase.downloading => AppStrings.appUpdatesPhaseDownloading,
        UpdateJobPhase.validating => AppStrings.appUpdatesPhaseValidating,
        UpdateJobPhase.applying => AppStrings.appUpdatesPhaseApplying,
        UpdateJobPhase.rollingBack => AppStrings.appUpdatesPhaseRollingBack,
      };
}

class _CompositeInputs {
  const _CompositeInputs(this.baseVersion, this.currentPatch, this.nextPatch);

  final String? baseVersion;
  final int? currentPatch;
  final int? nextPatch;
}

Future<_CompositeInputs> _loadCompositeInputs() async {
  final base = await _loadBaseVersionLabel();
  final patches = await _readPatchSnapshot();
  return _CompositeInputs(base, patches.currentPatch, patches.nextPatch);
}

/// Composite version line: `appVersion+build · 代码补丁 #P · 内容 rN`.
class AppUpdatesCompositeVersion extends StatefulWidget {
  const AppUpdatesCompositeVersion({
    super.key,
    required this.activeRelease,
    this.baseVersionOverride,
    this.patchAvailableOverride,
  });

  final UpdateReleaseRef? activeRelease;

  /// Deterministic base label override for previews / tests.
  final String? baseVersionOverride;

  /// Overrides Shorebird availability (defaults to `CodePatchClient`).
  final bool? patchAvailableOverride;

  @override
  State<AppUpdatesCompositeVersion> createState() =>
      _AppUpdatesCompositeVersionState();
}

class _AppUpdatesCompositeVersionState
    extends State<AppUpdatesCompositeVersion> {
  late Future<_CompositeInputs> _future = _loadCompositeInputs();
  ForegroundUpdateCoordinator? _coordinator;
  bool _wasRunning = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final next = _maybeProviderRead<ForegroundUpdateCoordinator>(context);
    if (!identical(next, _coordinator)) {
      _coordinator?.removeListener(_onCoordinatorChanged);
      _coordinator = next;
      next?.addListener(_onCoordinatorChanged);
    }
  }

  @override
  void dispose() {
    _coordinator?.removeListener(_onCoordinatorChanged);
    super.dispose();
  }

  void _onCoordinatorChanged() {
    final coordinator = _coordinator;
    if (coordinator == null || !mounted) return;
    final running = coordinator.isRunning;
    if (_wasRunning && !running) {
      setState(() {
        _future = _loadCompositeInputs();
      });
    }
    _wasRunning = running;
  }

  @override
  Widget build(BuildContext context) {
    final patchAvailable =
        widget.patchAvailableOverride ?? _isCodePatchUpdaterAvailable;
    return FutureBuilder<_CompositeInputs>(
      future: _future,
      builder: (context, snapshot) {
        final base = widget.baseVersionOverride ??
            snapshot.data?.baseVersion ??
            AppStrings.appUpdatesBuiltinVersion;
        final currentPatch = snapshot.data?.currentPatch;
        final nextPatch = snapshot.data?.nextPatch;
        final hasPendingRestart =
            patchAvailable && nextPatch != null && nextPatch != currentPatch;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              buildAppUpdatesCompositeVersion(
                baseVersion: base,
                patchAvailable: patchAvailable,
                currentPatch: currentPatch,
                activeReleaseId: widget.activeRelease?.releaseId,
              ),
              key: const Key('app-updates-composite-version'),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
            if (hasPendingRestart) ...[
              const SizedBox(height: AppSpacing.xs),
              Text(
                AppStrings.appUpdatesCodePatchRestartHint,
                key: const Key('app-updates-patch-restart-hint'),
                style: Theme.of(context).textTheme.bodySmall?.copyWith(
                      color: TurnaTheme.brandTeal,
                    ),
              ),
            ],
          ],
        );
      },
    );
  }
}

/// Code-patch status and manual foreground sync trigger inside updates sheet.
class AppUpdatesCodePatchSection extends StatefulWidget {
  const AppUpdatesCodePatchSection({super.key});

  @override
  State<AppUpdatesCodePatchSection> createState() =>
      _AppUpdatesCodePatchSectionState();
}

class _AppUpdatesCodePatchSectionState
    extends State<AppUpdatesCodePatchSection> {
  late Future<_PatchSnapshot> _patchFuture = _readPatchSnapshot();

  Future<void> _syncNow() async {
    final coordinator =
        _maybeProviderRead<ForegroundUpdateCoordinator>(context);
    if (coordinator == null || coordinator.isRunning) return;
    await coordinator.syncNow(force: true);
    if (!mounted) return;
    setState(() {
      _patchFuture = _readPatchSnapshot();
    });
    TurnaSnackBar.maybeShow(
      context,
      coordinator.lastErrorMessage == null
          ? AppStrings.appUpdatesSyncDone
          : AppStrings.appUpdatesSyncFailedHint,
    );
  }

  @override
  Widget build(BuildContext context) {
    final foreground =
        _maybeProviderWatch<ForegroundUpdateCoordinator>(context);
    final patchAvailable = _isCodePatchUpdaterAvailable;
    if (foreground == null && !patchAvailable) {
      return const SizedBox.shrink();
    }
    final isRunning = foreground?.isRunning ?? false;
    final bodySmall = Theme.of(context).textTheme.bodySmall;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: AppSpacing.sm),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            AppStrings.appUpdatesCodePatchSectionTitle,
            style: Theme.of(context).textTheme.titleSmall,
          ),
          const SizedBox(height: AppSpacing.xs),
          if (patchAvailable)
            FutureBuilder<_PatchSnapshot>(
              future: _patchFuture,
              builder: (context, snapshot) {
                final current = snapshot.data?.currentPatch;
                final next = snapshot.data?.nextPatch;
                final showNext = next != null && next != current;
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    _InfoRow(
                      label: AppStrings.appUpdatesCodePatchCurrentLabel,
                      value: current == null
                          ? AppStrings.appUpdatesCodePatchNone
                          : '#$current',
                    ),
                    if (showNext) ...[
                      _InfoRow(
                        label: AppStrings.appUpdatesCodePatchNextLabel,
                        value: '#$next',
                      ),
                      Text(
                        AppStrings.appUpdatesCodePatchRestartHint,
                        style: bodySmall?.copyWith(
                          color: TurnaTheme.brandTeal,
                        ),
                      ),
                    ],
                    const SizedBox(height: AppSpacing.xs),
                    Text(
                      AppStrings.appUpdatesRestartEffectiveNote,
                      style: bodySmall?.copyWith(
                        color: TurnaTheme.textHintColor(context),
                      ),
                    ),
                  ],
                );
              },
            )
          else
            Text(
              AppStrings.appUpdatesCodePatchUnavailable,
              style: bodySmall?.copyWith(
                color: TurnaTheme.textHintColor(context),
              ),
            ),
          if (foreground != null) ...[
            const SizedBox(height: AppSpacing.sm),
            Align(
              alignment: Alignment.centerLeft,
              child: OutlinedButton(
                key: const Key('app-updates-sync-now'),
                onPressed: isRunning ? null : () => unawaited(_syncNow()),
                child: isRunning
                    ? Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          const TurnaLoader.inline(size: 16),
                          const SizedBox(width: AppSpacing.sm),
                          Flexible(child: Text(AppStrings.appUpdatesSyncing)),
                        ],
                      )
                    : Text(AppStrings.appUpdatesSyncNow),
              ),
            ),
            if (foreground.lastSyncAt != null)
              _InfoRow(
                label: AppStrings.appUpdatesLastSyncLabel,
                value: _formatTime(foreground.lastSyncAt!),
              ),
            if (foreground.lastErrorMessage != null)
              Padding(
                padding: const EdgeInsets.only(top: AppSpacing.xs),
                child: Text(
                  AppStrings.appUpdatesSyncFailedHint,
                  style: TextStyle(
                    color: Theme.of(context).colorScheme.error,
                  ),
                ),
              ),
          ],
        ],
      ),
    );
  }
}

String _formatTime(DateTime time) {
  final local = time.toLocal();
  String two(int value) => value.toString().padLeft(2, '0');
  return '${local.year}-${two(local.month)}-${two(local.day)} '
      '${two(local.hour)}:${two(local.minute)}';
}

/// Native full-package (APK / store) fallback update section.
class AppUpdatesNativeSection extends StatelessWidget {
  const AppUpdatesNativeSection({super.key});

  static String _statusLabel(NativeUpdateService service) =>
      switch (service.status) {
        'downloading' => AppStrings.appUpdatesNativeStatusDownloading,
        'ready_to_install' => AppStrings.appUpdatesNativeStatusReady,
        'installing' => AppStrings.appUpdatesNativeStatusInstalling,
        'native_install_intent' =>
          AppStrings.appUpdatesNativeStatusInstallIntent,
        'store_available' => AppStrings.appUpdatesNativeStatusStore,
        'native_store_opened' => AppStrings.appUpdatesNativeStatusStoreOpened,
        'failed' => AppStrings.appUpdatesNativeStatusFailed,
        _ => AppStrings.appUpdatesNativeStatusAvailable,
      };

  Future<void> _openStore(
    BuildContext context,
    NativeUpdateService service,
  ) async {
    final ok = await service.openStore();
    if (!ok && context.mounted) {
      TurnaSnackBar.maybeShow(
        context,
        AppStrings.appUpdatesNativeStoreOpenFailed,
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final service = _maybeProviderWatch<NativeUpdateService>(context);
    if (service == null) return const SizedBox.shrink();
    final status = service.status;
    if (status == 'idle' || status == 'satisfied') {
      return const SizedBox.shrink();
    }

    final rawMode = service.directive?['mode'];
    final mode = rawMode is String ? rawMode : 'apk';
    final isStoreMode = mode == 'store' ||
        status == 'store_available' ||
        status == 'native_store_opened';
    final isInstallable = service.readyToInstall ||
        status == 'ready_to_install' ||
        status == 'native_install_intent';
    final progressValue = service.progress.clamp(0.0, 1.0);
    final versionName = service.versionName;
    final build = service.targetBuildNumber;
    final targetLabel = versionName == null || versionName.isEmpty
        ? (build == null
            ? AppStrings.appUpdatesBuiltinVersion
            : AppStrings.appUpdatesNativeTargetBuild(build))
        : AppStrings.appUpdatesNativeTargetVersion(versionName, build);
    final showMandatoryBanner =
        service.mandatory && status != 'satisfied' && status != 'idle';
    final bodySmall = Theme.of(context).textTheme.bodySmall;

    return Padding(
      padding: const EdgeInsets.only(bottom: AppSpacing.md),
      child: Column(
        key: const Key('app-updates-native-section'),
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (showMandatoryBanner) ...[
            Container(
              key: const Key('app-updates-native-mandatory-banner'),
              padding: const EdgeInsets.all(AppSpacing.md),
              decoration: BoxDecoration(
                color: TurnaTheme.warningSurface(context),
                borderRadius: TurnaTheme.borderRadius,
                border: Border.all(color: TurnaTheme.warning),
              ),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Padding(
                    padding: EdgeInsets.only(top: 2),
                    child: TurnaIcon(
                      TurnaIconId.warning,
                      size: 18,
                      color: TurnaTheme.warning,
                    ),
                  ),
                  const SizedBox(width: AppSpacing.sm),
                  Expanded(
                    child: Text(
                      AppStrings.appUpdatesNativeMandatoryBanner,
                      style: bodySmall,
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(height: AppSpacing.md),
          ],
          Text(
            AppStrings.appUpdatesNativeSectionTitle,
            style: Theme.of(context).textTheme.titleSmall,
          ),
          _InfoRow(
            label: AppStrings.appUpdatesNativeTargetLabel,
            value: targetLabel,
          ),
          Text(_statusLabel(service), style: bodySmall),
          if (status == 'downloading') ...[
            const SizedBox(height: AppSpacing.sm),
            LinearProgressIndicator(
              value: progressValue,
              color: Theme.of(context).colorScheme.primary,
            ),
            const SizedBox(height: AppSpacing.xs),
            Text(
              AppStrings.appUpdatesNativeProgressPercent(
                (progressValue * 100).round(),
              ),
              style: bodySmall,
            ),
          ],
          if (status == 'failed') ...[
            const SizedBox(height: AppSpacing.xs),
            Text(
              AppStrings.appUpdatesNativeStatusFailed,
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
            if (service.errorCode != null)
              Text(
                AppStrings.appUpdatesNativeErrorCode(service.errorCode!),
                style: bodySmall?.copyWith(
                  color: TurnaTheme.textHintColor(context),
                ),
              ),
          ],
          const SizedBox(height: AppSpacing.sm),
          Wrap(
            spacing: AppSpacing.sm,
            runSpacing: AppSpacing.sm,
            children: [
              if (isStoreMode)
                FilledButton(
                  key: const Key('app-updates-native-open-store'),
                  onPressed: () => unawaited(_openStore(context, service)),
                  child: Text(AppStrings.appUpdatesNativeOpenStore),
                )
              else if (isInstallable)
                FilledButton(
                  key: const Key('app-updates-native-install'),
                  onPressed: status == 'installing'
                      ? null
                      : () => unawaited(service.installNow()),
                  child: Text(AppStrings.appUpdatesNativeInstallNow),
                )
              else if (mode == 'apk')
                FilledButton(
                  key: const Key('app-updates-native-download'),
                  onPressed: status == 'downloading'
                      ? null
                      : () => unawaited(service.startDownload()),
                  child: Text(
                    status == 'failed'
                        ? AppStrings.appUpdatesNativeRetryDownload
                        : AppStrings.appUpdatesNativeDownload,
                  ),
                ),
            ],
          ),
          if (isInstallable || status == 'installing') ...[
            const SizedBox(height: AppSpacing.sm),
            Text(
              AppStrings.appUpdatesNativeInstallNote,
              style: bodySmall?.copyWith(
                color: TurnaTheme.textHintColor(context),
              ),
            ),
            const SizedBox(height: AppSpacing.xs),
            Text(
              AppStrings.appUpdatesPermissionNote,
              style: bodySmall?.copyWith(
                color: TurnaTheme.textHintColor(context),
              ),
            ),
          ],
        ],
      ),
    );
  }
}

class _InfoRow extends StatelessWidget {
  const _InfoRow({required this.label, required this.value});

  final String label;
  final String value;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 96,
            child: Text(
              label,
              style: Theme.of(context).textTheme.bodySmall,
            ),
          ),
          Expanded(
            child: Text(
              value,
              style: Theme.of(context).textTheme.bodyMedium,
            ),
          ),
        ],
      ),
    );
  }
}
