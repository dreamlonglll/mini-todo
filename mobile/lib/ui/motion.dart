// 统一动效常量与无手势冲突的微动效组件：
// - [AppMotion]：时长与缓动曲线标准
// - [AnimatedReveal]：可展开 / 收起的平滑容器，收起完成后自动卸载子节点
// - [TapScale]：基于 Listener 的按下微缩放（不参与手势竞技场，不干扰 InkWell / LongPressDraggable）
// - [DirectionalSlideSwitcher]：按方向平滑滑动切换（如日历切月）
// - [buildDragProxy]：列表 / 子任务拖拽排序时的浮起代理外观
// - [showAnimatedDialog]：缩放 + 淡入弹窗

import 'dart:ui' show clampDouble, lerpDouble;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'theme.dart';

/// 动效时长与曲线
abstract final class AppMotion {
  static const Duration fast = Duration(milliseconds: 160);
  static const Duration medium = Duration(milliseconds: 240);
  static const Duration slow = Duration(milliseconds: 340);

  static const Curve standard = Curves.easeOutCubic;
  static const Curve decelerate = Curves.easeOutQuart;
  static const Curve bounce = Curves.easeOutBack;
}

/// 平滑展开 / 收起容器：收起完成且 `visible == false` 时卸载子节点（[SizedBox.shrink]），
/// 避免不可见控件仍留在组件树中占用语义节点或干扰断言。
class AnimatedReveal extends StatefulWidget {
  const AnimatedReveal({
    super.key,
    required this.visible,
    required this.child,
    this.duration = AppMotion.medium,
    this.curve = AppMotion.standard,
  });

  final bool visible;
  final Widget child;
  final Duration duration;
  final Curve curve;

  @override
  State<AnimatedReveal> createState() => _AnimatedRevealState();
}

class _AnimatedRevealState extends State<AnimatedReveal>
    with SingleTickerProviderStateMixin {
  late final AnimationController _controller = AnimationController(
    vsync: this,
    duration: widget.duration,
    value: widget.visible ? 1.0 : 0.0,
  );

  @override
  void didUpdateWidget(AnimatedReveal old) {
    super.didUpdateWidget(old);
    if (old.duration != widget.duration) {
      _controller.duration = widget.duration;
    }
    if (old.visible != widget.visible) {
      if (MediaQuery.disableAnimationsOf(context)) {
        _controller.value = widget.visible ? 1.0 : 0.0;
      } else if (widget.visible) {
        _controller.forward();
      } else {
        _controller.reverse();
      }
    }
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AnimatedBuilder(
      animation: _controller,
      child: widget.child,
      builder: (context, child) {
        if (_controller.isDismissed && !widget.visible) {
          return const SizedBox.shrink();
        }
        final factor = clampDouble(
          widget.curve.transform(_controller.value),
          0.0,
          1.0,
        );
        final opacity = clampDouble(
          Curves.easeOut.transform(_controller.value),
          0.0,
          1.0,
        );
        return ClipRect(
          child: Align(
            alignment: Alignment.topCenter,
            heightFactor: factor,
            child: Opacity(opacity: opacity, child: child),
          ),
        );
      },
    );
  }
}

/// 按下微缩放反馈：仅监听原始指针事件，不消耗手势，与按钮 / InkWell / Draggable 完全兼容
class TapScale extends StatefulWidget {
  const TapScale({
    super.key,
    required this.child,
    this.scale = 0.96,
    this.haptic = false,
    this.enabled = true,
  });

  final Widget child;
  final double scale;
  final bool haptic;
  final bool enabled;

  @override
  State<TapScale> createState() => _TapScaleState();
}

class _TapScaleState extends State<TapScale> {
  bool _pressed = false;

  void _setPressed(bool value) {
    if (_pressed == value || !mounted) return;
    setState(() => _pressed = value);
  }

