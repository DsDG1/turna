import 'dart:convert';

import 'package:turna/domain/update/capabilities.dart';

const String kFeatureBundleFormat = 'turna-feature-bundle/1';
const int kMaxFeatureBundleBytes = 512 * 1024;
const int kMaxFeaturePages = 20;
const int kMaxFeatureBlocksPerPage = 60;
const int kMaxFeatureBlocksTotal = 200;
const int kMaxFeatureEntries = 30;
const int kMaxFeatureRequires = 32;
const int kMaxFeatureTitleChars = 120;
const int kMaxFeatureSubtitleChars = 240;
const int kMaxFeatureTextChars = 4000;
const int kMaxFeatureListItems = 30;
const int kMaxFeatureListItemChars = 300;
const int kMaxFeatureSelfCheckOptions = 6;
const int kMaxFeatureUrlChars = 2048;

const Set<String> kFeatureSettingsDestinations = {
  'account',
  'learning',
  'appearanceAndSound',
  'accessibility',
  'dataAndBackup',
  'advanced',
  'about',
};

class FeatureBundleException implements Exception {
  const FeatureBundleException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'FeatureBundleException: $message'
      : 'FeatureBundleException: $message ($cause)';
}

enum FeatureSurface {
  settings('settings'),
  play('play'),
  home('home'),
  homeInline('home_inline'),
  playInline('play_inline');

  const FeatureSurface(this.id);
  final String id;

  String? get requiredCapability {
    switch (this) {
      case FeatureSurface.homeInline:
        return 'surface:homeInline@1';
      case FeatureSurface.playInline:
        return 'surface:playInline@1';
      case FeatureSurface.settings:
      case FeatureSurface.play:
      case FeatureSurface.home:
        return null;
    }
  }

  static FeatureSurface? tryParse(Object? raw) {
    if (raw is! String) return null;
    for (final value in values) {
      if (value.id == raw) return value;
    }
    return null;
  }
}

enum FeatureCompiledRoute {
  settings('settings'),
  dictionary('dictionary'),
  dailyChallenge('dailyChallenge');

  const FeatureCompiledRoute(this.id);
  final String id;

  static FeatureCompiledRoute? tryParse(Object? raw) {
    if (raw is! String) return null;
    for (final value in values) {
      if (value.id == raw) return value;
    }
    return null;
  }
}

enum FeaturePracticeMode {
  srs('srs'),
  grammar('grammar'),
  weakWords('weakWords'),
  dailyChallenge('dailyChallenge');

  const FeaturePracticeMode(this.id);
  final String id;

  static FeaturePracticeMode? tryParse(Object? raw) {
    if (raw is! String) return null;
    for (final value in values) {
      if (value.id == raw) return value;
    }
    return null;
  }
}

sealed class FeatureAction {
  const FeatureAction();
}

class FeatureOpenPageAction extends FeatureAction {
  const FeatureOpenPageAction(this.pageId);

  final String pageId;
}

class FeatureOpenRouteAction extends FeatureAction {
  const FeatureOpenRouteAction({
    required this.route,
    this.settingsDestination,
  });

  final FeatureCompiledRoute route;
  final String? settingsDestination;
}

class FeatureOpenUrlAction extends FeatureAction {
  const FeatureOpenUrlAction(this.url);

  final String url;
}

class FeatureSetSettingAction extends FeatureAction {
  const FeatureSetSettingAction({
    required this.settingId,
    required this.value,
  });

  final String settingId;
  final Object value;
}

class FeatureStartPracticeAction extends FeatureAction {
  const FeatureStartPracticeAction(this.mode);

  final FeaturePracticeMode mode;
}

sealed class FeatureBlock {
  const FeatureBlock({this.id});

  final String? id;
}

class FeatureMarkdownBlock extends FeatureBlock {
  const FeatureMarkdownBlock({super.id, required this.text});

  final String text;
}

class FeatureCardBlock extends FeatureBlock {
  const FeatureCardBlock({super.id, this.title, required this.body});

  final String? title;
  final String body;
}

class FeatureImageBlock extends FeatureBlock {
  const FeatureImageBlock({super.id, required this.src, this.caption});

  final String src;
  final String? caption;
}

class FeatureListBlock extends FeatureBlock {
  const FeatureListBlock({
    super.id,
    required this.items,
    this.ordered = false,
  });

  final List<String> items;
  final bool ordered;
}

class FeatureLinkBlock extends FeatureBlock {
  const FeatureLinkBlock({
    super.id,
    required this.label,
    required this.action,
    this.subtitle,
  });

