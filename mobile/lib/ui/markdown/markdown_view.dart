// Markdown 只读渲染：`markdown` 包（dart-lang，GFM：表格 / 任务清单 / 删除线 / 自动链接）解析成 AST，自己排成 Flutter 组件。
//
// 不用 flutter_markdown_plus / markdown_widget：它们仍依赖已废弃的 `package:flutter/material.dart`（Flutter 3.50 起与
// `material_ui` 是两份独立的库，主题 / 本地化对不上），而且图片引用（`minitodo-image://`）、尺寸后缀、链接白名单都要自定义。
//
// - 图片：`minitodo-image://<文件名>`（与旧 asset URL）映射到本机 `imagesDir/<文件名>`；alt 后缀 `|宽` / `|宽x高` 是显示尺寸；
//   http(s) 图片按网络图片加载；其它地址显示 alt。点图片回调 [MarkdownView.onTapImage]（预览）
// - 链接：点了交给 [MarkdownView.onTapLink]（调用方按白名单处理）
// - 内嵌 HTML 原样显示为文字（不执行）

import 'dart:convert';
import 'dart:io';

import 'package:flutter/gestures.dart';
import 'package:markdown/markdown.dart' as md;
import 'package:material_ui/material_ui.dart';

import '../../logic/markdown_refs.dart';
import '../ep_icon.dart';
import '../theme.dart';

/// 点了一张图片：本机图片给出文件路径，网络图片给出地址
typedef ImageTapCallback = void Function(MarkdownImage image);

/// Markdown 里的一张图片
class MarkdownImage {
  const MarkdownImage({
    this.file,
    this.url,
    required this.alt,
    this.size,
    this.heroTag,
  });

  /// 本机图片文件
  final File? file;

  /// 网络图片地址
  final String? url;
  final String alt;
  final ImageSize? size;

  /// 全屏预览 Hero 动画标签
  final Object? heroTag;
}

class MarkdownView extends StatefulWidget {
  const MarkdownView({
    super.key,
    required this.data,
    required this.imagesDir,
    this.onTapLink,
    this.onTapImage,
    this.fontSize = FontSizes.body,
  });

  final String data;

  /// 本机图片目录（`minitodo-image://<文件名>` 映射到这里）；空串时本机图片显示 alt
  final String imagesDir;
  final void Function(String href)? onTapLink;
  final ImageTapCallback? onTapImage;
  final double fontSize;

  @override
  State<MarkdownView> createState() => _MarkdownViewState();
}

class _MarkdownViewState extends State<MarkdownView> {
  final List<GestureRecognizer> _recognizers = [];
  List<md.Node> _nodes = const [];
  String? _parsed;

  void _parse() {
    if (_parsed == widget.data) return;
    _parsed = widget.data;
    final document = md.Document(
      extensionSet: md.ExtensionSet.gitHubFlavored,
      encodeHtml: false,
    );
    try {
      _nodes = document.parseLines(const LineSplitter().convert(widget.data));
    } catch (_) {
      _nodes = [md.Text(widget.data)];
    }
  }

  void _disposeRecognizers() {
    for (final r in _recognizers) {
      r.dispose();
    }
    _recognizers.clear();
  }

  @override
  void dispose() {
    _disposeRecognizers();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    _parse();
    _disposeRecognizers();
    final colors = AppColors.of(context);
    final builder = _MdBuilder(
      colors: colors,
      base: TextStyle(
        fontSize: widget.fontSize,
        height: 1.55,
        color: colors.textPrimary,
      ),
      imagesDir: widget.imagesDir,
      onTapLink: widget.onTapLink,
      onTapImage: widget.onTapImage,
      recognizers: _recognizers,
    );
    final blocks = builder.blocks(_nodes);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: blocks,
    );
  }
}

const Set<String> _blockTags = {
  'p',
  'h1',
  'h2',
  'h3',
  'h4',
  'h5',
  'h6',
  'ul',
  'ol',
  'li',
  'blockquote',
  'pre',
  'hr',
  'table',
  'div',
  'section',
};

class _MdBuilder {
  _MdBuilder({
    required this.colors,
    required this.base,
    required this.imagesDir,
    required this.onTapLink,
    required this.onTapImage,
    required this.recognizers,
  });

