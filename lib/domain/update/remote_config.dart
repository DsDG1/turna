import 'dart:convert';

const String kRemoteConfigFormat = 'turna-config/1';
const String kRemoteConfigValuesFormat = 'turna-remote-config-values/1';
const int kMaxRemoteConfigBytes = 256 * 1024;
const int kMaxRemoteSettings = 200;
const int kMaxRemoteFlags = 200;
const int kMaxSettingChoices = 12;
const int kMaxSettingTitleChars = 120;
const int kMaxSettingDescriptionChars = 500;
const int kMaxVisibilityDepth = 3;
const int kMaxVisibilityNodes = 32;

/// Destinations mirror [SettingsDestination] names, keeping the domain layer
/// independent of Flutter/application imports.
const Set<String> kRemoteConfigDestinations = {
  'account',
  'learning',
  'appearanceAndSound',
  'accessibility',
  'dataAndBackup',
  'advanced',
  'about',
};

class RemoteConfigException implements Exception {
  const RemoteConfigException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'RemoteConfigException: $message'
      : 'RemoteConfigException: $message ($cause)';
}

enum SettingValueType { boolean, choice, integer, decimal }

enum SettingScope { user, readOnly }

enum SettingControl { toggle, choice, slider, stepper, info }

sealed class RemoteConfigCondition {
  const RemoteConfigCondition();

  bool evaluate({
    required Map<String, Object?> flags,
    required Object? Function(String id) valueFor,
  });

  static RemoteConfigCondition? parse(Object? raw, {int depth = 0}) {
    final budget = _NodeBudget();
    return _parseCondition(raw, depth: depth, budget: budget);
  }
}

class _NodeBudget {
  int remaining = kMaxVisibilityNodes;
}

RemoteConfigCondition _parseCondition(
  Object? raw, {
  required int depth,
  required _NodeBudget budget,
}) {
  if (depth > kMaxVisibilityDepth) {
    throw const RemoteConfigException('可见性条件嵌套过深');
  }
  if (budget.remaining-- <= 0) {
    throw const RemoteConfigException('可见性条件过于复杂');
  }
  if (raw is! Map<String, dynamic>) {
    throw const RemoteConfigException('可见性条件必须是对象');
  }
  final keys = raw.keys.toSet();
  if (keys.length == 1 && raw.containsKey('not')) {
    return _NotCondition(
      _parseCondition(raw['not'], depth: depth + 1, budget: budget),
    );
  }
  if (keys.length == 1 && raw.containsKey('all')) {
    return _GroupCondition.parse(
      raw['all'],
      matchAll: true,
      depth: depth,
      budget: budget,
    );
  }
  if (keys.length == 1 && raw.containsKey('any')) {
    return _GroupCondition.parse(
      raw['any'],
      matchAll: false,
      depth: depth,
      budget: budget,
    );
  }
  if (raw.containsKey('flag')) {
    final flag = raw['flag'];
    if (flag is! String ||
        !RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$').hasMatch(flag)) {
      throw const RemoteConfigException('可见性 flag 无效');
    }
    if (raw.containsKey('equals')) {
      return _FlagCondition(flag, raw['equals']);
    }
    if (keys.length != 1) {
      throw const RemoteConfigException('可见性 flag 条件包含未知字段');
    }
    return _FlagCondition(flag, true);
  }
  if (raw.containsKey('setting')) {
    final setting = raw['setting'];
    if (setting is! String ||
        !RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$').hasMatch(setting) ||
        !raw.containsKey('equals') ||
        keys.length != 2) {
      throw const RemoteConfigException('可见性 setting 条件无效');
    }
    return _SettingCondition(setting, raw['equals']);
  }
  throw const RemoteConfigException('不支持的可见性条件');
}

class _NotCondition extends RemoteConfigCondition {
  const _NotCondition(this.inner);

  final RemoteConfigCondition inner;

  @override
  bool evaluate({
    required Map<String, Object?> flags,
    required Object? Function(String id) valueFor,
  }) =>
      !inner.evaluate(flags: flags, valueFor: valueFor);
}

class _GroupCondition extends RemoteConfigCondition {
  const _GroupCondition(this.children, {required this.matchAll});

  final List<RemoteConfigCondition> children;
  final bool matchAll;

