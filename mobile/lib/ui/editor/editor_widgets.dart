// 编辑页的表单控件：表单项、可点的选择框、一体化数字步进器、颜色、象限、日期 + 时间行、元信息徽章。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../logic/datetime.dart';
import '../../logic/todo_logic.dart';
import '../ep_icon.dart';
import '../motion.dart';
import '../theme.dart';

/// 一个表单项（label 在上，PC `el-form label-position="top"`）
class FormItem extends StatelessWidget {
  const FormItem({
    super.key,
    required this.label,
    required this.child,
    this.required = false,
    this.trailing,
    this.bottom = 16,
  });

  final String label;
  final Widget child;
  final bool required;
  final Widget? trailing;
  final double bottom;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    return Padding(
      padding: EdgeInsets.only(bottom: bottom),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              if (required)
                const Padding(
                  padding: EdgeInsets.only(right: 4),
                  child: Text('*', style: TextStyle(color: kDanger)),
                ),
              Text(
                label,
                style: TextStyle(
                  fontSize: 13,
                  fontWeight: FontWeight.w500,
                  color: colors.textSecondary,
                ),
              ),
              if (trailing != null) ...[const Spacer(), trailing!],
            ],
          ),
          const SizedBox(height: 7),
          child,
        ],
      ),
    );
  }
}

/// 看起来像输入框、点了打开选择器的一格
class PickerField extends StatelessWidget {
  const PickerField({
    super.key,
    required this.text,
    required this.placeholder,
    this.icon,
    this.onTap,
    this.onClear,
  });

  /// `null` = 显示占位
  final String? text;
  final String placeholder;
  final String? icon;
  final VoidCallback? onTap;
  final VoidCallback? onClear;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final enabled = onTap != null;
    final value = text;
    return InkWell(
      borderRadius: BorderRadius.circular(10),
      onTap: onTap == null
          ? null
          : () {
              HapticFeedback.selectionClick();
              onTap!();
            },
      child: AnimatedContainer(
        duration: reduce ? Duration.zero : AppMotion.fast,
        height: 44,
        padding: const EdgeInsets.only(left: 12, right: 6),
        decoration: BoxDecoration(
          border: Border.all(color: colors.border),
          borderRadius: BorderRadius.circular(10),
          color: enabled ? colors.bgSecondary : colors.bgTertiary,
        ),
        child: Row(
          children: [
            if (icon != null) ...[
              EpIcon(
                icon!,
                size: 15,
                color: value == null || !enabled
                    ? colors.textTertiary
                    : colors.textSecondary,
              ),
              const SizedBox(width: 8),
            ],
            Expanded(
              child: Text(
                value ?? placeholder,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: 14,
                  color: value == null || !enabled
                      ? colors.textTertiary
                      : colors.textPrimary,
                ),
              ),
            ),
            if (onClear != null && value != null)
              SizedBox(
                width: 32,
                height: 32,
                child: IconButton(
                  padding: EdgeInsets.zero,
                  tooltip: '清除',
                  icon: EpIcon(Ep.close, size: 14, color: colors.textTertiary),
                  onPressed: () {
                    HapticFeedback.selectionClick();
                    onClear!();
                  },
                ),
              )
            else if (enabled)
              Padding(
                padding: const EdgeInsets.only(right: 4),
                child: EpIcon(
                  Ep.arrowRight,
                  size: 13,
                  color: colors.textTertiary,
                ),
              )
            else
              const SizedBox(width: 6),
          ],
        ),
      ),
    );
  }
}

/// 日期框 + 时间框（日期为空时时间框禁用，时间留空按字段的默认时刻）
class DateTimeFields extends StatelessWidget {
  const DateTimeFields({
    super.key,
    required this.date,
    required this.time,
    required this.datePlaceholder,
    required this.kind,
    required this.onDateChanged,
    required this.onTimeChanged,
  });

  final DateTime? date;
  final HourMinute? time;
  final String datePlaceholder;
  final DateTimeKind kind;
  final ValueChanged<DateTime?> onDateChanged;
  final ValueChanged<HourMinute?> onTimeChanged;

  Future<void> _pickDate(BuildContext context) async {
    final now = DateTime.now();
    final picked = await showDatePicker(
      context: context,
      initialDate: date ?? DateTime(now.year, now.month, now.day),
      firstDate: DateTime(2000),
      lastDate: DateTime(2100, 12, 31),
      helpText: datePlaceholder,
      cancelText: '取消',
      confirmText: '确定',
    );
    if (picked != null) onDateChanged(dateOnly(picked));
  }

  Future<void> _pickTime(BuildContext context) async {
    final initial = time ?? kind.defaultTime;
    final picked = await showTimePicker(
      context: context,
      initialTime: TimeOfDay(hour: initial.hour, minute: initial.minute),
      cancelText: '取消',
      confirmText: '确定',
      builder: (context, child) => MediaQuery(
        data: MediaQuery.of(context).copyWith(alwaysUse24HourFormat: true),
        child: child!,
      ),
    );
    if (picked != null) onTimeChanged(HourMinute(picked.hour, picked.minute));
  }