  final AppColors colors;
  final TextStyle base;
  final String imagesDir;
  final void Function(String href)? onTapLink;
  final ImageTapCallback? onTapImage;
  final List<GestureRecognizer> recognizers;

  int _imageIndex = 0;

  static const double _blockGap = 8;

  List<Widget> blocks(List<md.Node> nodes) {
    final out = <Widget>[];
    final pendingInline = <md.Node>[];
    void flushInline() {
      if (pendingInline.isEmpty) return;
      out.add(_paragraph(List.of(pendingInline), base));
      pendingInline.clear();
    }

    for (final node in nodes) {
      if (node is md.Element && _blockTags.contains(node.tag)) {
        flushInline();
        final widget = _block(node);
        if (widget != null) out.add(widget);
      } else {
        pendingInline.add(node);
      }
    }
    flushInline();
    return [
      for (var i = 0; i < out.length; i++)
        Padding(
          padding: EdgeInsets.only(bottom: i == out.length - 1 ? 0 : _blockGap),
          child: out[i],
        ),
    ];
  }

  Widget? _block(md.Element el) {
    switch (el.tag) {
      case 'p':
        return _paragraph(el.children ?? const [], base);
      case 'h1' || 'h2' || 'h3' || 'h4' || 'h5' || 'h6':
        final size = switch (el.tag) {
          'h1' => 22.0,
          'h2' => 19.0,
          'h3' => 17.0,
          _ => base.fontSize ?? FontSizes.body,
        };
        return _paragraph(
          el.children ?? const [],
          base.copyWith(
            fontSize: size,
            fontWeight: FontWeight.w600,
            height: 1.4,
          ),
        );
      case 'blockquote':
        return Container(
          padding: const EdgeInsets.only(left: 12, top: 2, bottom: 2),
          decoration: BoxDecoration(
            border: Border(left: BorderSide(color: colors.border, width: 3)),
          ),
          child: DefaultTextStyle.merge(
            style: TextStyle(color: colors.textSecondary),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: _MdBuilder(
                colors: colors,
                base: base.copyWith(color: colors.textSecondary),
                imagesDir: imagesDir,
                onTapLink: onTapLink,
                onTapImage: onTapImage,
                recognizers: recognizers,
              ).blocks(el.children ?? const []),
            ),
          ),
        );
      case 'ul' || 'ol':
        return _list(el, ordered: el.tag == 'ol');
      case 'pre':
        var code = el.textContent;
        if (code.endsWith('\n')) code = code.substring(0, code.length - 1);
        return Container(
          width: double.infinity,
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(
            color: colors.bgTertiary,
            borderRadius: BorderRadius.circular(Radii.base),
          ),
          child: SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            child: Text(
              code,
              style: base.copyWith(
                fontFamily: 'monospace',
                fontFamilyFallback: kMonospaceFallback,
                fontSize: (base.fontSize ?? FontSizes.body) - 2,
                height: 1.45,
              ),
            ),
          ),
        );
      case 'hr':
        return Divider(height: 16, color: colors.border);
      case 'table':
        return _table(el);
      default:
        final children = el.children;
        if (children == null || children.isEmpty) return null;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: blocks(children),
        );
    }
  }

  Widget _paragraph(List<md.Node> nodes, TextStyle style) {
    // 只有一张图片的段落：按块显示（不被行高挤压）
    if (nodes.length == 1 &&
        nodes.first is md.Element &&
        (nodes.first as md.Element).tag == 'img') {
      return _image(nodes.first as md.Element);
    }
    return Text.rich(TextSpan(style: style, children: inlines(nodes, style)));
  }

  List<InlineSpan> inlines(
    List<md.Node> nodes,
    TextStyle style, {
    GestureRecognizer? recognizer,
  }) {
    final out = <InlineSpan>[];
    for (final node in nodes) {
      if (node is md.Text) {
        out.add(
          TextSpan(text: node.text, style: style, recognizer: recognizer),
        );
        continue;
      }
      if (node is! md.Element) {
        out.add(TextSpan(text: node.textContent, style: style));
        continue;
      }
      final children = node.children ?? const <md.Node>[];
      switch (node.tag) {
        case 'strong':
          out.addAll(
            inlines(
              children,
              style.copyWith(fontWeight: FontWeight.w600),
              recognizer: recognizer,
            ),
          );
        case 'em':
          out.addAll(
            inlines(
              children,
              style.copyWith(fontStyle: FontStyle.italic),
              recognizer: recognizer,
            ),
          );
        case 'del':
          out.addAll(
            inlines(
              children,
              style.copyWith(decoration: TextDecoration.lineThrough),
              recognizer: recognizer,
            ),
          );
        case 'code':
          out.add(
            TextSpan(
              text: node.textContent,
              recognizer: recognizer,
              style: style.copyWith(
                fontFamily: 'monospace',
                fontFamilyFallback: kMonospaceFallback,
                fontSize: (style.fontSize ?? FontSizes.body) - 1,
                backgroundColor: colors.bgTertiary,
              ),
            ),
          );
        case 'a':
          final href = node.attributes['href'] ?? '';
          final tap = TapGestureRecognizer()
            ..onTap = () => onTapLink?.call(href);
          recognizers.add(tap);
          out.addAll(
            inlines(
              children,
              style.copyWith(
                color: kPrimary,
                decoration: TextDecoration.underline,
                decorationColor: kPrimary,
              ),
              recognizer: tap,
            ),
          );
        case 'br':
          out.add(const TextSpan(text: '\n'));
        case 'img':
          out.add(
            WidgetSpan(
              alignment: PlaceholderAlignment.bottom,
              child: _image(node),
            ),
          );
        case 'input':
          out.add(
            WidgetSpan(
              alignment: PlaceholderAlignment.middle,
              child: Padding(
                padding: const EdgeInsets.only(right: 6),
                child: _checkbox(node.attributes['checked'] != null),
              ),
            ),
          );
        default:
          out.addAll(inlines(children, style, recognizer: recognizer));
      }
    }
    return out;
  }

  Widget _checkbox(bool checked) => Container(
    width: 15,
    height: 15,
    alignment: Alignment.center,
    decoration: BoxDecoration(
      color: checked ? kPrimary : null,
      border: Border.all(color: checked ? kPrimary : colors.textTertiary),
      borderRadius: BorderRadius.circular(3),
    ),
    child: checked
        ? const EpIcon(Ep.check, size: 11, color: Colors.white)
        : null,
  );

  Widget _list(md.Element el, {required bool ordered}) {
    final start = int.tryParse(el.attributes['start'] ?? '') ?? 1;
    final items = (el.children ?? const <md.Node>[])
        .whereType<md.Element>()
        .where((e) => e.tag == 'li')
        .toList();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (var i = 0; i < items.length; i++)
          Padding(
            padding: EdgeInsets.only(bottom: i == items.length - 1 ? 0 : 4),
            child: _listItem(items[i], ordered ? '${start + i}.' : null),
          ),
      ],
    );
  }

  Widget _listItem(md.Element li, String? number) {
    var children = List<md.Node>.of(li.children ?? const <md.Node>[]);
    // 任务清单：复选框在第一个子节点（紧凑列表）或第一个段落的开头（松散列表）
    bool? checked;
    md.Element? checkbox(md.Node? n) =>
        n is md.Element && n.tag == 'input' ? n : null;
    final direct = checkbox(children.isEmpty ? null : children.first);
    if (direct != null) {
      checked = direct.attributes['checked'] != null;
      children = children.sublist(1);
    } else if (children.isNotEmpty &&
        children.first is md.Element &&
        (children.first as md.Element).tag == 'p') {
      final p = children.first as md.Element;
      final inner = p.children ?? const <md.Node>[];
      final box = checkbox(inner.isEmpty ? null : inner.first);
      if (box != null) {
        checked = box.attributes['checked'] != null;
        children = [md.Element('p', inner.sublist(1)), ...children.sublist(1)];
      }
    }
    final Widget marker;
    if (checked != null) {
      marker = Padding(
        padding: const EdgeInsets.only(top: 4),
        child: _checkbox(checked),
      );
    } else if (number != null) {
      marker = Text(number, style: base.copyWith(color: colors.textSecondary));
    } else {
      marker = Padding(
        padding: EdgeInsets.only(top: (base.fontSize ?? 15) * 0.62),
        child: Container(
          width: 5,
          height: 5,
          decoration: BoxDecoration(
            color: colors.textSecondary,
            shape: BoxShape.circle,
          ),
        ),
      );
    }
    final content = blocks(children);
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        SizedBox(
          width: checked != null ? 22 : 20,
          child: Align(alignment: Alignment.topLeft, child: marker),
        ),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: content,
          ),
        ),
      ],
    );
  }

  Widget _table(md.Element el) {
    final rows = <md.Element>[];
    void collect(md.Element e) {
      for (final c in e.children ?? const <md.Node>[]) {
        if (c is! md.Element) continue;
        if (c.tag == 'tr') {
          rows.add(c);
        } else {
          collect(c);
        }
      }
    }

    collect(el);
    if (rows.isEmpty) return const SizedBox.shrink();
    final columns = rows
        .map((r) => (r.children ?? const []).whereType<md.Element>().length)
        .fold<int>(0, (a, b) => a > b ? a : b);
    TextAlign align(md.Element cell) {
      final a =
          cell.attributes['align'] ??
          RegExp(r'text-align:\s*(\w+)')
              .firstMatch(cell.attributes['style'] ?? '')
              ?.group(1);
      return switch (a) {
        'center' => TextAlign.center,
        'right' => TextAlign.right,
        _ => TextAlign.left,
      };
    }

    final tableRows = [
      for (final row in rows)
        TableRow(
          decoration:
              row.children!.whereType<md.Element>().any((c) => c.tag == 'th')
              ? BoxDecoration(color: colors.bgTertiary)
              : null,
          children: [
            for (final cell in row.children!.whereType<md.Element>())
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
                child: Text.rich(
                  TextSpan(
                    children: inlines(
                      cell.children ?? const [],
                      cell.tag == 'th'
                          ? base.copyWith(fontWeight: FontWeight.w600)
                          : base,
                    ),
                  ),
                  textAlign: align(cell),
                ),
              ),
            for (
              var i = row.children!.whereType<md.Element>().length;
              i < columns;
              i++
            )
              const SizedBox.shrink(),
          ],
        ),
    ];
    return SingleChildScrollView(
      scrollDirection: Axis.horizontal,
      child: Table(
        defaultColumnWidth: const IntrinsicColumnWidth(),
        border: TableBorder.all(color: colors.border, width: 0.8),
        children: tableRows,
      ),
    );
  }

  Widget _image(md.Element el) {
    final src = el.attributes['src'] ?? '';
    final (alt, size) = splitSizeSuffix(el.attributes['alt'] ?? '');
    final name = imageNameOfUrl(src);
    final width = size?.width.toDouble();
    final height = size?.height?.toDouble();
    final fit = (width != null && height != null)
        ? BoxFit.fill
        : BoxFit.contain;
    Widget broken() => Container(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
      decoration: BoxDecoration(
        color: colors.bgTertiary,
        borderRadius: BorderRadius.circular(Radii.sm),
      ),
      child: Text(
        alt.isEmpty ? '图片' : alt,
        style: base.copyWith(
          fontSize: FontSizes.meta,
          color: colors.textTertiary,
        ),
      ),
    );

    MarkdownImage? image;
    Widget child;
    final heroTag = 'md-img-$src-${_imageIndex++}';
    if (name != null && imagesDir.isNotEmpty) {
      final file = File('$imagesDir/$name');
      image = MarkdownImage(
        file: file,
        alt: alt,
        size: size,
        heroTag: heroTag,
      );
      child = Image.file(
        file,
        width: width,
        height: height,
        fit: fit,
        errorBuilder: (_, _, _) => broken(),
      );
    } else if (src.startsWith('http://') || src.startsWith('https://')) {
      image = MarkdownImage(
        url: src,
        alt: alt,
        size: size,
        heroTag: heroTag,
      );
      child = Image.network(
        src,
        width: width,
        height: height,
        fit: fit,
        errorBuilder: (_, _, _) => broken(),
      );
    } else {
      child = broken();
    }
    final tapped = image;
    final clipped = ClipRRect(
      borderRadius: BorderRadius.circular(Radii.sm),
      child: child,
    );
    return GestureDetector(
      onTap: tapped == null || onTapImage == null
          ? null
          : () => onTapImage!(tapped),
      child: (tapped != null && onTapImage != null && tapped.heroTag != null)
          ? Hero(tag: tapped.heroTag!, child: clipped)
          : clipped,
    );
  }
}