  static _GroupCondition parse(
    Object? rawItems, {
    required bool matchAll,
    required int depth,
    required _NodeBudget budget,
  }) {
    if (rawItems is! List || rawItems.isEmpty || rawItems.length > 16) {
      throw const RemoteConfigException('可见性条件分组无效');
    }
    return _GroupCondition(
      List<RemoteConfigCondition>.unmodifiable([
        for (final item in rawItems)
          _parseCondition(item, depth: depth + 1, budget: budget),
      ]),
      matchAll: matchAll,
    );
  }

  @override
  bool evaluate({
    required Map<String, Object?> flags,
    required Object? Function(String id) valueFor,
  }) {
    if (matchAll) {
      return children.every(
        (child) => child.evaluate(flags: flags, valueFor: valueFor),
      );
    }
    return children.any(
      (child) => child.evaluate(flags: flags, valueFor: valueFor),
    );
  }
}

class _FlagCondition extends RemoteConfigCondition {
  const _FlagCondition(this.flag, this.expected);

  final String flag;
  final Object? expected;

  @override
  bool evaluate({
    required Map<String, Object?> flags,
    required Object? Function(String id) valueFor,
  }) =>
      flags[flag] == expected;
}

class _SettingCondition extends RemoteConfigCondition {
  const _SettingCondition(this.settingId, this.expected);

  final String settingId;
  final Object? expected;

  @override
  bool evaluate({
    required Map<String, Object?> flags,
    required Object? Function(String id) valueFor,
  }) =>
      valueFor(settingId) == expected;
}

class SettingDefinition {
  const SettingDefinition({
    required this.id,
    required this.schemaVersion,
    required this.type,
    required this.defaultValue,
    required this.choices,
    required this.minValue,
    required this.maxValue,
    required this.step,
    required this.scope,
    required this.control,
    required this.title,
    required this.description,
    required this.destination,
    required this.order,
    required this.visibility,
  });

  final String id;
  final int schemaVersion;
  final SettingValueType type;
  final Object defaultValue;
  final List<String> choices;
  final num? minValue;
  final num? maxValue;
  final num? step;
  final SettingScope scope;
  final SettingControl control;
  final String title;
  final String description;
  final String destination;
  final int order;
  final RemoteConfigCondition? visibility;

  bool get isUserEditable =>
      scope == SettingScope.user && control != SettingControl.info;

  bool matchesType(Object? value) {
    switch (type) {
      case SettingValueType.boolean:
        return value is bool;
      case SettingValueType.choice:
        return value is String;
      case SettingValueType.integer:
        return value is int;
      case SettingValueType.decimal:
        return value is num;
    }
  }

  bool acceptsValue(Object? value) {
    switch (type) {
      case SettingValueType.boolean:
        return value is bool;
      case SettingValueType.choice:
        return value is String && choices.contains(value);
      case SettingValueType.integer:
        if (value is! int) return false;
        if (minValue != null && value < minValue!) return false;
        if (maxValue != null && value > maxValue!) return false;
        return true;
      case SettingValueType.decimal:
        if (value is! num) return false;
        if (minValue != null && value < minValue!) return false;
        if (maxValue != null && value > maxValue!) return false;
        return true;
    }
  }

  Object normalizeValue(Object value) {
    if (type == SettingValueType.decimal) {
      return (value as num).toDouble();
    }
    return value;
  }
}

class RemoteConfigSnapshot {
  const RemoteConfigSnapshot({
    this.settings = const [],
    this.flags = const {},
    this.rejectedDefinitions = 0,
  });

  static const RemoteConfigSnapshot empty = RemoteConfigSnapshot();

  final List<SettingDefinition> settings;
  final Map<String, Object?> flags;
  final int rejectedDefinitions;

  SettingDefinition? definition(String id) {
    for (final setting in settings) {
      if (setting.id == id) return setting;
    }
    return null;
  }

  Object? flag(String id) => flags[id];

  bool flagBool(String id, {bool fallback = false}) {
    final value = flags[id];
    return value is bool ? value : fallback;
  }

  int? flagInt(String id) {
    final value = flags[id];
    return value is int ? value : null;
  }

  double? flagDouble(String id) {
    final value = flags[id];
    return value is num ? value.toDouble() : null;
  }

  String? flagString(String id) {
    final value = flags[id];
    return value is String ? value : null;
  }

  List<SettingDefinition> settingsForDestination(String destination) {
    final result = [
      for (final setting in settings)
        if (setting.destination == destination) setting,
    ];
    result.sort((a, b) {
      final byOrder = a.order.compareTo(b.order);
      return byOrder != 0 ? byOrder : a.id.compareTo(b.id);
    });
    return result;
  }

