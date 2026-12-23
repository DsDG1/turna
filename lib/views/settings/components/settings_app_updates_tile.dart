import 'dart:async';

import 'package:auto_route/auto_route.dart';
import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';
import 'package:turna/views/settings/components/primitives/settings_section.dart';
import 'package:turna/views/widgets/turna_sheet.dart';

/// Advanced-settings entry for signed remote updates.
class SettingsAppUpdatesTile extends StatelessWidget {
  const SettingsAppUpdatesTile({super.key});

  @override
  Widget build(BuildContext context) {
    if (!getIt.isRegistered<UpdateController>()) {
      return const SizedBox.shrink();
    }
    return SettingsNavigationTile(
      iconId: TurnaIconId.download,
      title: AppStrings.settingsAdvancedAppUpdatesTitle,
      subtitle: AppStrings.settingsAdvancedAppUpdatesSubtitle,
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
          _InfoRow(
            label: AppStrings.appUpdatesChannelLabel,
            value: controller.channelId,
          ),
          _InfoRow(
            label: AppStrings.appUpdatesActiveVersionLabel,
            value: controller.activeRelease?.toString() ??
                AppStrings.appUpdatesBuiltinVersion,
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

  static String _formatTime(DateTime time) {
    final local = time.toLocal();
    String two(int value) => value.toString().padLeft(2, '0');
    return '${local.year}-${two(local.month)}-${two(local.day)} '
        '${two(local.hour)}:${two(local.minute)}';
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