  @override
  Widget build(BuildContext context) {
    final d = date;
    final t = time;
    return Row(
      children: [
        Expanded(
          flex: 3,
          child: PickerField(
            icon: Ep.calendar,
            text: d == null ? null : formatYmd(d),
            placeholder: datePlaceholder,
            onTap: () => _pickDate(context),
            onClear: () => onDateChanged(null),
          ),
        ),
        const SizedBox(width: 8),
        Expanded(
          flex: 2,
          child: PickerField(
            icon: Ep.clock,
            text: t == null || d == null ? null : t.toString(),
            placeholder: d == null ? '时间' : kind.defaultTime.toString(),
            onTap: d == null ? null : () => _pickTime(context),
          ),
        ),
      ],
    );
  }
}

/// 数字输入：一体化圆角步进器 `− | [数字] | +`，超出范围夹回
class NumberInput extends StatefulWidget {
  const NumberInput({
    super.key,
    required this.value,
    required this.min,
    required this.max,
    required this.onChanged,
    this.suffix,
  });

  final int value;
  final int min;
  final int max;
  final ValueChanged<int> onChanged;
  final String? suffix;

  @override
  State<NumberInput> createState() => _NumberInputState();
}

class _NumberInputState extends State<NumberInput> {
  late final TextEditingController _controller = TextEditingController(
    text: '${widget.value}',
  );

  @override
  void didUpdateWidget(NumberInput old) {
    super.didUpdateWidget(old);
    if ('${widget.value}' != _controller.text &&
        int.tryParse(_controller.text) != widget.value) {
      _controller.text = '${widget.value}';
    }
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  void _set(int v) {
    HapticFeedback.selectionClick();
    final clamped = v.clamp(widget.min, widget.max);
    _controller.text = '$clamped';
    widget.onChanged(clamped);
  }

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Container(
          height: 40,
          decoration: BoxDecoration(
            color: colors.bgSecondary,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: colors.border),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              SizedBox(
                width: 38,
                height: 38,
                child: IconButton(
                  padding: EdgeInsets.zero,
                  tooltip: '减少',
                  onPressed: widget.value > widget.min
                      ? () => _set(widget.value - 1)
                      : null,
                  icon: Text(
                    '−',
                    style: TextStyle(
                      fontSize: 18,
                      color: widget.value > widget.min
                          ? colors.textPrimary
                          : colors.textTertiary,
                    ),
                  ),
                ),
              ),
              Container(width: 0.8, height: 22, color: colors.dividerSubtle),
              SizedBox(
                width: 56,
                child: TextField(
                  controller: _controller,
                  textAlign: TextAlign.center,
                  keyboardType: TextInputType.number,
                  inputFormatters: [FilteringTextInputFormatter.digitsOnly],
                  style: const TextStyle(
                    fontSize: 14,
                    fontWeight: FontWeight.w500,
                    fontFeatures: [FontFeature.tabularFigures()],
                  ),
                  decoration: const InputDecoration(
                    isDense: true,
                    filled: false,
                    border: InputBorder.none,
                    enabledBorder: InputBorder.none,
                    focusedBorder: InputBorder.none,
                    contentPadding: EdgeInsets.symmetric(
                      horizontal: 4,
                      vertical: 8,
                    ),
                  ),
                  onChanged: (text) {
                    final v = int.tryParse(text);
                    if (v != null) {
                      widget.onChanged(v.clamp(widget.min, widget.max));
                    }
                  },
                  onEditingComplete: () => _set(widget.value),
                ),
              ),
              Container(width: 0.8, height: 22, color: colors.dividerSubtle),
              SizedBox(
                width: 38,
                height: 38,
                child: IconButton(
                  padding: EdgeInsets.zero,
                  tooltip: '增加',
                  onPressed: widget.value < widget.max
                      ? () => _set(widget.value + 1)
                      : null,
                  icon: EpIcon(
                    Ep.plus,
                    size: 15,
                    color: widget.value < widget.max
                        ? colors.textPrimary
                        : colors.textTertiary,
                  ),
                ),
              ),
            ],
          ),
        ),
        if (widget.suffix != null) ...[
          const SizedBox(width: 8),
          Text(
            widget.suffix!,
            style: TextStyle(fontSize: 13, color: colors.textSecondary),
          ),
        ],
      ],
    );
  }
}

/// 颜色：8 个预设色（自定义的颜色额外显示一格；选中弹跳放大 + 彩色光晕）
class ColorChoices extends StatelessWidget {
  const ColorChoices({super.key, required this.value, required this.onChanged});

  final String value;
  final ValueChanged<String> onChanged;