  RemoteConfigSnapshot merge(RemoteConfigSnapshot other) {
    final byId = <String, SettingDefinition>{
      for (final setting in settings) setting.id: setting,
    };
    var rejected = rejectedDefinitions + other.rejectedDefinitions;
    for (final setting in other.settings) {
      if (byId.containsKey(setting.id)) {
        rejected++;
        continue;
      }
      byId[setting.id] = setting;
    }
    return RemoteConfigSnapshot(
      settings: List<SettingDefinition>.unmodifiable(byId.values),
      flags: Map<String, Object?>.unmodifiable({
        ...flags,
        ...other.flags,
      }),
      rejectedDefinitions: rejected,
    );
  }
}

RemoteConfigSnapshot parseRemoteConfigBytes(List<int> bytes) {
  if (bytes.isEmpty || bytes.length > kMaxRemoteConfigBytes) {
    throw const RemoteConfigException('远端配置大小超出限制');
  }
  final String raw;
  try {
    raw = utf8.decode(bytes);
  } on FormatException catch (error) {
    throw RemoteConfigException('远端配置不是有效 UTF-8', cause: error);
  }
  return parseRemoteConfigJson(raw);
}

RemoteConfigSnapshot parseRemoteConfigJson(String raw) {
  final Object? decoded;
  try {
    decoded = jsonDecode(raw);
  } on FormatException catch (error) {
    throw RemoteConfigException('远端配置不是有效 JSON', cause: error);
  }
  if (decoded is! Map<String, dynamic>) {
    throw const RemoteConfigException('远端配置必须是 JSON 对象');
  }
  if (decoded['format'] != kRemoteConfigFormat) {
    throw const RemoteConfigException('不支持的远端配置格式');
  }
  final settingsRaw = decoded['settings'];
  final flagsRaw = decoded['flags'];
  if (settingsRaw != null &&
      (settingsRaw is! List || settingsRaw.length > kMaxRemoteSettings)) {
    throw const RemoteConfigException('远端配置 settings 数量无效');
  }
  if (flagsRaw != null &&
      (flagsRaw is! Map || flagsRaw.length > kMaxRemoteFlags)) {
    throw const RemoteConfigException('远端配置 flags 数量无效');
  }
  final settings = <SettingDefinition>[];
  final seenIds = <String>{};
  var rejected = 0;
  if (settingsRaw is List) {
    for (final entry in settingsRaw) {
      try {
        final definition = _parseSetting(entry);
        if (!seenIds.add(definition.id)) {
          rejected++;
          continue;
        }
        settings.add(definition);
      } on RemoteConfigException {
        rejected++;
      }
    }
  }
  final flags = <String, Object?>{};
  if (flagsRaw is Map) {
    for (final entry in flagsRaw.entries) {
      final key = entry.key;
      final value = entry.value;
      if (key is! String ||
          !RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$').hasMatch(key)) {
        throw const RemoteConfigException('远端配置 flag 名称无效');
      }
      if (value is! bool && value is! num && value is! String) {
        throw RemoteConfigException('远端配置 flag 值无效: $key');
      }
      flags[key] = value;
    }
  }
  return RemoteConfigSnapshot(
    settings: List<SettingDefinition>.unmodifiable(settings),
    flags: Map<String, Object?>.unmodifiable(flags),
    rejectedDefinitions: rejected,
  );
}

