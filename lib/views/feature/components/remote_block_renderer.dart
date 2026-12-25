import 'dart:async';

import 'package:flutter/material.dart';
import 'package:turna/core/spacing.dart';
import 'package:turna/core/text_styles.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/views/feature/components/feature_action_executor.dart';
import 'package:turna/views/lesson/components/cached_asset_image.dart';
import 'package:turna/views/settings/components/feedback/settings_feedback.dart';
import 'package:turna/views/settings/components/primitives/settings_section.dart';
import 'package:turna/views/widgets/turna_icon.dart';

/// Renders one declarative bundle block. Unknown or malformed blocks render an
/// isolated warning card instead of crashing the page.
class RemoteBlockRenderer extends StatelessWidget {
  const RemoteBlockRenderer({
    super.key,
    required this.bundleId,
    required this.block,
  });

  final String bundleId;
  final FeatureBlock block;

  @override
  Widget build(BuildContext context) {
    final b = block;
    final Widget child;
    if (b is FeatureMarkdownBlock) {
      child = _MarkdownBlock(text: b.text);
    } else if (b is FeatureCardBlock) {
      child = _CardBlock(title: b.title, body: b.body);
    } else if (b is FeatureImageBlock) {
      child = _ImageBlock(src: b.src, caption: b.caption);
    } else if (b is FeatureListBlock) {
      child = _ListBlock(items: b.items, ordered: b.ordered);
    } else if (b is FeatureLinkBlock) {
      child = _LinkBlock(
        bundleId: bundleId,
        label: b.label,
        subtitle: b.subtitle,
        action: b.action,
      );
    } else if (b is FeatureDividerBlock) {
      child = Padding(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
        child: Divider(height: 1, color: TurnaTheme.dividerBg(context)),
      );
    } else if (b is FeatureSelfCheckBlock) {
      child = _SelfCheckBlock(
        question: b.question,
        options: b.options,
        answerIndex: b.answerIndex,
        explanation: b.explanation,
      );
    } else if (b is FeatureUnknownBlock) {
      child = Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: SettingsInfoCard(
          text: AppStrings.featureUnsupportedBlock(b.kind),
          iconId: TurnaIconId.warning,
          tone: SettingsInfoTone.warning,
        ),
      );
    } else {
      child = const SizedBox.shrink();
    }
    return Padding(
      padding: const EdgeInsets.only(bottom: AppSpacing.lg),
      child: child,
    );
  }
}

class _MarkdownBlock extends StatelessWidget {
  const _MarkdownBlock({required this.text});

  final String text;

  @override
  Widget build(BuildContext context) {
    final style = AppTextStyles.bodyText(context).copyWith(height: 1.55);
    final lines = text.replaceAll('\r\n', '\n').split('\n');
    final children = <Widget>[];
    for (final rawLine in lines) {
      final line = rawLine.trimRight();
      if (line.trim().isEmpty) {
        children.add(const SizedBox(height: AppSpacing.sm));
        continue;
      }
      String? heading;
      var content = line;
      if (line.startsWith('### ')) {
        heading = 'h3';
        content = line.substring(4).trim();
      } else if (line.startsWith('## ')) {
        heading = 'h2';
        content = line.substring(3).trim();
      } else if (line.startsWith('# ')) {
        heading = 'h1';
        content = line.substring(2).trim();
      }
      if (heading != null) {
        final headingStyle = heading == 'h1'
            ? AppTextStyles.sectionTitle(context)
            : heading == 'h2'
                ? AppTextStyles.cardTitle(context)
                : style.copyWith(fontWeight: FontWeight.w700);
        children.add(
          Padding(
            padding: const EdgeInsets.only(top: 4, bottom: 2),
            child: Text.rich(
              TextSpan(
                style: headingStyle,
                children: _inlineSpans(content, headingStyle),
              ),
            ),
          ),
        );
        continue;
      }
      final bullet = RegExp(r'^\s*[-*]\s+(.*)$').firstMatch(line);
      if (bullet != null) {
        children.add(
          _MarkdownRow(
            marker: '•',
            spans: _inlineSpans(bullet.group(1) ?? '', style),
            style: style,
          ),
        );
        continue;
      }
      final ordered = RegExp(r'^\s*(\d+)\.\s+(.*)$').firstMatch(line);
      if (ordered != null) {
        children.add(
          _MarkdownRow(
            marker: '${ordered.group(1)}.',
            spans: _inlineSpans(ordered.group(2) ?? '', style),
            style: style,
          ),
        );
        continue;
      }
      children.add(
        Text.rich(
          TextSpan(style: style, children: _inlineSpans(line, style)),
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Column(
          crossAxisAlignment: CrossAxisAlignment.start, children: children),
    );
  }
}

class _MarkdownRow extends StatelessWidget {
  const _MarkdownRow({
    required this.marker,
    required this.spans,
    required this.style,
  });

  final String marker;
  final List<InlineSpan> spans;
  final TextStyle style;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(left: 8, top: 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(width: 22, child: Text(marker, style: style)),
          Expanded(
            child: Text.rich(TextSpan(style: style, children: spans)),
          ),
        ],
      ),
    );
  }
}