  final String label;
  final String? subtitle;
  final FeatureAction action;
}

class FeatureDividerBlock extends FeatureBlock {
  const FeatureDividerBlock({super.id});
}

class FeatureSelfCheckBlock extends FeatureBlock {
  const FeatureSelfCheckBlock({
    super.id,
    required this.question,
    required this.options,
    required this.answerIndex,
    this.explanation,
  });

  final String question;
  final List<String> options;
  final int answerIndex;
  final String? explanation;
}

/// Placeholder for an unknown or malformed block; rendering stays isolated.
class FeatureUnknownBlock extends FeatureBlock {
  const FeatureUnknownBlock(
      {super.id, required this.kind, required this.reason});

  final String kind;
  final String reason;
}

class FeaturePage {
  const FeaturePage({
    required this.id,
    required this.title,
    required this.blocks,
  });

  final String id;
  final String title;
  final List<FeatureBlock> blocks;
}

class FeatureEntry {
  const FeatureEntry({
    required this.id,
    required this.surface,
    required this.title,
    required this.subtitle,
    required this.icon,
    required this.pageId,
    required this.requires,
  });

  final String id;
  final FeatureSurface surface;
  final String title;
  final String? subtitle;
  final String? icon;
  final String pageId;
  final List<String> requires;
}

class FeatureBundle {
  const FeatureBundle({
    required this.runtimeSchema,
    required this.requires,
    required this.pages,
    required this.entries,
  });

  final int runtimeSchema;
  final List<String> requires;
  final List<FeaturePage> pages;
  final List<FeatureEntry> entries;

  Set<String> get allRequirements {
    final result = <String>{
      ...requires,
      for (final entry in entries) ...entry.requires,
    };
    for (final entry in entries) {
      final surfaceCapability = entry.surface.requiredCapability;
      if (surfaceCapability != null) result.add(surfaceCapability);
    }
    return Set<String>.unmodifiable(result);
  }

  bool isSupportedBy(UpdateCapabilities capabilities) {
    if (runtimeSchema > capabilities.runtimeSchema) return false;
    return allRequirements.every(capabilities.capabilities.contains);
  }

  FeaturePage? page(String id) {
    for (final page in pages) {
      if (page.id == id) return page;
    }
    return null;
  }

  List<FeatureEntry> entriesFor(FeatureSurface surface) => [
        for (final entry in entries)
          if (entry.surface == surface) entry,
      ];
}

final RegExp _idPattern = RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$');
final RegExp _capabilityPattern = RegExp(
    r'^(?:block|action|feature|surface):[A-Za-z0-9][A-Za-z0-9._-]{0,47}@[0-9]+$');
final RegExp _settingIdPattern = RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$');
final RegExp _sha256Pattern = RegExp(r'^[a-f0-9]{64}$');
const Set<String> _imageExtensions = {
  '.jpg',
  '.jpeg',
  '.png',
  '.webp',
  '.gif',
  '.svg',
};

String _requireId(Object? raw, String field) {
  if (raw is! String || !_idPattern.hasMatch(raw)) {
    throw FeatureBundleException('$field 无效');
  }
  return raw;
}

String _requireTitle(Object? raw, String field) {
  if (raw is! String ||
      raw.trim().isEmpty ||
      raw.length > kMaxFeatureTitleChars) {
    throw FeatureBundleException('$field 无效');
  }
  return raw;
}

String _requireText(Object? raw, int maxChars, String field) {
  if (raw is! String || raw.trim().isEmpty || raw.length > maxChars) {
    throw FeatureBundleException('区块 $field 无效');
  }
  return raw;
}

List<String> _parseRequires(Object? raw) {
  if (raw == null) return const [];
  if (raw is! List || raw.length > kMaxFeatureRequires) {
    throw const FeatureBundleException('requires 列表无效');
  }
  final result = <String>[];
  for (final item in raw) {
    if (item is! String || !_capabilityPattern.hasMatch(item)) {
      throw const FeatureBundleException('requires 项无效');
    }
    if (result.contains(item)) {
      throw const FeatureBundleException('requires 项重复');
    }
    result.add(item);
  }
  return List<String>.unmodifiable(result);
}

bool _isSafeRelative(String value) {
  if (value.isEmpty || value.contains('\\') || value.startsWith('/')) {
    return false;
  }
  return !value
      .split('/')
      .any((part) => part.isEmpty || part == '.' || part == '..');
}