  @override
  Widget build(BuildContext context) {
    final reduce = MediaQuery.disableAnimationsOf(context);
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: widget.enabled
          ? (_) {
              if (widget.haptic) HapticFeedback.lightImpact();
              _setPressed(true);
            }
          : null,
      onPointerUp: (_) => _setPressed(false),
      onPointerCancel: (_) => _setPressed(false),
      child: AnimatedScale(
        scale: (widget.enabled && _pressed) ? widget.scale : 1.0,
        duration: reduce ? Duration.zero : const Duration(milliseconds: 100),
        curve: Curves.easeOutCubic,
        child: widget.child,
      ),
    );
  }
}

/// 带方向性的水平滑动 + 淡入切换（`direction >= 0` 新页从右侧进入，`direction < 0` 从左侧进入）
class DirectionalSlideSwitcher extends StatelessWidget {
  const DirectionalSlideSwitcher({
    super.key,
    required this.child,
    required this.direction,
    this.offset = 0.18,
    this.duration = AppMotion.medium,
  });

  final Widget child;
  final int direction;
  final double offset;
  final Duration duration;

  @override
  Widget build(BuildContext context) {
    final reduce = MediaQuery.disableAnimationsOf(context);
    final dir = direction >= 0 ? 1.0 : -1.0;
    return ClipRect(
      child: AnimatedSwitcher(
        duration: reduce ? Duration.zero : duration,
        switchInCurve: AppMotion.standard,
        switchOutCurve: Curves.easeInCubic,
        transitionBuilder: (transitionChild, animation) {
          if (reduce) return transitionChild;
          final isIncoming = transitionChild.key == child.key;
          final beginOffset = isIncoming
              ? Offset(offset * dir, 0)
              : Offset(-offset * dir, 0);
          return FadeTransition(
            opacity: animation,
            child: SlideTransition(
              position: Tween<Offset>(
                begin: beginOffset,
                end: Offset.zero,
              ).animate(animation),
              child: transitionChild,
            ),
          );
        },
        child: child,
      ),
    );
  }
}

/// 待办 / 子任务长按拖动排序时的浮起代理外观
Widget buildDragProxy(
  Widget child,
  Animation<double> animation,
  AppColors colors,
) {
  return AnimatedBuilder(
    animation: animation,
    builder: (context, inner) {
      final t = AppMotion.standard.transform(animation.value);
      final scale = lerpDouble(1.0, 1.02, t)!;
      final elevation = lerpDouble(0.0, 8.0, t)!;
      final radius = lerpDouble(0.0, Radii.lg, t)!;
      final bgColor = Color.lerp(colors.background, colors.rowHighlight, t)!;
      return Transform.scale(
        scale: scale,
        child: Material(
          elevation: elevation,
          shadowColor: Colors.black.withValues(alpha: 0.22),
          color: bgColor,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(radius),
            side: BorderSide(
              color: kPrimary.withValues(alpha: 0.25 * t),
              width: 1,
            ),
          ),
          clipBehavior: Clip.antiAlias,
          child: inner,
        ),
      );
    },
    child: child,
  );
}

/// 缩放 + 淡入弹窗（支持系统减弱动效）
Future<T?> showAnimatedDialog<T>({
  required BuildContext context,
  required WidgetBuilder builder,
  bool barrierDismissible = true,
}) {
  final reduce = MediaQuery.disableAnimationsOf(context);
  return showGeneralDialog<T>(
    context: context,
    barrierDismissible: barrierDismissible,
    barrierLabel: MaterialLocalizations.of(context).modalBarrierDismissLabel,
    barrierColor: Colors.black.withValues(alpha: 0.45),
    transitionDuration: reduce ? Duration.zero : AppMotion.fast,
    pageBuilder: (dialogContext, animation, secondaryAnimation) =>
        builder(dialogContext),
    transitionBuilder: (dialogContext, animation, secondaryAnimation, child) {
      if (reduce) return child;
      final curved = CurvedAnimation(
        parent: animation,
        curve: AppMotion.standard,
        reverseCurve: Curves.easeInCubic,
      );
      return FadeTransition(
        opacity: curved,
        child: ScaleTransition(
          scale: Tween<double>(begin: 0.94, end: 1.0).animate(curved),
          child: child,
        ),
      );
    },
  );
}
