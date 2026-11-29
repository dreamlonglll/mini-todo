// 四象限视图（PC `windows/list_window/quadrant.rs` 的手机版）：2×2 网格，每格 头部（色点 + 名称 + 计数 + 新建）+
// 本象限的未完成待办。长按拖到别的象限改象限（颜色还是旧象限默认色时跟随新象限）；长按后原地松手 = 菜单；
// 点头部的「+」或双击象限里的空白处新建到本清单、预选该象限。

import 'dart:math' as math;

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

class QuadrantView extends StatelessWidget {
  const QuadrantView({super.key, required this.listId});

  final int listId;

  @override
  Widget build(BuildContext context) {
    final state = context.watch<AppState>();
    final groups = state.quadrantsIn(listId);
    Widget cell(int index) => Expanded(
      child: _QuadrantCell(
        listId: listId,
        info: kQuadrants[index],
        todos: groups[index],
      ),
    );
    return SafeArea(
      top: false,
      child: Padding(
        // 底部给悬浮按钮留位置
        padding: const EdgeInsets.fromLTRB(8, 4, 8, 80),
        child: Column(
          children: [
            Expanded(child: Row(children: [cell(0), cell(1)])),
            Expanded(child: Row(children: [cell(2), cell(3)])),
          ],
        ),
      ),
    );
  }
}

class _QuadrantCell extends StatelessWidget {
  const _QuadrantCell({
    required this.listId,
    required this.info,
    required this.todos,
  });

  final int listId;
  final QuadrantInfo info;
  final List<Todo> todos;

  void _newTodo(BuildContext context) => openTodoEditor(
    context,
    preset: NewTodoPreset(listId: listId, quadrant: info.id),
  );

  Future<void> _accept(BuildContext context, int todoId) async {
    final state = context.read<AppState>();
    final todo = state.todo(todoId);
    if (todo == null || quadrantIndex(todo.quadrant) == info.id - 1) return;
    final color = resolveQuadrantColor(todo.color, todo.quadrant, info.id);
    try {
      await state.setQuadrant(todoId, info.id, color);
    } catch (e) {
      if (context.mounted) showError(context, '更新待办失败', e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final color = Color(info.argb);
    final dark = Theme.of(context).brightness == Brightness.dark;
    return Padding(
      padding: const EdgeInsets.all(4),
      child: DragTarget<int>(
        onWillAcceptWithDetails: (details) {
          final todo = context.read<AppState>().todo(details.data);
          return todo != null && quadrantIndex(todo.quadrant) != info.id - 1;
        },
        onAcceptWithDetails: (details) => _accept(context, details.data),
        builder: (context, candidates, rejected) {
          final hovering = candidates.isNotEmpty;
          return AnimatedContainer(
            duration: const Duration(milliseconds: 120),
            decoration: BoxDecoration(
              color: color.withValues(alpha: dark ? 0.10 : 0.06),
              borderRadius: BorderRadius.circular(Radii.md),
              border: Border.all(
                color: hovering ? color : color.withValues(alpha: 0.25),
                width: hovering ? 2 : 1,
              ),
            ),
            child: ClipRRect(
              borderRadius: BorderRadius.circular(Radii.md),
              child: Column(
                children: [
                  _header(context, colors, color),
                  Expanded(
                    child: LayoutBuilder(
                      builder: (context, constraints) =>
                          _items(context, constraints),
                    ),
                  ),
                ],
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _header(BuildContext context, AppColors colors, Color color) =>
      GestureDetector(
        behavior: HitTestBehavior.opaque,
        onDoubleTap: () => _newTodo(context),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(10, 6, 2, 4),
          child: Row(
            children: [
              Container(
                width: 8,
                height: 8,
                decoration: BoxDecoration(color: color, shape: BoxShape.circle),
              ),
              const SizedBox(width: 6),
              Expanded(
                child: Text(
                  info.name,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontSize: FontSizes.meta,
                    fontWeight: FontWeight.w600,
                    color: colors.textPrimary,
                  ),
                ),
              ),
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 6),
                decoration: BoxDecoration(
                  color: color.withValues(alpha: 0.15),
                  borderRadius: BorderRadius.circular(10),
                ),
                child: Text(
                  '${todos.length}',
                  style: TextStyle(fontSize: FontSizes.small, color: color),
                ),
              ),
              SizedBox(
                width: 32,
                height: 28,
                child: IconButton(
                  padding: EdgeInsets.zero,
                  tooltip: '在「${info.name}」新建',
                  icon: EpIcon(Ep.plus, size: 16, color: colors.textSecondary),
                  onPressed: () => _newTodo(context),
                ),
              ),
            ],
          ),
        ),
      );

  Widget _items(BuildContext context, BoxConstraints constraints) {
    // 最后是一块空白：双击新建（空象限时撑满整格）
    final blankHeight = todos.isEmpty
        ? math.max(constraints.maxHeight, 48.0)
        : 56.0;
    return ListView(
      padding: EdgeInsets.zero,
      children: [
        for (final todo in todos)
          _QuadrantItem(
            key: ValueKey('quadrant-todo-${todo.id}'),
            todo: todo,
            width: constraints.maxWidth,
          ),
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onDoubleTap: () => _newTodo(context),
          child: SizedBox(height: blankHeight),
        ),
      ],
    );
  }
}

/// 象限里的一行：长按拖动；没怎么移动就松手 = 菜单
class _QuadrantItem extends StatefulWidget {
  const _QuadrantItem({super.key, required this.todo, required this.width});

  final Todo todo;
  final double width;

  @override
  State<_QuadrantItem> createState() => _QuadrantItemState();
}

class _QuadrantItemState extends State<_QuadrantItem> {
  Offset? _down;
  double _moved = 0;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final row = TodoRow(
      todo: widget.todo,
      compact: true,
      onTap: () => openTodoEditor(context, todoId: widget.todo.id),
      onToggle: () => toggleTodo(context, widget.todo),
    );
    return Listener(
      onPointerDown: (e) {
        _down = e.position;
        _moved = 0;
      },
      onPointerMove: (e) {
        final down = _down;
        if (down != null) {
          _moved = math.max(_moved, (e.position - down).distance);
        }
      },
      child: LongPressDraggable<int>(
        data: widget.todo.id,
        feedback: Material(
          elevation: 6,
          color: colors.background,
          borderRadius: BorderRadius.circular(Radii.base),
          child: SizedBox(width: widget.width, child: row),
        ),
        childWhenDragging: Opacity(opacity: 0.35, child: row),
        onDragEnd: (details) {
          if (!details.wasAccepted && _moved < 12 && mounted) {
            showTodoMenu(context, widget.todo);
          }
        },
        child: row,
      ),
    );
  }
}
