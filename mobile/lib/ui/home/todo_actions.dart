// 待办行上的操作（列表与四象限共用）：完成、长按菜单（置顶 / 移动到 ▸ / 完成 / 删除）、删除确认。
// 文案同 PC（`todo_item.rs` 的操作条、`row_menu.rs` 的「移动到」）；失败提示 `前缀：详情`。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/repository.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../theme.dart';

/// 切换完成态
Future<void> toggleTodo(BuildContext context, Todo todo) async {
  final state = context.read<AppState>();
  try {
    await state.setCompleted(todo.id, !todo.completed);
  } catch (e) {
    if (context.mounted) showError(context, '更新待办失败', e);
  }
}

/// 删除确认（`确定要删除待办"X"吗？`）
Future<bool> confirmDeleteTodo(BuildContext context, Todo todo) =>
    confirmDialog(
      context,
      title: '删除确认',
      message: '确定要删除待办"${todo.title}"吗？',
      confirmText: '删除',
      danger: true,
    );

/// 删除（不再确认）
Future<void> deleteTodo(BuildContext context, Todo todo) async {
  final state = context.read<AppState>();
  try {
    await state.deleteTodo(todo.id);
  } catch (e) {
    if (context.mounted) showError(context, '删除待办失败', e);
  }
}

Widget _menuIconBadge(AppColors colors, String icon, {bool danger = false}) =>
    Container(
      width: 34,
      height: 34,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: danger ? kDanger.withValues(alpha: 0.10) : colors.bgTertiary,
        borderRadius: BorderRadius.circular(9),
      ),
      child: EpIcon(
        icon,
        size: 16,
        color: danger ? kDanger : colors.textSecondary,
      ),
    );

/// 长按菜单
Future<void> showTodoMenu(BuildContext context, Todo todo) async {
  HapticFeedback.lightImpact();
  final state = context.read<AppState>();
  final current = state.effectiveListIdOf(todo.id);
  final targets = moveTargets(state.lists, current);
  final action = await showModalBottomSheet<String>(
    context: context,
    builder: (context) {
      final colors = AppColors.of(context);
      return SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
              child: Row(
                children: [
                  Container(
                    width: 3.5,
                    height: 18,
                    margin: const EdgeInsets.only(right: 10),
                    decoration: BoxDecoration(
                      color: todoColor(todo.color),
                      borderRadius: BorderRadius.circular(2),
                    ),
                  ),
                  Expanded(
                    child: Text(
                      todo.title,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        fontSize: FontSizes.body,
                        fontWeight: FontWeight.w600,
                        color: colors.textPrimary,
                      ),
                    ),
                  ),
                ],
              ),
            ),
            Divider(height: 1, color: colors.dividerSubtle),
            if (!todo.completed)
              ListTile(
                leading: _menuIconBadge(colors, Ep.top),
                title: const Text('置顶'),
                onTap: () {
                  HapticFeedback.selectionClick();
                  Navigator.of(context).pop('top');
                },
              ),
            ListTile(
              leading: _menuIconBadge(colors, Ep.rank),
              title: const Text('移动到'),
              subtitle: targets.isEmpty ? const Text(kNoOtherLists) : null,
              trailing: const EpIcon(Ep.arrowRight, size: 16),
              enabled: targets.isNotEmpty,
              onTap: () {
                HapticFeedback.selectionClick();
                Navigator.of(context).pop('move');
              },
            ),
            ListTile(
              leading: _menuIconBadge(
                colors,
                todo.completed ? Ep.refreshLeft : Ep.select,
              ),
              title: Text(todo.completed ? '取消完成' : '完成'),
              onTap: () {
                HapticFeedback.selectionClick();
                Navigator.of(context).pop('toggle');
              },
            ),
            ListTile(
              leading: _menuIconBadge(colors, Ep.delete, danger: true),
              title: const Text('删除', style: TextStyle(color: kDanger)),
              onTap: () {
                HapticFeedback.selectionClick();
                Navigator.of(context).pop('delete');
              },
            ),
            const SizedBox(height: 6),
          ],
        ),
      );
    },
  );
  if (!context.mounted || action == null) return;
  switch (action) {
    case 'top':
      try {
        await state.pinToTop(todo.id);
      } catch (e) {
        if (context.mounted) showError(context, '保存排序失败', e);
      }
    case 'move':
      await _chooseMoveTarget(context, todo, targets);
    case 'toggle':
      await toggleTodo(context, todo);
    case 'delete':
      if (await confirmDeleteTodo(context, todo) && context.mounted) {
        await deleteTodo(context, todo);
      }
  }
}

Future<void> _chooseMoveTarget(
  BuildContext context,
  Todo todo,
  List<TodoList> targets,
) async {
  final state = context.read<AppState>();
  final target = await showModalBottomSheet<int>(
    context: context,
    builder: (context) {
      final colors = AppColors.of(context);
      return SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(context).height * 0.6,
          ),
          child: ListView(
            shrinkWrap: true,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
                child: Text(
                  '移动到',
                  style: TextStyle(
                    fontSize: FontSizes.body,
                    fontWeight: FontWeight.w600,
                    color: colors.textPrimary,
                  ),
                ),
              ),
              Divider(height: 1, color: colors.dividerSubtle),
              for (final list in targets)
                ListTile(
                  leading: _menuIconBadge(colors, Ep.list),
                  title: Text(list.name, overflow: TextOverflow.ellipsis),
                  onTap: () {
                    HapticFeedback.selectionClick();
                    Navigator.of(context).pop(list.id);
                  },
                ),
              const SizedBox(height: 6),
            ],
          ),
        ),
      );
    },
  );
  if (target == null || !context.mounted) return;
  try {
    await state.moveToList(todo.id, target);
    if (context.mounted) {
      showMessage(
        context,
        '已移动到「${state.listName(target)}」',
        kind: MessageKind.success,
      );
    }
  } catch (e) {
    if (context.mounted) showError(context, '移动待办失败', e);
  }
}
