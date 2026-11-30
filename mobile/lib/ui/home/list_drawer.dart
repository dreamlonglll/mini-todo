// 清单抽屉：列出清单（默认清单第一，其余按 sortOrder），切换当前清单；新建 / 改名 / 删除（默认清单不可删）。
// 名称规则与提示同 PC（`windows/list_window/name.rs`、core `lists::normalize_name`）：去首尾空白、1~50 字、不区分大小写不重名。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/repository.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../motion.dart';
import '../theme.dart';

class ListDrawer extends StatelessWidget {
  const ListDrawer({super.key});

  @override
  Widget build(BuildContext context) {
    final state = context.watch<AppState>();
    final colors = AppColors.of(context);
    final totalPending = state.entries.where((e) => !e.todo.completed).length;
    return Drawer(
      child: SafeArea(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 18, 20, 14),
              child: Row(
                children: [
                  Container(
                    width: 36,
                    height: 36,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      gradient: const LinearGradient(
                        begin: Alignment.topLeft,
                        end: Alignment.bottomRight,
                        colors: [Color(0xFF409EFF), Color(0xFF2563EB)],
                      ),
                      borderRadius: BorderRadius.circular(10),
                      boxShadow: [
                        BoxShadow(
                          color: kPrimary.withValues(alpha: 0.28),
                          blurRadius: 8,
                          offset: const Offset(0, 3),
                        ),
                      ],
                    ),
                    child: const EpIcon(
                      Ep.finished,
                      size: 19,
                      color: Colors.white,
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Mini Todo',
                          style: TextStyle(
                            fontSize: 18,
                            fontWeight: FontWeight.w700,
                            letterSpacing: -0.2,
                            color: colors.textPrimary,
                          ),
                        ),
                        Text(
                          '共 $totalPending 项待办',
                          style: TextStyle(
                            fontSize: FontSizes.meta,
                            color: colors.textTertiary,
                          ),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            Divider(height: 1, color: colors.dividerSubtle),
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 12, 20, 6),
              child: Text(
                '待办清单',
                style: TextStyle(
                  fontSize: FontSizes.meta,
                  fontWeight: FontWeight.w600,
                  color: colors.textTertiary,
                ),
              ),
            ),
            Expanded(
              child: ListView(
                padding: EdgeInsets.zero,
                children: [
                  for (final list in state.lists)
                    _ListTile(
                      list: list,
                      selected: list.id == state.currentListId,
                      count: state.pendingCountIn(list.id),
                      isDefault: list.id == state.defaultListId,
                    ),
                ],
              ),
            ),
            Divider(height: 1, color: colors.dividerSubtle),
            Padding(
              padding: const EdgeInsets.fromLTRB(10, 6, 10, 6),
              child: ListTile(
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(10),
                ),
                leading: const EpIcon(Ep.plus, color: kPrimary),
                title: const Text('新建清单'),
                onTap: () => createListFlow(context),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _ListTile extends StatelessWidget {
  const _ListTile({
    required this.list,
    required this.selected,
    required this.count,
    required this.isDefault,
  });

  final TodoList list;
  final bool selected;
  final int count;
  final bool isDefault;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 2),
      child: ListTile(
        selected: selected,
        selectedColor: kPrimary,
        selectedTileColor: colors.primarySoft,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
        contentPadding: const EdgeInsets.only(left: 12, right: 4),
        leading: EpIcon(
          Ep.list,
          color: selected ? kPrimary : colors.textSecondary,
        ),
        title: Text(
          list.name,
          overflow: TextOverflow.ellipsis,
          style: TextStyle(
            fontWeight: selected ? FontWeight.w600 : FontWeight.normal,
          ),
        ),
        onTap: () {
          HapticFeedback.selectionClick();
          context.read<AppState>().selectList(list.id);
          Navigator.of(context).pop();
        },
        onLongPress: () => _showMenu(context),
        trailing: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (count > 0)
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                decoration: BoxDecoration(
                  color: selected
                      ? kPrimary.withValues(alpha: 0.14)
                      : colors.bgTertiary,
                  borderRadius: BorderRadius.circular(Radii.pill),
                ),
                child: Text(
                  '$count',
                  style: TextStyle(
                    fontSize: FontSizes.small,
                    fontWeight: FontWeight.w600,
                    color: selected ? kPrimary : colors.textSecondary,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            PopupMenuButton<String>(
              tooltip: '清单操作',
              icon: EpIcon(Ep.moreFilled, size: 16, color: colors.textTertiary),
              onSelected: (value) => _onAction(context, value),
              itemBuilder: (_) => [
                const PopupMenuItem(value: 'rename', child: Text('重命名')),
                PopupMenuItem(
                  value: 'delete',
                  enabled: !isDefault,
                  child: const Text('删除清单'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _showMenu(BuildContext context) async {
    HapticFeedback.lightImpact();
    final value = await showModalBottomSheet<String>(
      context: context,
      builder: (context) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ListTile(
              leading: const EpIcon(Ep.editPen),
              title: const Text('重命名'),
              onTap: () => Navigator.of(context).pop('rename'),
            ),
            ListTile(
              leading: const EpIcon(Ep.delete),
              title: const Text('删除清单'),
              subtitle: isDefault ? const Text('默认清单不能删除') : null,
              enabled: !isDefault,
              onTap: () => Navigator.of(context).pop('delete'),
            ),
            const SizedBox(height: 6),
          ],
        ),
      ),
    );
    if (value != null && context.mounted) _onAction(context, value);
  }

  void _onAction(BuildContext context, String value) {
    switch (value) {
      case 'rename':
        renameListFlow(context, list);
      case 'delete':
        deleteListFlow(context, list);
    }
  }
}

/// 新建清单：输入名称（预填"清单 / 清单 2…"）→ 建好后切到它
Future<void> createListFlow(BuildContext context) async {
  final state = context.read<AppState>();
  final created = await showAnimatedDialog<TodoList>(
    context: context,
    builder: (_) => ListNameDialog(
      title: '新建清单',
      initial: nextListName(state.lists.map((l) => l.name)),
      current: null,
      others: [for (final l in state.lists) l.name],
      normalize: state.repo.normalizeListName,
      submit: state.createList,
    ),
  );
  if (created != null && context.mounted) {
    await state.selectList(created.id);
    if (context.mounted) {
      Navigator.of(context).maybePop();
      showMessage(context, '已新建清单「${created.name}」', kind: MessageKind.success);
    }
  }
}

/// 改名（默认清单也可以）
Future<void> renameListFlow(BuildContext context, TodoList list) async {
  final state = context.read<AppState>();
  await showAnimatedDialog<TodoList>(
    context: context,
    builder: (_) => ListNameDialog(
      title: '重命名清单',
      initial: list.name,
      current: list.name,
      others: [
        for (final l in state.lists)
          if (l.id != list.id) l.name,
      ],
      normalize: state.repo.normalizeListName,
      submit: (name) => state.renameList(list.id, name),
    ),
  );
}

/// 删除清单：数一下要移到默认清单的待办 → 确认 → 删除
Future<void> deleteListFlow(BuildContext context, TodoList list) async {
  final state = context.read<AppState>();
  if (list.id == state.defaultListId) return;
  final int count;
  try {
    count = await state.repo.listTodoCount(list.id);
  } catch (e) {
    if (context.mounted) showError(context, '删除清单失败', e);
    return;
  }
  if (!context.mounted) return;
  final ok = await confirmDialog(
    context,
    title: '删除清单',
    message: deleteListMessage(
      list.name,
      count,
      state.listName(state.defaultListId),
    ),
    confirmText: '删除',
    danger: true,
  );
  if (!ok || !context.mounted) return;
  try {
    await state.deleteList(list.id);
  } catch (e) {
    if (context.mounted) showError(context, '删除清单失败', e);
  }
}

/// 清单名称输入框（先在界面上按 core 的同一套规则拦下空名 / 超长 / 重名，写库的错误也显示在框下）
class ListNameDialog extends StatefulWidget {
  const ListNameDialog({
    super.key,
    required this.title,
    required this.initial,
    required this.current,
    required this.others,
    required this.normalize,
    required this.submit,
  });

  final String title;
  final String initial;

  /// 改名时的原名（新建为 `null`）
  final String? current;
  final List<String> others;
  final String Function(String) normalize;
  final Future<TodoList> Function(String name) submit;

  @override
  State<ListNameDialog> createState() => _ListNameDialogState();
}

class _ListNameDialogState extends State<ListNameDialog> {
  late final TextEditingController _controller =
      TextEditingController(text: widget.initial)
        ..selection = TextSelection(
          baseOffset: 0,
          extentOffset: widget.initial.length,
        );
  String? _error;
  bool _busy = false;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Future<void> _confirm() async {
    if (_busy) return;
    switch (checkListName(
      _controller.text,
      widget.current,
      widget.others,
      widget.normalize,
    )) {
      case NameUnchanged():
        Navigator.of(context).pop();
      case NameRejected(:final message):
        setState(() => _error = message);
      case NameAccepted(:final name):
        setState(() {
          _busy = true;
          _error = null;
        });
        try {
          final list = await widget.submit(name);
          if (mounted) Navigator.of(context).pop(list);
        } catch (e) {
          if (mounted) {
            setState(() {
              _busy = false;
              _error = errorDetail(e);
            });
          }
        }
    }
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(
      widget.title,
      style: const TextStyle(fontSize: 17, fontWeight: FontWeight.w600),
    ),
    content: TextField(
      controller: _controller,
      autofocus: true,
      maxLength: 50,
      onSubmitted: (_) => _confirm(),
      onChanged: (_) {
        if (_error != null) setState(() => _error = null);
      },
      decoration: InputDecoration(
        hintText: '清单名称',
        errorText: _error,
        counterText: '',
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.of(context).pop(),
        child: const Text('取消'),
      ),
      FilledButton(
        onPressed: _busy ? null : _confirm,
        child: const Text('确定'),
      ),
    ],
  );
}
