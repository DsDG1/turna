import 'dart:async';

import 'package:flutter/material.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/views/settings/components/controls/settings_controls.dart';
import 'package:turna/views/settings/components/primitives/settings_section.dart';
import 'package:turna/views/widgets/optional_provider.dart';
import 'package:turna/views/widgets/turna_controls.dart';

/// Appends remote-defined settings for one destination to an existing
/// Settings category page. Renders nothing when no visible definitions exist
/// or when the remote config store is unavailable.
class RemoteSettingsSection extends StatelessWidget {
  const RemoteSettingsSection({
    super.key,
    required this.destinationId,
    this.store,
  });

  final String destinationId;
  final RemoteConfigStore? store;

  @override
  Widget build(BuildContext context) {
    final resolved = store ?? readOptionalProvider<RemoteConfigStore>(context);
    if (resolved == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: resolved,
      builder: (context, _) => _RemoteSettingsContent(
        destinationId: destinationId,
        store: resolved,
      ),
    );
  }
}

class _RemoteSettingsContent extends StatelessWidget {
  const _RemoteSettingsContent({
    required this.destinationId,
    required this.store,
  });

  final String destinationId;
  final RemoteConfigStore store;

  @override
  Widget build(BuildContext context) {
    final settings = [
      for (final setting in store.visibleSettingsForDestination(destinationId))
        if (!store.isCompiledSetting(setting.id)) setting,
    ];
    if (settings.isEmpty) return const SizedBox.shrink();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        const SizedBox(height: 20),
        SettingsSectionTitle(
          iconId: TurnaIconId.spark,
          title: AppStrings.settingsRemoteSectionTitle,
        ),
        const SizedBox(height: 8),
        SettingsCard(
          children: [
            for (var index = 0; index < settings.length; index++) ...[
              if (index > 0) settingsTileDivider(context),
              _RemoteSettingRow(definition: settings[index], store: store),
            ],
          ],
        ),
        const SizedBox(height: 24),
      ],
    );
  }
}

class _RemoteSettingRow extends StatelessWidget {
  const _RemoteSettingRow({required this.definition, required this.store});

  final SettingDefinition definition;
  final RemoteConfigStore store;