List<InlineSpan> _inlineSpans(String text, TextStyle baseStyle) {
  final spans = <InlineSpan>[];
  final buffer = StringBuffer();
  void flush() {
    if (buffer.isEmpty) return;
    spans.add(TextSpan(text: buffer.toString()));
    buffer.clear();
  }

  var i = 0;
  while (i < text.length) {
    if (text.startsWith('**', i)) {
      final end = text.indexOf('**', i + 2);
      if (end > i + 2) {
        flush();
        spans.add(
          TextSpan(
            text: text.substring(i + 2, end),
            style: const TextStyle(fontWeight: FontWeight.w700),
          ),
        );
        i = end + 2;
        continue;
      }
    }
    if (text[i] == '`') {
      final end = text.indexOf('`', i + 1);
      if (end > i + 1) {
        flush();
        spans.add(
          TextSpan(
            text: text.substring(i + 1, end),
            style: const TextStyle(fontFamily: 'monospace'),
          ),
        );
        i = end + 1;
        continue;
      }
    }
    if (text[i] == '*') {
      final end = text.indexOf('*', i + 1);
      if (end > i + 1) {
        flush();
        spans.add(
          TextSpan(
            text: text.substring(i + 1, end),
            style: const TextStyle(fontStyle: FontStyle.italic),
          ),
        );
        i = end + 1;
        continue;
      }
    }
    buffer.write(text[i]);
    i++;
  }
  flush();
  return spans;
}

class _CardBlock extends StatelessWidget {
  const _CardBlock({required this.title, required this.body});

  final String? title;
  final String body;

  @override
  Widget build(BuildContext context) {
    return SettingsCard(
      children: [
        Padding(
          padding: const EdgeInsets.all(AppSpacing.md),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (title != null) ...[
                Text(title!, style: AppTextStyles.cardTitle(context)),
                const SizedBox(height: AppSpacing.sm),
              ],
              Text(
                body,
                style: AppTextStyles.bodyText(context).copyWith(height: 1.55),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

class _ImageBlock extends StatelessWidget {
  const _ImageBlock({required this.src, required this.caption});

  final String src;
  final String? caption;

  @override
  Widget build(BuildContext context) {
    final text = caption;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          RoundedCachedAssetImage(asset: src, maxHeight: 260),
          if (text != null && text.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Text(text, style: AppTextStyles.captionSm(context)),
            ),
        ],
      ),
    );
  }
}

class _ListBlock extends StatelessWidget {
  const _ListBlock({required this.items, required this.ordered});

  final List<String> items;
  final bool ordered;

  @override
  Widget build(BuildContext context) {
    final style = AppTextStyles.bodyText(context).copyWith(height: 1.5);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (var i = 0; i < items.length; i++)
            Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  SizedBox(
                    width: 24,
                    child: Text(ordered ? '${i + 1}.' : '•', style: style),
                  ),
                  Expanded(child: Text(items[i], style: style)),
                ],
              ),
            ),
        ],
      ),
    );
  }
}

