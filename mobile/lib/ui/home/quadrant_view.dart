// 四象限视图（PC `windows/list_window/quadrant.rs` 的手机版）：2×2 网格，每格 头部（光环色点 + 名称 + 计数胶囊 + 新建）+
// 本象限的未完成待办。长按拖到别的象限改象限（拖入悬停高亮缩放、颜色还是旧象限默认色时跟随新象限）；长按后原地松手 = 菜单；
// 点头部的「+」或双击象限里的空白处新建到本清单、预选该象限。

import 'dart:math' as math;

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

class QuadrantView extends StatelessWidget {
  const QuadrantView({super.key, required this.listId});

  final int listId;

  @override
  Widget build(BuildContext context) {
    context.select<AppState, int>((s) => s.dataRev);
    final state = context.read<AppState>();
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
        padding: const EdgeInsets.fromLTRB(10, 8, 10, 84),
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
    HapticFeedback.mediumImpact();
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
    final reduce = MediaQuery.disableAnimationsOf(context);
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
          return AnimatedScale(
            scale: hovering ? 1.015 : 1.0,
            duration: reduce ? Duration.zero : AppMotion.fast,
            curve: AppMotion.standard,
            child: AnimatedContainer(
              duration: reduce ? Duration.zero : AppMotion.fast,
              curve: AppMotion.standard,
              decoration: BoxDecoration(
                color: color.withValues(
                  alpha: hovering
                      ? (dark ? 0.16 : 0.11)
                      : (dark ? 0.09 : 0.05),
                ),
                borderRadius: BorderRadius.circular(Radii.lg),
                border: Border.all(
                  color: hovering
                      ? color
                      : color.withValues(alpha: dark ? 0.28 : 0.22),
                  width: hovering ? 2 : 1,
                ),
                boxShadow: hovering
                    ? [
                        BoxShadow(
                          color: color.withValues(alpha: 0.22),
                          blurRadius: 12,
                          spreadRadius: 1,
                        ),
                      ]
                    : const [],
              ),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(Radii.lg),
                child: Column(
                  children: [
                    _header(context, colors, color, dark, reduce),
                    Expanded(
                      child: LayoutBuilder(
                        builder: (context, constraints) =>
                            _items(context, colors, constraints),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _header(
    BuildContext context,
    AppColors colors,
    Color color,
    bool dark,
    bool reduce,
  ) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onDoubleTap: () => _newTodo(context),
    child: Container(
      padding: const EdgeInsets.fromLTRB(9, 6, 3, 5),
      decoration: BoxDecoration(
        color: color.withValues(alpha: dark ? 0.14 : 0.09),
        border: Border(
          bottom: BorderSide(
            color: color.withValues(alpha: dark ? 0.18 : 0.12),
            width: 0.5,
          ),
        ),
      ),
      child: Row(
        children: [
          Container(
            width: 14,
            height: 14,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              color: color.withValues(alpha: 0.18),
              shape: BoxShape.circle,
            ),
            child: Container(
              width: 7,
              height: 7,
              decoration: BoxDecoration(color: color, shape: BoxShape.circle),
            ),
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
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
            decoration: BoxDecoration(
              color: color.withValues(alpha: 0.15),
              borderRadius: BorderRadius.circular(Radii.pill),
            ),
            child: AnimatedSwitcher(
              duration: reduce ? Duration.zero : AppMotion.fast,
              transitionBuilder: (child, anim) => reduce
                  ? child
                  : ScaleTransition(scale: anim, child: child),
              child: Text(
                '${todos.length}',
                key: ValueKey(todos.length),
                style: TextStyle(
                  fontSize: FontSizes.small,
                  fontWeight: FontWeight.w600,
                  color: color,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ),
          ),
          SizedBox(
            width: 30,
            height: 28,
            child: IconButton(
              padding: EdgeInsets.zero,
              tooltip: '在「${info.name}」新建',
              icon: EpIcon(Ep.plus, size: 15, color: colors.textSecondary),
              onPressed: () {
                HapticFeedback.selectionClick();
                _newTodo(context);
              },
            ),
          ),
        ],
      ),
    ),
  );

  Widget _items(
    BuildContext context,
    AppColors colors,
    BoxConstraints constraints,
  ) {
    // 最后是一块空白：双击新建（空象限时撑满整格）
    final blankHeight = todos.isEmpty
        ? math.max(constraints.maxHeight, 48.0)
        : 56.0;
    return ListView(
      padding: EdgeInsets.zero,
      children: [
        for (var i = 0; i < todos.length; i++)
          _QuadrantItem(
            key: ValueKey('quadrant-todo-${todos[i].id}'),
            todo: todos[i],
            width: constraints.maxWidth,
            showDivider: i < todos.length - 1,
          ),
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onDoubleTap: () => _newTodo(context),
          child: SizedBox(
            height: blankHeight,
            child: todos.isEmpty
                ? Center(
                    child: Text(
                      '暂无任务',
                      style: TextStyle(
                        fontSize: FontSizes.meta,
                        color: colors.textTertiary.withValues(alpha: 0.7),
                      ),
                    ),
                  )
                : null,
          ),
        ),
      ],
    );
  }
}

/// 象限里的一行：长按拖动；没怎么移动就松手 = 菜单
class _QuadrantItem extends StatefulWidget {
  const _QuadrantItem({
    super.key,
    required this.todo,
    required this.width,
    this.showDivider = false,
  });

  final Todo todo;
  final double width;
  final bool showDivider;

  @override
  State<_QuadrantItem> createState() => _QuadrantItemState();
}

class _QuadrantItemState extends State<_QuadrantItem> {
  Offset? _down;
  double _moved = 0;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final qColor = Color(quadrantInfo(widget.todo.quadrant).argb);
    final row = TodoRow(
      todo: widget.todo,
      compact: true,
      showDivider: widget.showDivider,
      onTap: () => openTodoEditor(context, todoId: widget.todo.id),
      onToggle: () => toggleTodo(context, widget.todo),
    );
    final dragCard = TodoRow(todo: widget.todo, compact: true);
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
        onDragStarted: () => HapticFeedback.mediumImpact(),
        feedback: Transform.scale(
          scale: 1.03,
          child: Material(
            elevation: 8,
            shadowColor: Colors.black.withValues(alpha: 0.25),
            color: colors.surfaceElevated,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(Radii.lg),
              side: BorderSide(color: qColor.withValues(alpha: 0.4), width: 1),
            ),
            clipBehavior: Clip.antiAlias,
            child: SizedBox(width: widget.width, child: dragCard),
          ),
        ),
        childWhenDragging: Opacity(opacity: 0.28, child: row),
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
