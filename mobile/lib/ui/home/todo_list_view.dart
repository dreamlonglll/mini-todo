// 列表视图（PC `windows/list_window/list.rs` 的手机版）：本清单的未完成待办（按 sortOrder）在前，长按拖动排序；
// 长按后原地松手 = 菜单（置顶 / 移动到 / 完成 / 删除）；左滑删除（确认）；已完成折叠在底部（平滑展开/收起）。
// 双击列表下方的空白处（含空状态）新建到本清单（行上的点击不受影响）。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/repository.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../editor/editor_page.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../motion.dart';
import '../theme.dart';
import 'todo_actions.dart';
import 'todo_row.dart';

class TodoListView extends StatefulWidget {
  const TodoListView({super.key, required this.listId});

  final int listId;

  @override
  State<TodoListView> createState() => _TodoListViewState();
}

class _TodoListViewState extends State<TodoListView> {
  bool _completedExpanded = false;
  int? _dragStart;

  void _newTodo() =>
      openTodoEditor(context, preset: NewTodoPreset(listId: widget.listId));

  Future<void> _reorder(List<Todo> pending, int oldIndex, int newIndex) async {
    final ids = moveTo(
      [for (final t in pending) t.id],
      pending[oldIndex].id,
      newIndex,
    );
    try {
      await context.read<AppState>().reorderTodos(ids);
    } catch (e) {
      if (mounted) showError(context, '保存排序失败', e);
    }
  }

  /// 拖动结束：原地松手（没有换位置）当作长按 → 菜单
  void _onReorderEnd(List<Todo> pending, int insertIndex) {
    final start = _dragStart;
    _dragStart = null;
    if (start == null || start >= pending.length) return;
    final adjusted = insertIndex > start ? insertIndex - 1 : insertIndex;
    if (adjusted != start) return;
    final todo = pending[start];
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) showTodoMenu(context, todo);
    });
  }

  Widget _dismissible(Todo todo, Widget child) => Dismissible(
    key: ValueKey('todo-${todo.id}'),
    direction: DismissDirection.endToStart,
    background: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      child: Container(
        decoration: BoxDecoration(
          color: kDanger,
          borderRadius: BorderRadius.circular(Radii.lg),
        ),
        alignment: Alignment.centerRight,
        padding: const EdgeInsets.only(right: 20),
        child: Container(
          width: 36,
          height: 36,
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: Colors.white.withValues(alpha: 0.18),
            shape: BoxShape.circle,
          ),
          child: const EpIcon(Ep.delete, size: 18, color: Colors.white),
        ),
      ),
    ),
    confirmDismiss: (_) => confirmDeleteTodo(context, todo),
    onDismissed: (_) => deleteTodo(context, todo),
    child: child,
  );

  @override
  Widget build(BuildContext context) {
    context.select<AppState, int>((s) => s.dataRev);
    final state = context.read<AppState>();
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final pending = state.pendingIn(widget.listId);
    final completed = state.completedIn(widget.listId);

    if (pending.isEmpty && completed.isEmpty) {
      return GestureDetector(
        behavior: HitTestBehavior.opaque,
        onDoubleTap: _newTodo,
        child: Center(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 32),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Container(
                  width: 76,
                  height: 76,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    color: colors.bgSecondary,
                    shape: BoxShape.circle,
                    border: Border.all(color: colors.border, width: 0.8),
                  ),
                  child: EpIcon(
                    Ep.document,
                    size: 34,
                    color: colors.textTertiary,
                  ),
                ),
                const SizedBox(height: 16),
                Text(
                  '暂无待办事项',
                  style: TextStyle(
                    fontSize: 15,
                    fontWeight: FontWeight.w500,
                    color: colors.textSecondary,
                  ),
                ),
                const SizedBox(height: 6),
                Text(
                  '点击右下角按钮添加待办项',
                  style: TextStyle(
                    fontSize: FontSizes.meta,
                    color: colors.textTertiary,
                  ),
                ),
                const SizedBox(height: 2),
                Text(
                  '也可以双击空白处',
                  style: TextStyle(
                    fontSize: FontSizes.meta,
                    color: colors.textTertiary,
                  ),
                ),
              ],
            ),
          ),
        ),
      );
    }

    final footer = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (completed.isNotEmpty) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 10, 12, 4),
            child: InkWell(
              borderRadius: BorderRadius.circular(Radii.md),
              onTap: () {
                HapticFeedback.selectionClick();
                setState(() => _completedExpanded = !_completedExpanded);
              },
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 8),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    AnimatedRotation(
                      turns: _completedExpanded ? 0.25 : 0.0,
                      duration: reduce ? Duration.zero : AppMotion.fast,
                      curve: AppMotion.standard,
                      child: EpIcon(
                        Ep.arrowRight,
                        size: 13,
                        color: colors.textSecondary,
                      ),
                    ),
                    const SizedBox(width: 6),
                    Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 2,
                      ),
                      decoration: BoxDecoration(
                        color: colors.bgSecondary,
                        borderRadius: BorderRadius.circular(Radii.pill),
                        border: Border.all(
                          color: colors.dividerSubtle,
                          width: 0.8,
                        ),
                      ),
                      child: Text(
                        '已完成 ${completed.length}',
                        style: TextStyle(
                          fontSize: 12.5,
                          color: colors.textSecondary,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
          AnimatedReveal(
            visible: _completedExpanded,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (var i = 0; i < completed.length; i++)
                  _dismissible(
                    completed[i],
                    GestureDetector(
                      onLongPress: () => showTodoMenu(context, completed[i]),
                      child: TodoRow(
                        todo: completed[i],
                        showDivider: i < completed.length - 1,
                        onTap: () =>
                            openTodoEditor(context, todoId: completed[i].id),
                        onToggle: () => toggleTodo(context, completed[i]),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ],
        // 列表下方的空白：双击新建；同时给悬浮按钮留出位置
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onDoubleTap: _newTodo,
          child: const SizedBox(height: 120),
        ),
      ],
    );

    return ReorderableListView.builder(
      key: PageStorageKey('todo-list-${widget.listId}'),
      padding: const EdgeInsets.only(top: 4),
      itemCount: pending.length,
      onReorderStart: (index) {
        HapticFeedback.mediumImpact();
        _dragStart = index;
      },
      onReorderEnd: (index) => _onReorderEnd(pending, index),
      onReorderItem: (oldIndex, newIndex) =>
          _reorder(pending, oldIndex, newIndex),
      proxyDecorator: (child, index, animation) =>
          buildDragProxy(child, animation, colors),
      footer: footer,
      itemBuilder: (context, index) {
        final todo = pending[index];
        return _dismissible(
          todo,
          TodoRow(
            todo: todo,
            showDivider: index < pending.length - 1,
            onTap: () => openTodoEditor(context, todoId: todo.id),
            onToggle: () => toggleTodo(context, todo),
          ),
        );
      },
    );
  }
}