  @override
  Widget build(BuildContext context) {
    final value = store.effectiveValue(definition.id);
    final editable = definition.isUserEditable;
    final Widget control = switch (definition.control) {
      SettingControl.toggle => _buildToggle(context, value, editable),
      SettingControl.choice => _buildChoice(context, value, editable),
      SettingControl.slider => _buildSlider(context, value, editable),
      SettingControl.stepper => _buildStepper(context, value, editable),
      SettingControl.info => _buildInfo(context, value),
    };
    final showOutOfRange = editable && store.isOutOfConstraints(definition.id);
    final showReset = editable && store.hasExplicitValue(definition.id);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        control,
        if (showOutOfRange)
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
            child: Text(
              AppStrings.settingsRemoteOutOfRangeNote,
              style: Theme.of(context).textTheme.bodySmall?.copyWith(
                    color: TurnaTheme.textHintColor(context),
                  ),
            ),
          ),
        if (showReset)
          Padding(
            padding: const EdgeInsets.fromLTRB(8, 0, 8, 4),
            child: Align(
              alignment: Alignment.centerRight,
              child: TextButton(
                onPressed: () => unawaited(_clearValue(store, definition.id)),
                child: Text(AppStrings.settingsRemoteReset),
              ),
            ),
          ),
      ],
    );
  }

  Widget _buildToggle(BuildContext context, Object? value, bool editable) {
    return SettingsSwitchTile(
      iconId: TurnaIconId.spark,
      title: definition.title,
      subtitle: definition.description,
      value: value is bool ? value : false,
      enabled: editable,
      onChanged: editable
          ? (next) => unawaited(_setValue(store, definition.id, next))
          : null,
    );
  }

  Widget _buildChoice(BuildContext context, Object? value, bool editable) {
    final choices = definition.choices;
    final current =
        value is String ? value : (choices.isNotEmpty ? choices.first : '');
    final items = <String>[...choices];
    if (current.isNotEmpty && !items.contains(current)) items.add(current);
    if (items.isEmpty) return _buildInfo(context, value);
    return _paddedFormRow(
      context,
      trailing: SettingsFormDropdown<String>(
        value: current,
        enabled: editable,
        items: [
          for (final choice in items)
            DropdownMenuItem<String>(
              value: choice,
              child: Text(choice),
            ),
        ],
        onChanged: editable
            ? (next) {
                if (next == null) return;
                unawaited(_setValue(store, definition.id, next));
              }
            : null,
      ),
    );
  }

  Widget _buildSlider(BuildContext context, Object? value, bool editable) {
    final range = _numericRange(definition);
    if (range == null) return _buildInfo(context, value);
    final current = (_currentNumeric(value) ?? range.$1).clamp(
      range.$1,
      range.$2,
    );
    return _RemoteSliderRow(
      definition: definition,
      store: store,
      min: range.$1,
      max: range.$2,
      initialValue: current.toDouble(),
      enabled: editable,
    );
  }

  Widget _buildStepper(BuildContext context, Object? value, bool editable) {
    final range = _numericRange(definition);
    if (range == null) return _buildInfo(context, value);
    final min = range.$1;
    final max = range.$2;
    final step = _stepFor(definition, min, max);
    final current = _currentNumeric(value) ?? min;
    final lower = _quantize(definition, current - step, min, max, step);
    final higher = _quantize(definition, current + step, min, max, step);
    return _paddedFormRow(
      context,
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          IconButton(
            visualDensity: VisualDensity.compact,
            icon: const Text('−', style: TextStyle(fontSize: 20)),
            onPressed: editable && lower.toDouble() < current
                ? () => unawaited(_setValue(store, definition.id, lower))
                : null,
          ),
          ConstrainedBox(
            constraints: const BoxConstraints(minWidth: 40),
            child: Text(
              _formatNumber(definition, current),
              textAlign: TextAlign.center,
              style: Theme.of(context)
                  .textTheme
                  .bodyMedium
                  ?.copyWith(fontWeight: FontWeight.w700),
            ),
          ),
          IconButton(
            visualDensity: VisualDensity.compact,
            icon: const Text('+', style: TextStyle(fontSize: 20)),
            onPressed: editable && higher.toDouble() > current
                ? () => unawaited(_setValue(store, definition.id, higher))
                : null,
          ),
        ],
      ),
    );
  }

  Widget _buildInfo(BuildContext context, Object? value) {
    final description = definition.description;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
      child: SettingsInfoRow(
        label: definition.title,
        value: description.isNotEmpty
            ? description
            : _displayValue(definition, value),
      ),
    );
  }

  Widget _paddedFormRow(BuildContext context, {required Widget trailing}) {
    final description = definition.description;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
      child: SettingsFormRow(
        label: definition.title,
        subtitle: description.isEmpty ? null : description,
        trailing: trailing,
      ),
    );
  }
}

class _RemoteSliderRow extends StatefulWidget {
  const _RemoteSliderRow({
    required this.definition,
    required this.store,
    required this.min,
    required this.max,
    required this.initialValue,
    required this.enabled,
  });

  final SettingDefinition definition;
  final RemoteConfigStore store;
  final double min;
  final double max;
  final double initialValue;
  final bool enabled;

  @override
  State<_RemoteSliderRow> createState() => _RemoteSliderRowState();
}

class _RemoteSliderRowState extends State<_RemoteSliderRow> {
  double? _dragValue;