bool _isAllowedImageSource(String src) {
  if (src.isEmpty || src.length > 512) return false;
  if (src.startsWith('assets/')) return _isSafeRelative(src);
  if (src.startsWith('turna-media://')) {
    final name = src.substring('turna-media://'.length);
    final dot = name.lastIndexOf('.');
    if (dot != 64) return false;
    return _sha256Pattern.hasMatch(name.substring(0, dot)) &&
        _imageExtensions.contains(name.substring(dot).toLowerCase());
  }
  if (src.startsWith('turnapack://')) {
    return _isSafeRelative(src.substring('turnapack://'.length));
  }
  return false;
}

bool _isAllowedHttpsUrl(String raw) {
  if (raw.isEmpty || raw.length > kMaxFeatureUrlChars) return false;
  if (raw.codeUnits.any((unit) => unit < 32)) return false;
  final uri = Uri.tryParse(raw);
  return uri != null &&
      uri.scheme == 'https' &&
      uri.host.isNotEmpty &&
      uri.userInfo.isEmpty;
}

FeatureAction? _parseAction(Object? raw) {
  if (raw is! Map<String, dynamic>) return null;
  switch (raw['type']) {
    case 'openPage':
      final pageId = raw['pageId'];
      if (pageId is String && _idPattern.hasMatch(pageId)) {
        return FeatureOpenPageAction(pageId);
      }
      return null;
    case 'openRoute':
      final route = FeatureCompiledRoute.tryParse(raw['route']);
      if (route == null) return null;
      if (route == FeatureCompiledRoute.settings) {
        final destination = raw['destination'];
        if (destination == null) {
          return const FeatureOpenRouteAction(
            route: FeatureCompiledRoute.settings,
          );
        }
        if (destination is! String ||
            !kFeatureSettingsDestinations.contains(destination)) {
          return null;
        }
        return FeatureOpenRouteAction(
          route: route,
          settingsDestination: destination,
        );
      }
      if (raw.containsKey('destination')) return null;
      return FeatureOpenRouteAction(route: route);
    case 'openUrl':
      final url = raw['url'];
      if (url is String && _isAllowedHttpsUrl(url)) {
        return FeatureOpenUrlAction(url);
      }
      return null;
    case 'setSetting':
      final settingId = raw['settingId'];
      final value = raw['value'];
      if (settingId is! String || !_settingIdPattern.hasMatch(settingId)) {
        return null;
      }
      if (value is bool) {
        return FeatureSetSettingAction(settingId: settingId, value: value);
      }
      if (value is num) {
        if (!value.isFinite) return null;
        return FeatureSetSettingAction(settingId: settingId, value: value);
      }
      if (value is String) {
        return FeatureSetSettingAction(settingId: settingId, value: value);
      }
      return null;
    case 'startPractice':
      final mode = FeaturePracticeMode.tryParse(raw['mode']);
      if (mode == null) return null;
      return FeatureStartPracticeAction(mode);
    default:
      return null;
  }
}

