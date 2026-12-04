// 设置页的「提醒」区：通知权限、精确闹钟权限（仅 Android）的状态与授权按钮、发送测试通知。
// 没有 [ReminderScheduler]（测试里）时整块不显示。从系统设置页回来（App 回到前台）时重新读取状态。

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../services/reminder_scheduler.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../theme.dart';

class ReminderSettingsSection extends StatefulWidget {
  const ReminderSettingsSection({super.key});

  @override
  State<ReminderSettingsSection> createState() =>
      _ReminderSettingsSectionState();
}

class _ReminderSettingsSectionState extends State<ReminderSettingsSection> {
  late final ReminderScheduler? _scheduler = context.read<ReminderScheduler?>();
  AppLifecycleListener? _lifecycle;
  ReminderPermissions? _permissions;
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    if (_scheduler == null) return;
    _lifecycle = AppLifecycleListener(onResume: _load);
    _load();
  }

  @override
  void dispose() {
    _lifecycle?.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final scheduler = _scheduler;
    if (scheduler == null) return;
    final permissions = await scheduler.permissions();
    if (mounted) setState(() => _permissions = permissions);
  }

  Future<void> _run(Future<void> Function(ReminderScheduler s) action) async {
    final scheduler = _scheduler;
    if (scheduler == null || _busy) return;
    setState(() => _busy = true);
    try {
      await action(scheduler);
    } catch (e) {
      if (mounted) showError(context, '操作失败', e);
    } finally {
      if (mounted) setState(() => _busy = false);
      await _load();
    }
  }

  Future<void> _enableNotifications() => _run((s) async {
    await s.enableNotifications();
  });

  Future<void> _enableExact() => _run((s) async {
    await s.enableExactAlarms();
  });

  Future<void> _sendTest() => _run((s) async {
    final sent = await s.sendTestNotification();
    if (!mounted) return;
    if (sent) {
      showMessage(context, '已发送测试通知，请查看通知栏', kind: MessageKind.success);
    } else {
      showMessage(context, '没有通知权限，无法发送通知', kind: MessageKind.warning);
    }
  });

  @override
  Widget build(BuildContext context) {
    if (_scheduler == null) return const SizedBox.shrink();
    final colors = AppColors.of(context);
    final permissions = _permissions;
    final isIos = Theme.of(context).platform == TargetPlatform.iOS;
    TextStyle hint([Color? color]) => TextStyle(
      fontSize: FontSizes.meta,
      height: 1.5,
      color: color ?? colors.textTertiary,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.only(top: 4, bottom: 4),
          child: Row(
            children: [
              const EpIcon(Ep.bell, size: 15, color: kPrimary),
              const SizedBox(width: 6),
              Text(
                '提醒',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.w600,
                  color: colors.textPrimary,
                ),
              ),
            ],
          ),
        ),
        Text(
          '待办到点（含提前提醒、重复提醒）时由系统发出通知：App 退到后台、从最近任务里划掉、手机重启后照样提醒',
          style: hint(),
        ),
        const SizedBox(height: 10),
        Material(
          color: colors.bgSecondary,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(Radii.lg),
            side: BorderSide(color: colors.dividerSubtle, width: 0.8),
          ),
          clipBehavior: Clip.antiAlias,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(12, 4, 12, 12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                _PermissionTile(
                  title: '通知权限',
                  granted: permissions?.notifications,
                  grantedText: '已允许',
                  deniedText: '未允许：收不到提醒',
                  actionText: '去开启',
                  onAction: _busy ? null : _enableNotifications,
                ),
                // 精确闹钟与国产 ROM 的后台限制只有 Android 有；iOS 的定时通知本来就按时弹出
                if (!isIos) ...[
                  Divider(height: 1, color: colors.dividerSubtle),
                  _PermissionTile(
                    title: '精确闹钟',
                    granted: permissions?.exactAlarms,
                    grantedText: '已允许：按时提醒',
                    deniedText: '未允许：提醒可能被系统推迟几分钟',
                    deniedColor: kWarning,
                    actionText: '去授权',
                    onAction: _busy ? null : _enableExact,
                  ),
                ],
                const SizedBox(height: 6),
                Align(
                  alignment: Alignment.centerLeft,
                  child: OutlinedButton(
                    onPressed: _busy ? null : _sendTest,
                    child: const Text('发送测试通知'),
                  ),
                ),
                if (!isIos) ...[
                  const SizedBox(height: 8),
                  Text(
                    '部分手机（如小米、华为、OPPO、vivo）会限制后台，提醒不准时请在系统设置里允许 Mini Todo 自启动 / 后台运行',
                    style: hint(),
                  ),
                ],
              ],
            ),
          ),
        ),
        const SizedBox(height: 22),
      ],
    );
  }
}

class _PermissionTile extends StatelessWidget {
  const _PermissionTile({
    required this.title,
    required this.granted,
    required this.grantedText,
    required this.deniedText,
    required this.actionText,
    required this.onAction,
    this.deniedColor = kDanger,
  });

  final String title;

  /// `null` = 还没读到
  final bool? granted;
  final String grantedText;
  final String deniedText;
  final String actionText;
  final VoidCallback? onAction;
  final Color deniedColor;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final value = granted;
    final dotColor = switch (value) {
      true => kSuccess,
      false => deniedColor,
      null => colors.textTertiary,
    };
    return ListTile(
      contentPadding: EdgeInsets.zero,
      title: Text(title),
      subtitle: Row(
        children: [
          Container(
            width: 7,
            height: 7,
            margin: const EdgeInsets.only(right: 6),
            decoration: BoxDecoration(color: dotColor, shape: BoxShape.circle),
          ),
          Expanded(
            child: Text(
              value == null ? '读取中...' : (value ? grantedText : deniedText),
              style: TextStyle(
                fontSize: FontSizes.meta,
                color: value == false ? deniedColor : colors.textSecondary,
              ),
            ),
          ),
        ],
      ),
      trailing: value == false
          ? TextButton(onPressed: onAction, child: Text(actionText))
          : null,
    );
  }
}