SettingDefinition _parseSetting(Object? raw) {
  if (raw is! Map<String, dynamic>) {
    throw const RemoteConfigException('设置定义必须是对象');
  }
  final id = raw['id'];
  if (id is! String ||
      !RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$').hasMatch(id)) {
    throw const RemoteConfigException('设置 id 无效');
  }
  final schemaVersionRaw = raw['schemaVersion'];
  final schemaVersion = schemaVersionRaw is int && schemaVersionRaw >= 0
      ? schemaVersionRaw
      : (schemaVersionRaw == null
          ? 1
          : throw const RemoteConfigException('设置 schemaVersion 无效'));
  final typeRaw = raw['type'];
  final type = switch (typeRaw) {
    'bool' => SettingValueType.boolean,
    'choice' => SettingValueType.choice,
    'int' => SettingValueType.integer,
    'double' => SettingValueType.decimal,
    _ => throw const RemoteConfigException('设置 type 无效'),
  };
  final controlRaw = raw['control'];
  final control = switch (controlRaw) {
    'switch' => SettingControl.toggle,
    'choice' => SettingControl.choice,
    'slider' => SettingControl.slider,
    'stepper' => SettingControl.stepper,
    'info' => SettingControl.info,
    _ => throw const RemoteConfigException('设置 control 无效'),
  };
  if (control == SettingControl.toggle && type != SettingValueType.boolean) {
    throw const RemoteConfigException('switch 控件必须使用 bool 类型');
  }
  if (control == SettingControl.choice && type != SettingValueType.choice) {
    throw const RemoteConfigException('choice 控件必须使用 choice 类型');
  }
  if ((control == SettingControl.slider || control == SettingControl.stepper) &&
      type != SettingValueType.integer &&
      type != SettingValueType.decimal) {
    throw const RemoteConfigException('slider/stepper 控件必须使用数值类型');
  }
  final constraintsRaw = raw['constraints'];
  final constraints = constraintsRaw is Map<String, dynamic>
      ? constraintsRaw
      : const <String, dynamic>{};
  if (constraintsRaw != null && constraintsRaw is! Map<String, dynamic>) {
    throw const RemoteConfigException('设置 constraints 无效');
  }
  final choicesRaw = constraints['choices'];
  final choices = <String>[];
  if (type == SettingValueType.choice) {
    if (choicesRaw is! List ||
        choicesRaw.isEmpty ||
        choicesRaw.length > kMaxSettingChoices) {
      throw const RemoteConfigException('choice 设置缺少有效选项');
    }
    for (final item in choicesRaw) {
      if (item is! String || item.isEmpty || item.length > 64) {
        throw const RemoteConfigException('choice 选项无效');
      }
      if (choices.contains(item)) {
        throw const RemoteConfigException('choice 选项重复');
      }
      choices.add(item);
    }
  }
  final minValue = constraints['min'];
  final maxValue = constraints['max'];
  final step = constraints['step'];
  if (minValue != null && minValue is! num) {
    throw const RemoteConfigException('设置 min 无效');
  }
  if (maxValue != null && maxValue is! num) {
    throw const RemoteConfigException('设置 max 无效');
  }
  if (step != null && (step is! num || step <= 0)) {
    throw const RemoteConfigException('设置 step 无效');
  }
  if ((control == SettingControl.slider || control == SettingControl.stepper) &&
      (minValue is! num || maxValue is! num || minValue >= maxValue)) {
    throw const RemoteConfigException('数值控件缺少有效范围');
  }
  final defaultRaw = raw['default'];
  if (defaultRaw == null) {
    throw const RemoteConfigException('设置缺少默认值');
  }
  final scopeRaw = raw['scope'];
  var scope = switch (scopeRaw) {
    'user' || null => SettingScope.user,
    'readOnly' => SettingScope.readOnly,
    _ => throw const RemoteConfigException('设置 scope 无效'),
  };
  if (control == SettingControl.info) scope = SettingScope.readOnly;
  final copyRaw = raw['copy'];
  if (copyRaw is! Map<String, dynamic>) {
    throw const RemoteConfigException('设置缺少文案');
  }
  final title = copyRaw['title'];
  final description = copyRaw['description'];
  if (title is! String ||
      title.trim().isEmpty ||
      title.length > kMaxSettingTitleChars) {
    throw const RemoteConfigException('设置标题无效');
  }
  if (description != null &&
      (description is! String ||
          description.length > kMaxSettingDescriptionChars)) {
    throw const RemoteConfigException('设置说明无效');
  }
  final destination = raw['destination'];
  if (destination is! String ||
      !kRemoteConfigDestinations.contains(destination)) {
    throw const RemoteConfigException('设置 destination 无效');
  }
  final orderRaw = raw['order'];
  final order = orderRaw is int && orderRaw >= 0 && orderRaw <= 100000
      ? orderRaw
      : (orderRaw == null
          ? 100
          : throw const RemoteConfigException('设置 order 无效'));
  final visibilityRaw = raw['visibility'];
  final visibility =
      visibilityRaw == null ? null : RemoteConfigCondition.parse(visibilityRaw);
  final Object defaultValue = defaultRaw as Object;
  final definition = SettingDefinition(
    id: id,
    schemaVersion: schemaVersion,
    type: type,
    defaultValue: defaultValue,
    choices: List<String>.unmodifiable(choices),
    minValue: minValue as num?,
    maxValue: maxValue as num?,
    step: step as num?,
    scope: scope,
    control: control,
    title: title,
    description: description is String ? description : '',
    destination: destination,
    order: order,
    visibility: visibility,
  );
  if (!definition.acceptsValue(defaultValue)) {
    throw const RemoteConfigException('设置默认值不符合类型或约束');
  }
  return definition;
}
