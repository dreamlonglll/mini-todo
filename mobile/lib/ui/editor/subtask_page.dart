// 子任务查看 / 编辑页（PC `windows/subtask.rs` 的手机版）：标题 + Markdown 内容。查看模式只读；编辑模式保存时
// 交给调用方（已落库的子任务写库，新建待办里暂存的子任务改内存）。有未保存修改时返回要确认。

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../logic/markdown_refs.dart';
import '../../state/app_state.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../markdown/markdown_actions.dart';
import '../markdown/markdown_field.dart';
import '../markdown/markdown_view.dart';
import '../theme.dart';

/// 保存：`content` 是存储形式（空串 = 没有内容）；返回是否成功（失败已提示）
typedef SubtaskSave = Future<bool> Function(String title, String content);

class SubtaskPage extends StatefulWidget {
  const SubtaskPage({
    super.key,
    required this.title,
    required this.content,
    required this.edit,
    required this.onSave,
  });

  final String title;
  final String? content;

  /// 打开时就是编辑模式（否则只读查看）
  final bool edit;
  final SubtaskSave? onSave;

  @override
  State<SubtaskPage> createState() => _SubtaskPageState();
}

class _SubtaskPageState extends State<SubtaskPage> {
  late final TextEditingController _title = TextEditingController(
    text: widget.title,
  );
  late final TextEditingController _content = TextEditingController(
    text: widget.content ?? '',
  );
  late bool _edit = widget.edit && widget.onSave != null;
  late final String _clean = _snapshot();
  bool _saving = false;
  String? _titleError;

  String _snapshot() => '${_title.text}\u0000${_content.text}';

  @override
  void dispose() {
    _title.dispose();
    _content.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    final save = widget.onSave;
    if (save == null || _saving) return;
    final title = _title.text.trim();
    if (title.isEmpty) {
      setState(() => _titleError = '请输入子任务标题');
      return;
    }
    setState(() {
      _saving = true;
      _titleError = null;
    });
    final ok = await save(title, toStorageMarkdown(_content.text));
    if (!mounted) return;
    setState(() => _saving = false);
    if (ok) Navigator.of(context).pop();
  }

  Future<void> _onPop(bool didPop) async {
    if (didPop) return;
    if (_edit && _snapshot() != _clean) {
      final discard = await confirmDialog(
        context,
        title: '放弃修改',
        message: '有未保存的修改，确定放弃并关闭吗？',
        confirmText: '放弃',
        cancelText: '继续编辑',
        danger: true,
      );
      if (!discard || !mounted) return;
    }
    Navigator.of(context).pop();
  }

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final imagesDir = context.select<AppState, String>((s) => s.imagesDir);
    final Widget body;
    if (_edit) {
      body = ListView(
        padding: const EdgeInsets.all(16),
        children: [
          Text('标题', style: TextStyle(color: colors.textSecondary)),
          const SizedBox(height: 8),
          TextField(
            controller: _title,
            autofocus: widget.title.isEmpty,
            decoration: InputDecoration(
              hintText: '请输入子任务标题',
              errorText: _titleError,
            ),
          ),
          const SizedBox(height: 16),
          Text('内容 (Markdown)', style: TextStyle(color: colors.textSecondary)),
          const SizedBox(height: 4),
          MarkdownField(
            controller: _content,
            imagesDir: imagesDir,
            placeholder: '点击输入内容（支持 Markdown）',
            minLines: 10,
          ),
        ],
      );
    } else {
      final content = _content.text;
      body = ListView(
        padding: const EdgeInsets.fromLTRB(20, 16, 20, 32),
        children: [
          Text(
            _title.text,
            style: TextStyle(
              fontSize: 19,
              fontWeight: FontWeight.w600,
              height: 1.35,
              color: colors.textPrimary,
            ),
          ),
          const SizedBox(height: 14),
          if (content.trim().isEmpty)
            Text('暂无内容', style: TextStyle(color: colors.textTertiary))
          else
            MarkdownView(
              data: content,
              imagesDir: imagesDir,
              onTapLink: (href) => openMarkdownLink(context, href),
              onTapImage: (image) => openImagePreview(context, image),
            ),
        ],
      );
    }
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) => _onPop(didPop),
      child: Scaffold(
        appBar: AppBar(
          title: Text(_edit ? '编辑子任务' : '查看子任务'),
          actions: [
            if (!_edit && widget.onSave != null)
              TextButton.icon(
                onPressed: () => setState(() => _edit = true),
                icon: const EpIcon(Ep.edit, size: 16, color: kPrimary),
                label: const Text('编辑'),
              ),
            if (_edit)
              TextButton(
                onPressed: _saving ? null : _save,
                child: _saving
                    ? const SizedBox(
                        width: 16,
                        height: 16,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Text('保存'),
              ),
            const SizedBox(width: 4),
          ],
        ),
        body: body,
      ),
    );
  }
}
