// 列表视图（PC `windows/list_window/list.rs` 的手机版）：本清单的未完成待办（按 sortOrder）在前，长按拖动排序；
// 长按后原地松手 = 菜单（置顶 / 移动到 / 完成 / 删除）；左滑删除（确认）；已完成折叠在底部。
// 双击列表下方的空白处（含空状态）新建到本清单（行上的点击不受影响）。

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/repository.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../editor/editor_page.dart';
import '../ep_icon.dart';
import '../feedback.dart';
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
    background: Container(
      color: kDanger,
      alignment: Alignment.centerRight,
      padding: const EdgeInsets.only(right: 24),
      child: const EpIcon(Ep.delete, color: Colors.white),
    ),
    confirmDismiss: (_) => confirmDeleteTodo(context, todo),
    onDismissed: (_) => deleteTodo(context, todo),
    child: child,
  );

  @override
  Widget build(BuildContext context) {
    final state = context.watch<AppState>();
    final colors = AppColors.of(context);
    final pending = state.pendingIn(widget.listId);
    final completed = state.completedIn(widget.listId);

    if (pending.isEmpty && completed.isEmpty) {
      return GestureDetector(
        behavior: HitTestBehavior.opaque,
        onDoubleTap: _newTodo,
        child: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              EpIcon(Ep.document, size: 48, color: colors.textTertiary),
              const SizedBox(height: 8),
              Text(
                '暂无待办事项',
                style: TextStyle(fontSize: 14, color: colors.textTertiary),
              ),
              const SizedBox(height: 4),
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
      );
    }

    final footer = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (completed.isNotEmpty) ...[
          InkWell(
            onTap: () =>
                setState(() => _completedExpanded = !_completedExpanded),
            child: Padding(
              padding: const EdgeInsets.fromLTRB(16, 14, 16, 8),
              child: Row(
                children: [
                  EpIcon(
                    _completedExpanded ? Ep.arrowDown : Ep.arrowRight,
                    size: 14,
                    color: colors.textSecondary,
                  ),
                  const SizedBox(width: 6),
                  Text(
                    '已完成 ${completed.length}',
                    style: TextStyle(
                      fontSize: 13,
                      color: colors.textSecondary,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ],
              ),
            ),
          ),
          if (_completedExpanded)
            for (final todo in completed)
              _dismissible(
                todo,
                GestureDetector(
                  onLongPress: () => showTodoMenu(context, todo),
                  child: TodoRow(
                    todo: todo,
                    onTap: () => openTodoEditor(context, todoId: todo.id),
                    onToggle: () => toggleTodo(context, todo),
                  ),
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
      itemCount: pending.length,
      onReorderStart: (index) => _dragStart = index,
      onReorderEnd: (index) => _onReorderEnd(pending, index),
      onReorderItem: (oldIndex, newIndex) =>
          _reorder(pending, oldIndex, newIndex),
      proxyDecorator: (child, index, animation) =>
          Material(elevation: 4, color: colors.rowHighlight, child: child),
      footer: footer,
      itemBuilder: (context, index) {
        final todo = pending[index];
        return _dismissible(
          todo,
          TodoRow(
            todo: todo,
            onTap: () => openTodoEditor(context, todoId: todo.id),
            onToggle: () => toggleTodo(context, todo),
          ),
        );
      },
    );
  }
}
