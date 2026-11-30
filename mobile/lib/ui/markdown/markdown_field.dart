// Markdown 编辑框："源码 + 预览"（同 PC `ui/markdown_editor.rs` 的思路）：平时显示渲染结果，点一下切到源码编辑；
// 分段胶囊「源码 / 预览」平滑切换。从相册插入图片：保存到本机 images 目录（Rust `saveImage`，扩展名白名单、≤20MB、
// 文件名由后端生成）→ 在光标处插入 `![<文件名>](minitodo-image://<文件名>)`，原图宽于 240 时带 `|240`。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../logic/markdown_refs.dart';
import '../../services/platform_services.dart';
import '../../state/app_state.dart';
import '../feedback.dart';
import '../motion.dart';
import '../theme.dart';
import 'markdown_actions.dart';
import 'markdown_view.dart';

/// 从相册选一张图片、保存到本机，返回要插入的 Markdown（取消或失败时 `null`，失败已提示）
Future<String?> pickAndSaveImage(BuildContext context) async {
  final services = context.read<PlatformServices>();
  final repo = context.read<AppState>().repo;
  final PickedImage? picked;
  try {
    picked = await services.pickImage();
  } catch (e) {
    if (context.mounted) showError(context, '选择图片失败', e);
    return null;
  }
  if (picked == null || !context.mounted) return null;
  final ext = resolveImageExtension(picked.name, picked.mimeType);
  if (ext == null) {
    showMessage(
      context,
      '不支持的图片格式（支持 ${kImageExtensions.join(' / ')}）',
      kind: MessageKind.warning,
    );
    return null;
  }
  if (picked.bytes.length > kMaxImageBytes) {
    showMessage(context, '图片不能超过 20MB', kind: MessageKind.warning);
    return null;
  }
  try {
    final name = await repo.saveImage(picked.bytes, ext);
    final dims = await services.imageDimensions(picked.bytes);
    final width = insertWidthFor(dims?.$1, dims?.$2);
    return imageMarkdown(name, name, width: width);
  } catch (e) {
    if (context.mounted) showError(context, '保存图片失败', e);
    return null;
  }
}

class MarkdownField extends StatefulWidget {
  const MarkdownField({
    super.key,
    required this.controller,
    required this.imagesDir,
    this.placeholder = '点击输入描述（支持 Markdown）',
    this.minLines = 6,
  });

  final TextEditingController controller;
  final String imagesDir;
  final String placeholder;
  final int minLines;

  @override
  State<MarkdownField> createState() => _MarkdownFieldState();
}

class _MarkdownFieldState extends State<MarkdownField> {
  final FocusNode _focus = FocusNode();
  late bool _editing = widget.controller.text.isEmpty;
  bool _inserting = false;

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  void _startEditing() {
    setState(() => _editing = true);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _focus.requestFocus();
    });
  }

  Future<void> _insertImage() async {
    if (_inserting) return;
    setState(() => _inserting = true);
    final snippet = await pickAndSaveImage(context);
    if (!mounted) return;
    setState(() => _inserting = false);
    if (snippet == null) return;
    final c = widget.controller;
    final text = c.text;
    final sel = c.selection;
    final start = sel.isValid ? sel.start : text.length;
    final end = sel.isValid ? sel.end : text.length;
    // 图片单独成段：前后不是换行时补上
    final before = start > 0 && text[start - 1] != '\n' ? '\n' : '';
    final after = end < text.length && text[end] != '\n' ? '\n' : '';
    final insert = '$before$snippet$after';
    c.value = TextEditingValue(
      text: text.replaceRange(start, end, insert),
      selection: TextSelection.collapsed(offset: start + insert.length),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final toolbar = Row(
      children: [
        Container(
          padding: const EdgeInsets.all(3),
          decoration: BoxDecoration(
            color: colors.bgTertiary,
            borderRadius: BorderRadius.circular(Radii.md),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              _ModeChip(
                label: '源码',
                selected: _editing,
                onTap: () {
                  if (!_editing) {
                    HapticFeedback.selectionClick();
                    _startEditing();
                  }
                },
              ),
              const SizedBox(width: 2),
              _ModeChip(
                label: '预览',
                selected: !_editing,
                onTap: () {
                  if (_editing) {
                    HapticFeedback.selectionClick();
                    _focus.unfocus();
                    setState(() => _editing = false);
                  }
                },
              ),
            ],
          ),
        ),
        const Spacer(),
        TextButton.icon(
          onPressed: _inserting ? null : _insertImage,
          icon: _inserting
              ? const SizedBox(
                  width: 14,
                  height: 14,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Icon(Icons.image_outlined, size: 18),
          label: const Text('插入图片'),
        ),
      ],
    );
    final Widget body;
    if (_editing) {
      body = TextField(
        key: const ValueKey('md-source'),
        controller: widget.controller,
        focusNode: _focus,
        minLines: widget.minLines,
        maxLines: null,
        keyboardType: TextInputType.multiline,
        style: const TextStyle(fontSize: 14, height: 1.5),
        decoration: const InputDecoration(
          hintText: '支持 Markdown：**粗体**、- 列表、- [ ] 任务、| 表格 |',
        ),
      );
    } else {
      final text = widget.controller.text;
      body = GestureDetector(
        key: const ValueKey('md-preview'),
        behavior: HitTestBehavior.opaque,
        onTap: _startEditing,
        child: Container(
          width: double.infinity,
          constraints: BoxConstraints(minHeight: widget.minLines * 18.0),
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(
            color: colors.bgSecondary,
            border: Border.all(color: colors.border),
            borderRadius: BorderRadius.circular(10),
          ),
          child: text.trim().isEmpty
              ? Text(
                  widget.placeholder,
                  style: TextStyle(color: colors.textTertiary, fontSize: 14),
                )
              : MarkdownView(
                  data: text,
                  imagesDir: widget.imagesDir,
                  fontSize: 14,
                  onTapLink: (href) => openMarkdownLink(context, href),
                  onTapImage: (image) => openImagePreview(context, image),
                ),
        ),
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        toolbar,
        const SizedBox(height: 6),
        AnimatedSwitcher(
          duration: reduce ? Duration.zero : AppMotion.fast,
          switchInCurve: AppMotion.standard,
          child: body,
        ),
      ],
    );
  }
}

class _ModeChip extends StatelessWidget {
  const _ModeChip({
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    return InkWell(
      borderRadius: BorderRadius.circular(Radii.base),
      onTap: onTap,
      child: AnimatedContainer(
        duration: reduce ? Duration.zero : AppMotion.fast,
        curve: AppMotion.standard,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 5),
        decoration: BoxDecoration(
          color: selected ? colors.surfaceElevated : Colors.transparent,
          borderRadius: BorderRadius.circular(Radii.base),
          boxShadow: selected
              ? [
                  BoxShadow(
                    color: Colors.black.withValues(alpha: 0.06),
                    blurRadius: 4,
                    offset: const Offset(0, 1),
                  ),
                ]
              : const [],
        ),
        child: Text(
          label,
          style: TextStyle(
            fontSize: FontSizes.meta + 0.5,
            color: selected ? kPrimary : colors.textSecondary,
            fontWeight: selected ? FontWeight.w600 : FontWeight.normal,
          ),
        ),
      ),
    );
  }
}