  @override
  Widget build(BuildContext context) {
    final reduce = MediaQuery.disableAnimationsOf(context);
    final custom = !kPresetColors.any((c) => c.$2 == value);
    Widget swatch(String name, String hex) {
      // 激活判断是区分大小写的字符串相等（与 PC 一致）
      final active = hex == value;
      final c = todoColor(hex);
      final dur = reduce ? Duration.zero : AppMotion.fast;
      return Tooltip(
        message: name,
        child: Semantics(
          button: true,
          selected: active,
          label: name,
          child: TapScale(
            haptic: true,
            scale: 0.90,
            child: GestureDetector(
              onTap: () => onChanged(hex),
              child: AnimatedScale(
                scale: active ? 1.10 : 1.0,
                duration: dur,
                curve: AppMotion.bounce,
                child: AnimatedContainer(
                  duration: dur,
                  width: 32,
                  height: 32,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    color: c,
                    borderRadius: BorderRadius.circular(Radii.md),
                    border: Border.all(
                      color: active ? Colors.white : Colors.transparent,
                      width: 2,
                    ),
                    boxShadow: active
                        ? [
                            BoxShadow(
                              color: c.withValues(alpha: 0.4),
                              blurRadius: 8,
                              spreadRadius: 1,
                            ),
                          ]
                        : const [],
                  ),
                  child: AnimatedScale(
                    scale: active ? 1.0 : 0.0,
                    duration: dur,
                    curve: AppMotion.bounce,
                    child: AnimatedOpacity(
                      opacity: active ? 1.0 : 0.0,
                      duration: dur,
                      child: const EpIcon(
                        Ep.check,
                        size: 15,
                        color: Colors.white,
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      );
    }

    return Wrap(
      spacing: 10,
      runSpacing: 10,
      children: [
        for (final (name, hex) in kPresetColors) swatch(name, hex),
        if (custom) swatch('自定义颜色 $value', value),
      ],
    );
  }
}

/// 四象限 2×2
class QuadrantChoices extends StatelessWidget {
  const QuadrantChoices({
    super.key,
    required this.value,
    required this.onChanged,
  });

  final int value;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    Widget tile(QuadrantInfo q) {
      final color = Color(q.argb);
      final active = q.id == value;
      final dur = reduce ? Duration.zero : AppMotion.fast;
      return Expanded(
        child: Semantics(
          button: true,
          selected: active,
          child: TapScale(
            haptic: true,
            child: GestureDetector(
              onTap: () => onChanged(q.id),
              child: AnimatedContainer(
                duration: dur,
                curve: AppMotion.standard,
                padding: const EdgeInsets.symmetric(
                  horizontal: 11,
                  vertical: 11,
                ),
                decoration: BoxDecoration(
                  color: color.withValues(alpha: active ? 0.15 : 0.07),
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(
                    color: active
                        ? color
                        : colors.border.withValues(alpha: 0.6),
                    width: active ? 1.8 : 1,
                  ),
                  boxShadow: active
                      ? [
                          BoxShadow(
                            color: color.withValues(alpha: 0.14),
                            blurRadius: 8,
                            offset: const Offset(0, 2),
                          ),
                        ]
                      : const [],
                ),
                child: Row(
                  children: [
                    Container(
                      width: 10,
                      height: 10,
                      decoration: BoxDecoration(
                        color: color,
                        shape: BoxShape.circle,
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        q.name,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: 13,
                          fontWeight: active
                              ? FontWeight.w600
                              : FontWeight.normal,
                          color: colors.textPrimary,
                        ),
                      ),
                    ),
                    AnimatedScale(
                      scale: active ? 1.0 : 0.0,
                      duration: dur,
                      curve: AppMotion.bounce,
                      child: AnimatedOpacity(
                        opacity: active ? 1.0 : 0.0,
                        duration: dur,
                        child: EpIcon(Ep.check, size: 14, color: color),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      );
    }

    return Column(
      children: [
        Row(
          children: [
            tile(kQuadrants[0]),
            const SizedBox(width: 8),
            tile(kQuadrants[1]),
          ],
        ),
        const SizedBox(height: 8),
        Row(
          children: [
            tile(kQuadrants[2]),
            const SizedBox(width: 8),
            tile(kQuadrants[3]),
          ],
        ),
      ],
    );
  }
}

/// 徽章（只读详情的元信息行）
class InfoBadge extends StatelessWidget {
  const InfoBadge({
    super.key,
    required this.text,
    required this.color,
    required this.background,
    this.icon,
    this.dot,
  });

  final String text;
  final Color color;
  final Color background;
  final String? icon;
  final Color? dot;

  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
    decoration: BoxDecoration(
      color: background,
      borderRadius: BorderRadius.circular(Radii.pill),
      border: Border.all(color: color.withValues(alpha: 0.18), width: 0.6),
    ),
    child: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (dot != null)
          Container(
            width: 8,
            height: 8,
            margin: const EdgeInsets.only(right: 6),
            decoration: BoxDecoration(color: dot, shape: BoxShape.circle),
          ),
        if (icon != null) ...[
          EpIcon(icon!, size: 13, color: color),
          const SizedBox(width: 6),
        ],
        Flexible(
          child: Text(
            text,
            style: TextStyle(
              fontSize: FontSizes.meta,
              color: color,
              height: 1.45,
            ),
          ),
        ),
      ],
    ),
  );
}