FeatureBlock _parseBlock(Object? raw) {
  if (raw is! Map<String, dynamic>) {
    return const FeatureUnknownBlock(kind: 'unknown', reason: '区块格式无效');
  }
  final rawKind = raw['type'];
  final kind = rawKind is String && rawKind.isNotEmpty && rawKind.length <= 64
      ? rawKind
      : 'unknown';
  final rawId = raw['id'];
  if (rawId != null && (rawId is! String || !_idPattern.hasMatch(rawId))) {
    return FeatureUnknownBlock(kind: kind, reason: '区块 id 无效');
  }
  final id = rawId is String ? rawId : null;
  try {
    switch (raw['type']) {
      case 'markdown':
        final text = _requireText(
          raw['text'],
          kMaxFeatureTextChars,
          'text',
        );
        return FeatureMarkdownBlock(id: id, text: text);
      case 'card':
        final titleRaw = raw['title'];
        if (titleRaw != null &&
            (titleRaw is! String ||
                titleRaw.trim().isEmpty ||
                titleRaw.length > kMaxFeatureTitleChars)) {
          throw const FeatureBundleException('card 标题无效');
        }
        final body = _requireText(raw['body'], kMaxFeatureTextChars, 'body');
        return FeatureCardBlock(
          id: id,
          title: titleRaw is String ? titleRaw : null,
          body: body,
        );
      case 'image':
        final src = raw['src'];
        if (src is! String || !_isAllowedImageSource(src)) {
          throw const FeatureBundleException('image 来源无效');
        }
        final captionRaw = raw['caption'];
        if (captionRaw != null &&
            (captionRaw is! String ||
                captionRaw.length > kMaxFeatureSubtitleChars)) {
          throw const FeatureBundleException('image 说明无效');
        }
        return FeatureImageBlock(
          id: id,
          src: src,
          caption: captionRaw is String ? captionRaw : null,
        );
      case 'list':
        final itemsRaw = raw['items'];
        if (itemsRaw is! List ||
            itemsRaw.isEmpty ||
            itemsRaw.length > kMaxFeatureListItems) {
          throw const FeatureBundleException('list 条目数量无效');
        }
        final items = <String>[];
        for (final item in itemsRaw) {
          if (item is! String ||
              item.trim().isEmpty ||
              item.length > kMaxFeatureListItemChars) {
            throw const FeatureBundleException('list 条目无效');
          }
          items.add(item);
        }
        final orderedRaw = raw['ordered'];
        if (orderedRaw != null && orderedRaw is! bool) {
          throw const FeatureBundleException('list ordered 无效');
        }
        return FeatureListBlock(
          id: id,
          items: List<String>.unmodifiable(items),
          ordered: orderedRaw is bool ? orderedRaw : false,
        );
      case 'link':
        final label = raw['label'];
        if (label is! String ||
            label.trim().isEmpty ||
            label.length > kMaxFeatureTitleChars) {
          throw const FeatureBundleException('link 标签无效');
        }
        final subtitleRaw = raw['subtitle'];
        if (subtitleRaw != null &&
            (subtitleRaw is! String ||
                subtitleRaw.length > kMaxFeatureSubtitleChars)) {
          throw const FeatureBundleException('link 说明无效');
        }
        final action = _parseAction(raw['action']);
        if (action == null) {
          throw const FeatureBundleException('link 动作无效');
        }
        return FeatureLinkBlock(
          id: id,
          label: label,
          subtitle: subtitleRaw is String ? subtitleRaw : null,
          action: action,
        );
      case 'divider':
        return FeatureDividerBlock(id: id);
      case 'selfCheck':
        final question = _requireText(
          raw['question'],
          kMaxFeatureTextChars,
          'question',
        );
        final optionsRaw = raw['options'];
        if (optionsRaw is! List ||
            optionsRaw.length < 2 ||
            optionsRaw.length > kMaxFeatureSelfCheckOptions) {
          throw const FeatureBundleException('selfCheck 选项数量无效');
        }
        final options = <String>[];
        for (final option in optionsRaw) {
          if (option is! String ||
              option.trim().isEmpty ||
              option.length > kMaxFeatureListItemChars) {
            throw const FeatureBundleException('selfCheck 选项无效');
          }
          options.add(option);
        }
        final answerIndex = raw['answerIndex'];
        if (answerIndex is! int ||
            answerIndex < 0 ||
            answerIndex >= options.length) {
          throw const FeatureBundleException('selfCheck 答案索引无效');
        }
        final explanationRaw = raw['explanation'];
        if (explanationRaw != null &&
            (explanationRaw is! String ||
                explanationRaw.length > kMaxFeatureTextChars)) {
          throw const FeatureBundleException('selfCheck 说明无效');
        }
        return FeatureSelfCheckBlock(
          id: id,
          question: question,
          options: List<String>.unmodifiable(options),
          answerIndex: answerIndex,
          explanation: explanationRaw is String ? explanationRaw : null,
        );
    }
  } on FeatureBundleException catch (error) {
    return FeatureUnknownBlock(id: id, kind: kind, reason: error.message);
  }
  return FeatureUnknownBlock(id: id, kind: kind, reason: '不支持的区块类型');
}

FeatureBundle parseFeatureBundleBytes(List<int> bytes) {
  if (bytes.isEmpty || bytes.length > kMaxFeatureBundleBytes) {
    throw const FeatureBundleException('功能包大小超出限制');
  }
  final String raw;
  try {
    raw = utf8.decode(bytes);
  } on FormatException catch (error) {
    throw FeatureBundleException('功能包不是有效 UTF-8', cause: error);
  }
  return parseFeatureBundleJson(raw);
}

