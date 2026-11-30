// 待办行（列表与四象限共用，PC `windows/list_window/todo_item.rs` 的手机版）：左侧颜色条 + 完成圈（带弹性勾选动画）+ 标题 +
// 元信息（子任务进度 / 重复 / 提醒时间 / 截止时间）。点击打开只读详情；长按的菜单与拖动由外层处理。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../data/model_ext.dart';
import '../../data/repository.dart';
import '../../logic/todo_logic.dart';
import '../ep_icon.dart';
import '../motion.dart';
import '../theme.dart';

class TodoRow extends StatelessWidget {
  const TodoRow({
    super.key,
    required this.todo,
    this.onTap,
    this.onToggle,
    this.compact = false,
    this.showDivider = false,
    this.now,
  });

  final Todo todo;
  final VoidCallback? onTap;
  final VoidCallback? onToggle;

  /// 四象限里的紧凑行（字号小一号、标题最多两行）
  final bool compact;

  /// 是否在行底绘制极细缩进分割线
  final bool showDivider;

  /// 判断截止是否已过的"现在"（测试用；默认当前时间）
  final DateTime? now;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final color = todoColor(todo.color);
    final titleSize = compact ? 14.0 : FontSizes.body;
    final meta = _meta(context, colors);
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        InkWell(
          onTap: onTap,
          child: Padding(
            padding: EdgeInsets.symmetric(
              horizontal: compact ? 6 : 12,
              vertical: compact ? 7 : 12,
            ),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                AnimatedContainer(
                  duration: reduce ? Duration.zero : AppMotion.fast,
                  width: 3.5,
                  height: compact ? 18 : 22,
                  margin: EdgeInsets.only(top: 1, right: compact ? 6 : 8),
                  decoration: BoxDecoration(
                    color: todo.completed
                        ? color.withValues(alpha: 0.35)
                        : color,
                    borderRadius: BorderRadius.circular(2),
                  ),
                ),
                _CheckCircle(
                  checked: todo.completed,
                  size: compact ? 18 : 20,
                  compact: compact,
                  onTap: onToggle,
                  semanticLabel: todo.completed ? '取消完成' : '完成',
                ),
                SizedBox(width: compact ? 4 : 6),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      AnimatedDefaultTextStyle(
                        duration: reduce ? Duration.zero : AppMotion.fast,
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
                        child: Text(
                          todo.title,
                          maxLines: compact ? 2 : 3,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                      if (meta.isNotEmpty)
                        AnimatedOpacity(
                          duration: reduce ? Duration.zero : AppMotion.fast,
                          opacity: todo.completed ? 0.65 : 1.0,
                          child: Padding(
                            padding: const EdgeInsets.only(top: 4),
                            child: Wrap(
                              spacing: 10,
                              runSpacing: 3,
                              crossAxisAlignment: WrapCrossAlignment.center,
                              children: meta,
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
        if (showDivider)
          Padding(
            padding: EdgeInsets.only(left: compact ? 38 : 48, right: 14),
            child: Container(height: 0.5, color: colors.dividerSubtle),
          ),
      ],
    );
  }

  List<Widget> _meta(BuildContext context, AppColors colors) {
    final style = TextStyle(
      fontSize: compact ? FontSizes.small : FontSizes.meta,
      color: colors.textTertiary,
      fontFeatures: const [FontFeature.tabularFigures()],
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
      final allDone = todo.doneSubtasks == todo.subtasks.length;
      out.add(
        item(
          Ep.finished,
          '${todo.doneSubtasks}/${todo.subtasks.length}',
          color: allDone ? kSuccess : null,
        ),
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
      final endWidget = item(
        Ep.timer,
        '截止 $end',
        color: overdue ? kDanger : null,
      );
      out.add(
        overdue
            ? Container(
                padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
                decoration: BoxDecoration(
                  color: kDanger.withValues(alpha: 0.10),
                  borderRadius: BorderRadius.circular(Radii.sm),
                ),
                child: endWidget,
              )
            : endWidget,
      );
    }
    return out;
  }
}

/// 圆形的完成按钮（勾选态切换带微弹跳动画与轻触觉反馈）
class _CheckCircle extends StatefulWidget {
  const _CheckCircle({
    required this.checked,
    required this.size,
    required this.compact,
    required this.onTap,
    required this.semanticLabel,
  });

  final bool checked;
  final double size;
  final bool compact;
  final VoidCallback? onTap;
  final String semanticLabel;

  @override
  State<_CheckCircle> createState() => _CheckCircleState();
}

class _CheckCircleState extends State<_CheckCircle>
    with SingleTickerProviderStateMixin {
  late final AnimationController _bounce = AnimationController(
    vsync: this,
    duration: AppMotion.medium,
  );
  late final Animation<double> _scale = TweenSequence<double>([
    TweenSequenceItem(
      tween: Tween<double>(
        begin: 1.0,
        end: 0.82,
      ).chain(CurveTween(curve: Curves.easeOut)),
      weight: 30,
    ),
    TweenSequenceItem(
      tween: Tween<double>(
        begin: 0.82,
        end: 1.14,
      ).chain(CurveTween(curve: Curves.easeOut)),
      weight: 35,
    ),
    TweenSequenceItem(
      tween: Tween<double>(
        begin: 1.14,
        end: 1.0,
      ).chain(CurveTween(curve: Curves.easeInOut)),
      weight: 35,
    ),
  ]).animate(_bounce);

  @override
  void didUpdateWidget(_CheckCircle old) {
    super.didUpdateWidget(old);
    if (old.checked != widget.checked &&
        !MediaQuery.disableAnimationsOf(context)) {
      _bounce.forward(from: 0);
    }
  }

  @override
  void dispose() {
    _bounce.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final checked = widget.checked;
    final dur = reduce ? Duration.zero : AppMotion.fast;
    return Semantics(
      button: true,
      checked: checked,
      label: widget.semanticLabel,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onTap == null
            ? null
            : () {
                HapticFeedback.lightImpact();
                widget.onTap!();
              },
        // 命中区比圆圈大一圈，方便手指点
        child: Padding(
          padding: EdgeInsets.all(widget.compact ? 2 : 4),
          child: ScaleTransition(
            scale: _scale,
            child: AnimatedContainer(
              duration: dur,
              curve: AppMotion.standard,
              width: widget.size,
              height: widget.size,
              alignment: Alignment.center,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: checked ? kSuccess : Colors.transparent,
                border: Border.all(
                  color: checked ? kSuccess : colors.textTertiary,
                  width: 1.5,
                ),
              ),
              child: AnimatedScale(
                scale: checked ? 1.0 : 0.0,
                duration: dur,
                curve: AppMotion.bounce,
                child: AnimatedOpacity(
                  opacity: checked ? 1.0 : 0.0,
                  duration: dur,
                  child: EpIcon(
                    Ep.check,
                    size: widget.size * 0.6,
                    color: Colors.white,
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
