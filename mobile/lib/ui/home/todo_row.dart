// 待办行（列表与四象限共用，PC `windows/list_window/todo_item.rs` 的手机版）：左侧颜色条 + 完成圈 + 标题 +
// 元信息（子任务进度 / 重复 / 提醒时间 / 截止时间）。点击打开只读详情；长按的菜单与拖动由外层处理。

import 'package:material_ui/material_ui.dart';

import '../../data/model_ext.dart';
import '../../data/repository.dart';
import '../../logic/todo_logic.dart';
import '../ep_icon.dart';
import '../theme.dart';

class TodoRow extends StatelessWidget {
  const TodoRow({
    super.key,
    required this.todo,
    this.onTap,
    this.onToggle,
    this.compact = false,
    this.now,
  });

  final Todo todo;
  final VoidCallback? onTap;
  final VoidCallback? onToggle;

  /// 四象限里的紧凑行（字号小一号、标题最多两行）
  final bool compact;

  /// 判断截止是否已过的"现在"（测试用；默认当前时间）
  final DateTime? now;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final color = todoColor(todo.color);
    final titleSize = compact ? 14.0 : FontSizes.body;
    final meta = _meta(context, colors);
    return InkWell(
      onTap: onTap,
      child: Padding(
        padding: EdgeInsets.symmetric(
          horizontal: compact ? 6 : 12,
          vertical: compact ? 6 : 10,
        ),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Container(
              width: 3,
              height: compact ? 18 : 22,
              margin: const EdgeInsets.only(top: 1, right: 8),
              decoration: BoxDecoration(
                color: color,
                borderRadius: BorderRadius.circular(2),
              ),
            ),
            _CheckCircle(
              checked: todo.completed,
              size: compact ? 18 : 20,
              onTap: onToggle,
              semanticLabel: todo.completed ? '取消完成' : '完成',
            ),
            SizedBox(width: compact ? 6 : 10),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    todo.title,
                    maxLines: compact ? 2 : 3,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: titleSize,
                      height: 1.4,
                      color: todo.completed
                          ? colors.textTertiary
                          : colors.textPrimary,
                      decoration: todo.completed
                          ? TextDecoration.lineThrough
                          : null,
                      decorationColor: colors.textTertiary,
                    ),
                  ),
                  if (meta.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.only(top: 3),
                      child: Wrap(
                        spacing: 10,
                        runSpacing: 2,
                        crossAxisAlignment: WrapCrossAlignment.center,
                        children: meta,
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  List<Widget> _meta(BuildContext context, AppColors colors) {
    final style = TextStyle(
      fontSize: compact ? FontSizes.small : FontSizes.meta,
      color: colors.textTertiary,
    );
    final iconSize = compact ? 11.0 : 12.0;
    Widget item(String icon, String text, {Color? color}) => Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        EpIcon(icon, size: iconSize, color: color ?? colors.textTertiary),
        const SizedBox(width: 3),
        Text(text, style: color == null ? style : style.copyWith(color: color)),
      ],
    );

    final out = <Widget>[];
    if (todo.subtasks.isNotEmpty) {
      out.add(
        item(Ep.finished, '${todo.doneSubtasks}/${todo.subtasks.length}'),
      );
    }
    final repeat = repeatTooltip(todo);
    if (repeat.isNotEmpty) {
      out.add(item(Ep.refreshRight, repeat, color: kPrimary));
    }
    final notify = notifyText(todo);
    if (notify != null) out.add(item(Ep.bell, notify));
    final end = endText(todo);
    if (end != null) {
      final overdue = isOverdue(todo, now ?? DateTime.now());
      out.add(item(Ep.timer, '截止 $end', color: overdue ? kDanger : null));
    }
    return out;
  }
}

/// 圆形的完成按钮
class _CheckCircle extends StatelessWidget {
  const _CheckCircle({
    required this.checked,
    required this.size,
    required this.onTap,
    required this.semanticLabel,
  });

  final bool checked;
  final double size;
  final VoidCallback? onTap;
  final String semanticLabel;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    return Semantics(
      button: true,
      checked: checked,
      label: semanticLabel,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onTap,
        // 命中区比圆圈大一圈，方便手指点
        child: Padding(
          padding: const EdgeInsets.all(2),
          child: Container(
            width: size,
            height: size,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              shape: BoxShape.circle,
              color: checked ? kSuccess : null,
              border: Border.all(
                color: checked ? kSuccess : colors.textTertiary,
                width: 1.5,
              ),
            ),
            child: checked
                ? EpIcon(Ep.check, size: size * 0.6, color: Colors.white)
                : null,
          ),
        ),
      ),
    );
  }
}
