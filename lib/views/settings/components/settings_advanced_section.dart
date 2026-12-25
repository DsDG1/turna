// Flutter imports:
import 'package:flutter/material.dart';

// Package imports:
import 'package:auto_route/auto_route.dart';
import 'package:provider/provider.dart';

// Project imports:
import 'package:turna/application/ai/engine/ai_engine_config.dart';
import 'package:turna/application/ai/engine/ai_engine_config_holder.dart';
import 'package:turna/application/ai/engine/ai_usage_meter.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/core/ohos_target.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/views/settings/components/settings_app_updates_tile.dart';
import 'package:turna/views/settings/components/settings_common.dart';
import 'package:turna/views/settings/components/settings_sound_section.dart'
    show SettingsToggleTile;
import 'package:turna/views/widgets/optional_provider.dart';
import 'package:turna/views/widgets/turna_sheet.dart';
import 'package:turna/views/widgets/turna_snack_bar.dart';

/// "高级" category (Plan 2 §6): a stable cross-feature hub with four
/// first-level entries — AI 连接 / 存储与性能 / 系统健康与诊断 / 旧版与兼容性.
/// The former Anki deep-adaptation tunables moved into the second-level
/// [SettingsLegacyCompatibilityPage]. No internal engine/implementation
/// jargon on the hub itself.
class SettingsAdvancedSection extends StatelessWidget {
  const SettingsAdvancedSection({
    super.key,
    this.showLegacy = false,
    this.onOpenLegacy,
  });

  /// When true the section renders the second-level 旧版与兼容性 page instead
  /// of the hub list (used by the dedicated LegacyCompatibilityRoute).
  final bool showLegacy;

  /// Invoked when the hub's 旧版与兼容性 entry is tapped; the owning page
  /// pushes the dedicated `/settings/advanced/legacy` route.
  final VoidCallback? onOpenLegacy;

  @override
  Widget build(BuildContext context) {
    if (showLegacy) {
      return const _LegacyCompatibilityBody();
    }
    return _AdvancedHubBody(onOpenLegacy: onOpenLegacy);
  }
}

class _AdvancedHubBody extends StatelessWidget {
  const _AdvancedHubBody({this.onOpenLegacy});

  final VoidCallback? onOpenLegacy;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
          child: Text(
            AppStrings.settingsAdvancedIntroBanner,
            style: Theme.of(context).textTheme.bodySmall?.copyWith(
                  color: TurnaTheme.textHintColor(context),
                  height: 1.4,
                ),
          ),
        ),
        SettingsCard(
          children: [
            // 鸿蒙伴生版不随包 AI 模块（华为审核合规，ADR 0056）：
            // 「AI 连接」入口与其分隔线一并省略。
            if (!isDegraded(OhosDegradation.aiGeneration)) ...[
              SettingsNavigationTile(
                iconId: TurnaIconId.spark,
                title: AppStrings.settingsAdvancedAiConnectionTitle,
                subtitle: AppStrings.settingsAdvancedAiConnectionSubtitle,
                onTap: (ctx) => ctx.router.push(const AiApiConfigRoute()),
              ),
              settingsTileDivider(context),
            ],
            SettingsNavigationTile(
              iconId: TurnaIconId.storage,
              title: AppStrings.settingsAdvancedStorageTitle,
              subtitle: AppStrings.settingsAdvancedStorageSubtitle,
              onTap: (ctx) => ctx.router.push(StorageDiagnosticsRoute()),
            ),
            settingsTileDivider(context),
            SettingsNavigationTile(
              iconId: TurnaIconId.heartPulse,
              title: AppStrings.settingsAdvancedSystemHealthTitle,
              subtitle: AppStrings.settingsAdvancedSystemHealthSubtitle,
              onTap: (ctx) => ctx.router.push(const SystemHealthRoute()),
            ),
            settingsTileDivider(context),
            const SettingsAppUpdatesTile(),
            settingsTileDivider(context),
            SettingsNavigationTile(
              iconId: TurnaIconId.timer,
              title: AppStrings.settingsAdvancedLegacyTitle,
              subtitle: AppStrings.settingsAdvancedLegacySubtitle,
              onTap: (_) => onOpenLegacy?.call(),
            ),
          ],
        ),
        const SizedBox(height: 24),
      ],
    );
  }
}