  @override
  Widget build(BuildContext context) {
    final definition = widget.definition;
    final storedValue = widget.store.effectiveValue(definition.id);
    final base = (_currentNumeric(storedValue) ?? widget.initialValue)
        .clamp(widget.min, widget.max)
        .toDouble();
    final display =
        (_dragValue ?? base).clamp(widget.min, widget.max).toDouble();
    final step = _stepFor(definition, widget.min, widget.max);
    final range = widget.max - widget.min;
    int? divisions;
    if (range > 0 && step > 0) {
      final count = (range / step).round();
      if (count > 0 && count <= 1000) divisions = count;
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                definition.title,
                style: Theme.of(context)
                    .textTheme
                    .bodyMedium
                    ?.copyWith(fontWeight: FontWeight.w600),
              ),
              if (definition.description.isNotEmpty)
                Text(
                  definition.description,
                  style: Theme.of(context).textTheme.bodySmall?.copyWith(
                        color: TurnaTheme.textHintColor(context),
                      ),
                ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(8, 0, 12, 4),
          child: Row(
            children: [
              Expanded(
                child: TurnaSlider(
                  value: display,
                  min: widget.min,
                  max: widget.max,
                  divisions: divisions,
                  activeColor: TurnaTheme.brandTeal,
                  inactiveColor: TurnaTheme.dividerBg(context),
                  onChanged: widget.enabled
                      ? (next) => setState(() => _dragValue = next)
                      : null,
                  onChangeEnd: widget.enabled
                      ? (next) {
                          setState(() => _dragValue = null);
                          final committed = _quantize(
                            definition,
                            next,
                            widget.min,
                            widget.max,
                            step,
                          );
                          unawaited(
                            _setValue(widget.store, definition.id, committed),
                          );
                        }
                      : null,
                ),
              ),
              const SizedBox(width: 8),
              SizedBox(
                width: 44,
                child: Text(
                  _formatNumber(definition, display),
                  textAlign: TextAlign.end,
                  style: Theme.of(context)
                      .textTheme
                      .bodyMedium
                      ?.copyWith(fontWeight: FontWeight.w600),
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

(double, double)? _numericRange(SettingDefinition definition) {
  final min = definition.minValue;
  final max = definition.maxValue;
  if (min == null || max == null || min >= max) return null;
  return (min.toDouble(), max.toDouble());
}

double _stepFor(SettingDefinition definition, double min, double max) {
  final raw = definition.step;
  if (raw != null && raw > 0) return raw.toDouble();
  if (definition.type == SettingValueType.integer) return 1.0;
  return (max - min) / 100;
}

double? _currentNumeric(Object? value) =>
    value is num ? value.toDouble() : null;

num _quantize(
  SettingDefinition definition,
  double raw,
  double min,
  double max,
  double step,
) {
  final bounded = raw.clamp(min, max).toDouble();
  final stepValue = step <= 0 ? 1.0 : step;
  final steps = ((bounded - min) / stepValue).round();
  final quantized = (min + steps * stepValue).clamp(min, max).toDouble();
  if (definition.type == SettingValueType.integer) {
    return quantized.round();
  }
  return quantized;
}

String _formatNumber(SettingDefinition definition, double value) {
  if (definition.type == SettingValueType.integer) {
    return value.round().toString();
  }
  if (value == value.roundToDouble()) return value.toStringAsFixed(0);
  final text = value.toStringAsFixed(2);
  return text.replaceFirst(RegExp(r'0+$'), '').replaceFirst(RegExp(r'\.$'), '');
}

String _displayValue(SettingDefinition definition, Object? value) {
  if (value == null) return '';
  if (value is num) return _formatNumber(definition, value.toDouble());
  return value.toString();
}

Future<void> _setValue(RemoteConfigStore store, String id, Object value) async {
  try {
    await store.setUserValue(id, value);
  } on RemoteConfigException {
    // Current schema rejected the change; the previous value stays in place.
  }
}

Future<void> _clearValue(RemoteConfigStore store, String id) async {
  try {
    await store.clearUserValue(id);
  } on RemoteConfigException {
    // Nothing else to clear; the value stays explicit.
  }
}