FeatureBundle parseFeatureBundleJson(String raw) {
  final Object? decoded;
  try {
    decoded = jsonDecode(raw);
  } on FormatException catch (error) {
    throw FeatureBundleException('功能包不是有效 JSON', cause: error);
  }
  if (decoded is! Map<String, dynamic>) {
    throw const FeatureBundleException('功能包必须是 JSON 对象');
  }
  if (decoded['format'] != kFeatureBundleFormat) {
    throw const FeatureBundleException('不支持的功能包格式');
  }
  final runtimeRaw = decoded['runtimeSchema'];
  final runtimeSchema = runtimeRaw is int && runtimeRaw >= 0
      ? runtimeRaw
      : (runtimeRaw == null
          ? 1
          : throw const FeatureBundleException('功能包 runtimeSchema 无效'));
  final requires = _parseRequires(decoded['requires']);
  final pagesRaw = decoded['pages'];
  if (pagesRaw is! List ||
      pagesRaw.isEmpty ||
      pagesRaw.length > kMaxFeaturePages) {
    throw const FeatureBundleException('功能包 pages 数量无效');
  }

  final pages = <FeaturePage>[];
  final pageIds = <String>{};
  final blockIds = <String>{};
  var totalBlocks = 0;
  for (final rawPage in pagesRaw) {
    if (rawPage is! Map<String, dynamic>) {
      throw const FeatureBundleException('页面定义必须是对象');
    }
    final pageId = _requireId(rawPage['id'], '页面 id');
    if (!pageIds.add(pageId)) {
      throw const FeatureBundleException('页面 id 重复');
    }
    final title = _requireTitle(rawPage['title'], '页面标题');
    final blocksRaw = rawPage['blocks'];
    if (blocksRaw is! List || blocksRaw.length > kMaxFeatureBlocksPerPage) {
      throw const FeatureBundleException('页面区块数量无效');
    }
    totalBlocks += blocksRaw.length;
    if (totalBlocks > kMaxFeatureBlocksTotal) {
      throw const FeatureBundleException('功能包区块总数超出限制');
    }
    final blocks = <FeatureBlock>[];
    for (final rawBlock in blocksRaw) {
      final block = _parseBlock(rawBlock);
      final blockId = block.id;
      if (blockId != null && !blockIds.add(blockId)) {
        throw const FeatureBundleException('区块 id 重复');
      }
      blocks.add(block);
    }
    pages.add(
      FeaturePage(
        id: pageId,
        title: title,
        blocks: List<FeatureBlock>.unmodifiable(blocks),
      ),
    );
  }

  final entries = <FeatureEntry>[];
  final entriesRaw = decoded['entries'];
  if (entriesRaw != null) {
    if (entriesRaw is! List || entriesRaw.length > kMaxFeatureEntries) {
      throw const FeatureBundleException('功能包 entries 数量无效');
    }
    final entryIds = <String>{};
    for (final rawEntry in entriesRaw) {
      if (rawEntry is! Map<String, dynamic>) {
        throw const FeatureBundleException('入口定义必须是对象');
      }
      final entryId = _requireId(rawEntry['id'], '入口 id');
      if (!entryIds.add(entryId)) {
        throw const FeatureBundleException('入口 id 重复');
      }
      final surface = FeatureSurface.tryParse(rawEntry['surface']);
      if (surface == null) {
        throw const FeatureBundleException('入口 surface 无效');
      }
      final title = _requireTitle(rawEntry['title'], '入口标题');
      final subtitleRaw = rawEntry['subtitle'];
      if (subtitleRaw != null &&
          (subtitleRaw is! String ||
              subtitleRaw.length > kMaxFeatureSubtitleChars)) {
        throw const FeatureBundleException('入口说明无效');
      }
      final iconRaw = rawEntry['icon'];
      if (iconRaw != null &&
          (iconRaw is! String || iconRaw.isEmpty || iconRaw.length > 64)) {
        throw const FeatureBundleException('入口图标无效');
      }
      final pageId = _requireId(rawEntry['pageId'], '入口 pageId');
      if (!pageIds.contains(pageId)) {
        throw const FeatureBundleException('入口引用了不存在的页面');
      }
      entries.add(
        FeatureEntry(
          id: entryId,
          surface: surface,
          title: title,
          subtitle: subtitleRaw is String ? subtitleRaw : null,
          icon: iconRaw is String ? iconRaw : null,
          pageId: pageId,
          requires: _parseRequires(rawEntry['requires']),
        ),
      );
    }
  }

  return FeatureBundle(
    runtimeSchema: runtimeSchema,
    requires: requires,
    pages: List<FeaturePage>.unmodifiable(pages),
    entries: List<FeatureEntry>.unmodifiable(entries),
  );
}