/// Second-level 旧版与兼容性 page (Plan 2 §6.6): former advanced-section
/// Anki tunables, each annotated with 适用症状 / 副作用 / 默认值 / 重启需求,
/// plus a one-tap restore-defaults action that never deletes user data.
class _LegacyCompatibilityBody extends StatelessWidget {
  const _LegacyCompatibilityBody();

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        SettingsSectionTitle(
          iconId: TurnaIconId.play,
          title: AppStrings.settingsLegacySectionDisplayTitle,
        ),
        const SizedBox(height: 8),
        SettingsCard(
          children: [
            SettingsToggleTile(
              iconId: TurnaIconId.lock,
              title: AppStrings.settingsLegacyForceDisableJsTitle,
              subtitle: AppStrings.settingsLegacyForceDisableJsSubtitle,
              valueSelector: (p) => p.ankiForceDisableJs,
              onChanged: (p, v) => p.setAnkiForceDisableJs(v),
            ),
          ],
        ),
        const SizedBox(height: 20),
        // 「实验性能力」一节只有 AI 引擎调参卡；鸿蒙伴生版不随包 AI 模块
        // （ADR 0056），整节省略，不留空标题。
        if (!isDegraded(OhosDegradation.aiGeneration)) ...[
          SettingsSectionTitle(
            iconId: TurnaIconId.wrench,
            title: AppStrings.settingsExperimentalSection,
          ),
          const SizedBox(height: 8),
          const _AiEngineTunablesCard(),
          const SizedBox(height: 20),
        ],
        SettingsSectionTitle(
          iconId: TurnaIconId.restart,
          title: AppStrings.settingsLegacyResetDefaultsTitle,
        ),
        const SizedBox(height: 8),
        SettingsCard(
          children: [
            SettingsActionTile(
              iconId: TurnaIconId.restore,
              title: AppStrings.settingsLegacyResetDefaultsTitle,
              subtitle: AppStrings.settingsLegacyResetDefaultsSubtitle,
              onTap: (context) => _confirmResetDefaults(context),
            ),
          ],
        ),
        const SizedBox(height: 24),
      ],
    );
  }

  Future<void> _confirmResetDefaults(BuildContext context) async {
    final confirmed = await showTurnaConfirmDialog(
      context: context,
      title: AppStrings.settingsLegacyResetDefaultsTitle,
      message: AppStrings.settingsLegacyResetDefaultsSubtitle,
      confirmLabel: AppStrings.settingsLegacyResetDefaultsConfirm,
    );
    if (confirmed != true || !context.mounted) return;
    await context.read<SettingsProvider>().resetLegacyCompatibilityDefaults();
    if (context.mounted) {
      TurnaSnackBar.show(context, AppStrings.settingsLegacyResetDefaultsDone);
    }
  }
}

/// Strict-schema policy and the AI response-cache master toggle — engine-level
/// switches that used to clutter the AI connection page (Plan 2 §6.2: "strict
/// schema、缓存调试和统计不在普通 AI 连接页，放诊断或旧版页").
class _AiEngineTunablesCard extends StatefulWidget {
  const _AiEngineTunablesCard();

  @override
  State<_AiEngineTunablesCard> createState() => _AiEngineTunablesCardState();
}

class _AiEngineTunablesCardState extends State<_AiEngineTunablesCard> {
  AiEngineConfigHolder? _holder;

  /// `Listenable.merge` allocates, so it is built once per holder instead of on
  /// every rebuild (which would re-subscribe the builder each time).
  Listenable? _listenables;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final next = readOptionalProvider<AiEngineConfigHolder>(context);
    if (!identical(next, _holder)) {
      _holder = next;
      _listenables =
          next == null ? null : Listenable.merge([next, AiUsageMeter.instance]);
    }
  }

  @override
  Widget build(BuildContext context) {
    // The holder is app-scoped (injectable); tests that never set up DI skip
    // this card rather than crash the whole settings tree.
    final holder = _holder;
    final listenables = _listenables;
    if (holder == null || listenables == null) {
      return const SizedBox.shrink();
    }
    return ListenableBuilder(
      listenable: listenables,
      builder: (context, _) {
        final config = holder.config;
        final usage = AiUsageMeter.instance.snapshot();
        return SettingsCard(
          children: [
            SettingsTile(
              iconId: TurnaIconId.refresh,
              title: AppStrings.aiCacheEnabledTitle,
              subtitle: AppStrings.aiCacheEnabledSubtitle,
              trailing: settingsAdaptiveSwitch(
                value: config.cacheEnabled,
                onChanged: (v) =>
                    holder.updateConfig(config.copyWith(cacheEnabled: v)),
              ),
            ),
            settingsTileDivider(context),
            SettingsActionTile(
              iconId: TurnaIconId.verified,
              title: AppStrings.aiStrictSchemaTitle,
              subtitle: AppStrings.aiStrictSchemaSubtitle(
                config.strictSchema.name,
              ),
              onTap: (context) {
                final next = switch (config.strictSchema) {
                  StrictSchemaMode.auto => StrictSchemaMode.on,
                  StrictSchemaMode.on => StrictSchemaMode.off,
                  StrictSchemaMode.off => StrictSchemaMode.auto,
                };
                holder.updateConfig(config.copyWith(strictSchema: next));
              },
            ),
            settingsTileDivider(context),
            // Read-only: the engine has always parsed the endpoint's `usage`
            // block but nothing surfaced it, so a learner had no way to see how
            // much of their quota a session consumed.
            SettingsTile(
              iconId: TurnaIconId.speed,
              title: AppStrings.aiUsageTitle,
              subtitle: AppStrings.aiUsageSubtitle(
                requests: usage.requests,
                cacheHits: usage.cacheHits,
                promptTokens: usage.promptTokens,
                completionTokens: usage.completionTokens,
                usageReports: usage.usageReports,
              ),
            ),
          ],
        );
      },
    );
  }
}