class _LinkBlock extends StatelessWidget {
  const _LinkBlock({
    required this.bundleId,
    required this.label,
    required this.subtitle,
    required this.action,
  });

  final String bundleId;
  final String label;
  final String? subtitle;
  final FeatureAction action;

  @override
  Widget build(BuildContext context) {
    return SettingsCard(
      children: [
        SettingsNavigationTile(
          iconId: TurnaIconId.spark,
          title: label,
          subtitle: subtitle,
          onTap: (ctx) {
            unawaited(
              runFeatureAction(ctx, bundleId: bundleId, action: action),
            );
          },
        ),
      ],
    );
  }
}

class _SelfCheckBlock extends StatefulWidget {
  const _SelfCheckBlock({
    required this.question,
    required this.options,
    required this.answerIndex,
    required this.explanation,
  });

  final String question;
  final List<String> options;
  final int answerIndex;
  final String? explanation;

  @override
  State<_SelfCheckBlock> createState() => _SelfCheckBlockState();
}

class _SelfCheckBlockState extends State<_SelfCheckBlock> {
  int? _selected;

  @override
  Widget build(BuildContext context) {
    final selected = _selected;
    final answered = selected != null;
    final correct = selected == widget.answerIndex;
    final explanation = widget.explanation;
    return SettingsCard(
      children: [
        Padding(
          padding: const EdgeInsets.all(AppSpacing.md),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                widget.question,
                style: AppTextStyles.cardTitle(context),
              ),
              const SizedBox(height: AppSpacing.sm),
              for (var i = 0; i < widget.options.length; i++)
                Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  child: _OptionTile(
                    label: widget.options[i],
                    selected: selected == i,
                    answered: answered,
                    isCorrect: i == widget.answerIndex,
                    onTap:
                        answered ? null : () => setState(() => _selected = i),
                  ),
                ),
              if (answered) ...[
                const SizedBox(height: AppSpacing.sm),
                Text(
                  correct
                      ? AppStrings.featureSelfCheckCorrect
                      : AppStrings.featureSelfCheckIncorrect,
                  style: AppTextStyles.bodyText(context).copyWith(
                    color: correct ? TurnaTheme.success : TurnaTheme.error,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (explanation != null && explanation.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 6),
                    child: Text(
                      explanation,
                      style: AppTextStyles.bodyText(context),
                    ),
                  ),
              ],
            ],
          ),
        ),
      ],
    );
  }
}

class _OptionTile extends StatelessWidget {
  const _OptionTile({
    required this.label,
    required this.selected,
    required this.answered,
    required this.isCorrect,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final bool answered;
  final bool isCorrect;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final border = selected && answered
        ? (isCorrect ? TurnaTheme.brandTeal : TurnaTheme.error)
        : TurnaTheme.dividerBg(context);
    return Material(
      color: TurnaTheme.surfaceColor(context),
      shape: RoundedRectangleBorder(
        borderRadius: TurnaTheme.borderRadius,
        side: BorderSide(color: border),
      ),
      child: InkWell(
        borderRadius: TurnaTheme.borderRadius,
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          child: Row(
            children: [
              Expanded(
                child: Text(
                  label,
                  style: AppTextStyles.bodyText(context),
                ),
              ),
              if (answered && isCorrect)
                const TurnaIcon(
                  TurnaIconId.check,
                  size: 18,
                  color: TurnaTheme.brandTeal,
                ),
              if (answered && selected && !isCorrect)
                const TurnaIcon(
                  TurnaIconId.close,
                  size: 18,
                  color: TurnaTheme.error,
                ),
            ],
          ),
        ),
      ),
    );
  }
}
