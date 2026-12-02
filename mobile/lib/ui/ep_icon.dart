// Element Plus 图标（SVG，取自 PC `crates/app/assets/icons/{ep,app}/`，经 flutter_svg 渲染；`currentColor` 按图标色着色）。
// 规范只用 Element Plus 图标，禁止 emoji；缺的图标才用 Material 图标（见 notes-ui.md）。

import 'package:flutter_svg/flutter_svg.dart';
import 'package:material_ui/material_ui.dart';

/// 可用的图标名（`assets/icons/ep/<名>.svg`）
abstract final class Ep {
  static const arrowDown = 'arrow-down';
  static const arrowLeft = 'arrow-left';
  static const arrowRight = 'arrow-right';
  static const arrowUp = 'arrow-up';
  static const back = 'back';
  static const bell = 'bell';
  static const calendar = 'calendar';
  static const check = 'check';
  static const circleCheck = 'circle-check';
  static const circlePlus = 'circle-plus';
  static const clock = 'clock';
  static const close = 'close';
  static const connection = 'connection';
  static const delete = 'delete';
  static const document = 'document';
  static const download = 'download';
  static const edit = 'edit';
  static const editPen = 'edit-pen';
  static const expand = 'expand';
  static const filter = 'filter';
  static const finished = 'finished';
  static const fullScreen = 'full-screen';
  static const infoFilled = 'info-filled';
  static const list = 'list';
  static const moreFilled = 'more-filled';
  static const plus = 'plus';
  static const promotion = 'promotion';
  static const rank = 'rank';
  static const refresh = 'refresh';
  static const refreshLeft = 'refresh-left';
  static const refreshRight = 'refresh-right';
  static const select = 'select';
  static const setting = 'setting';
  static const successFilled = 'success-filled';
  static const timer = 'timer';
  static const top = 'top';
  static const upload = 'upload';
  static const view = 'view';
  static const warning = 'warning';
}

/// 应用自定义图标（`assets/icons/app/<名>.svg`）
abstract final class AppIcons {
  static const quadGrid = 'quad-grid';
}

class EpIcon extends StatelessWidget {
  const EpIcon(this.name, {super.key, this.size, this.color, this.app = false});

  /// 自定义图标（`assets/icons/app/`）
  const EpIcon.app(this.name, {super.key, this.size, this.color}) : app = true;

  final String name;
  final double? size;
  final Color? color;
  final bool app;

  @override
  Widget build(BuildContext context) {
    final theme = IconTheme.of(context);
    final s = size ?? theme.size ?? 20;
    final c = color ?? theme.color ?? Theme.of(context).colorScheme.onSurface;
    return SizedBox(
      width: s,
      height: s,
      child: SvgPicture.asset(
        app ? 'assets/icons/app/$name.svg' : 'assets/icons/ep/$name.svg',
        width: s,
        height: s,
        colorFilter: ColorFilter.mode(c, BlendMode.srcIn),
      ),
    );
  }
}
