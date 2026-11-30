// 提示与确认框（PC `ui/message.rs`、`ui/message_box.rs` 的手机版：悬浮卡片式 SnackBar + 缩放动画 AlertDialog）。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../logic/todo_logic.dart';
import 'ep_icon.dart';
import 'motion.dart';
import 'theme.dart';

enum MessageKind { info, success, warning, error }

/// 屏幕下方的一条悬浮卡片提示（替换正在显示的那条）
void showMessage(
  BuildContext context,
  String text, {
  MessageKind kind = MessageKind.info,
}) {
  final messenger = ScaffoldMessenger.maybeOf(context);
  if (messenger == null) return;
  if (kind == MessageKind.success) {
    HapticFeedback.lightImpact();
  } else if (kind == MessageKind.error) {
    HapticFeedback.mediumImpact();
  }
  final colors = AppColors.of(context);
  final (icon, color) = switch (kind) {
    MessageKind.info => (Ep.infoFilled, kPrimary),
    MessageKind.success => (Ep.successFilled, kSuccess),
    MessageKind.warning => (Ep.warning, kWarning),
    MessageKind.error => (Ep.warning, kDanger),
  };
  messenger
    ..hideCurrentSnackBar()
    ..showSnackBar(
      SnackBar(
        backgroundColor: colors.surfaceElevated,
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
        duration: Duration(seconds: kind == MessageKind.error ? 5 : 3),
        content: Row(
          children: [
            Container(
              width: 28,
              height: 28,
              alignment: Alignment.center,
              decoration: BoxDecoration(
                color: color.withValues(alpha: 0.14),
                shape: BoxShape.circle,
              ),
              child: EpIcon(icon, size: 16, color: color),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                text,
                style: TextStyle(
                  fontSize: 14,
                  fontWeight: FontWeight.w500,
                  color: colors.textPrimary,
                ),
              ),
            ),
          ],
        ),
      ),
    );
}

/// `前缀：详情` 的错误提示
void showError(BuildContext context, String prefix, Object error) =>
    showMessage(context, errorText(prefix, error), kind: MessageKind.error);

/// 确认框；点确认返回 `true`
Future<bool> confirmDialog(
  BuildContext context, {
  required String title,
  required String message,
  String confirmText = '确定',
  String cancelText = '取消',
  bool danger = false,
}) async {
  final result = await showAnimatedDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(
        title,
        style: const TextStyle(fontSize: 17, fontWeight: FontWeight.w600),
      ),
      content: Text(message, style: const TextStyle(height: 1.5)),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(false),
          child: Text(cancelText),
        ),
        FilledButton(
          onPressed: () => Navigator.of(context).pop(true),
          style: FilledButton.styleFrom(
            backgroundColor: danger ? kDanger : kPrimary,
            foregroundColor: Colors.white,
          ),
          child: Text(confirmText),
        ),
      ],
    ),
  );
  return result ?? false;
}
