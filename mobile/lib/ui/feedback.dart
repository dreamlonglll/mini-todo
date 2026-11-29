// 提示与确认框（PC `ui/message.rs`、`ui/message_box.rs` 的手机版：SnackBar + AlertDialog）。

import 'package:material_ui/material_ui.dart';

import '../logic/todo_logic.dart';
import 'ep_icon.dart';
import 'theme.dart';

enum MessageKind { info, success, warning, error }

/// 屏幕下方的一条提示（替换正在显示的那条）
void showMessage(
  BuildContext context,
  String text, {
  MessageKind kind = MessageKind.info,
}) {
  final messenger = ScaffoldMessenger.maybeOf(context);
  if (messenger == null) return;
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
        duration: Duration(seconds: kind == MessageKind.error ? 5 : 3),
        content: Row(
          children: [
            EpIcon(icon, size: 18, color: color),
            const SizedBox(width: 10),
            Expanded(child: Text(text)),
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
  final result = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(title),
      content: Text(message),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(false),
          child: Text(cancelText),
        ),
        TextButton(
          onPressed: () => Navigator.of(context).pop(true),
          style: TextButton.styleFrom(
            foregroundColor: danger ? kDanger : kPrimary,
          ),
          child: Text(confirmText),
        ),
      ],
    ),
  );
  return result ?? false;
}
