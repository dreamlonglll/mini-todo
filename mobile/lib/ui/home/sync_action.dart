// 同步：标题栏按钮（同步中转圈，结束时平滑归位）与共用的"执行一次同步并提示结果"（PC `services/sync.rs` 的提示规则：没有变化是
// info、其它 success；有跳过的记录另给警告；已有同步在进行时 info；其余 `前缀：详情`）。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/repository.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../theme.dart';

/// 执行一次同步并提示结果；返回是否成功
Future<bool> runSyncWithFeedback(
  BuildContext context,
  SyncKind kind, {
  String failurePrefix = '同步失败',
}) async {
  final state = context.read<AppState>();
  try {
    final outcome = await state.runSync(kind);
    if (!context.mounted) return true;
    final report = outcome.report;
    showMessage(
      context,
      describeSyncReport(report),
      kind: report.status == SyncStatus.noChanges
          ? MessageKind.info
          : MessageKind.success,
    );
    final skipped = describeSkippedRecords(report);
    if (skipped != null) {
      showMessage(context, skipped, kind: MessageKind.warning);
    }
    return true;
  } catch (e) {
    if (!context.mounted) return false;
    if (isSyncBusyError(e)) {
      showMessage(context, '已有同步正在进行，请稍后再试');
    } else {
      showError(context, failurePrefix, e);
    }
    return false;
  }
}

/// 标题栏的同步按钮
class SyncButton extends StatefulWidget {
  const SyncButton({super.key});

  @override
  State<SyncButton> createState() => _SyncButtonState();
}

class _SyncButtonState extends State<SyncButton>
    with SingleTickerProviderStateMixin {
  late final AnimationController _spin = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 900),
  );
  bool _wasSyncing = false;

  @override
  void dispose() {
    _spin.dispose();
    super.dispose();
  }

  void _syncAnimation(bool syncing) {
    if (syncing == _wasSyncing) return;
    _wasSyncing = syncing;
    if (syncing) {
      _spin.repeat();
    } else if (_spin.isAnimating || _spin.value > 0) {
      final remaining = (1.0 - _spin.value).clamp(0.05, 1.0);
      final ms = (remaining * 700).round().clamp(120, 700);
      _spin
          .animateTo(
            1.0,
            duration: Duration(milliseconds: ms),
            curve: Curves.easeOutCubic,
          )
          .then((_) {
            if (mounted && !_wasSyncing) _spin.reset();
          });
    }
  }

  @override
  Widget build(BuildContext context) {
    final syncing = context.select<AppState, bool>((s) => s.syncing);
    _syncAnimation(syncing);
    return IconButton(
      tooltip: syncing ? '同步中' : '同步',
      onPressed: syncing
          ? null
          : () {
              HapticFeedback.lightImpact();
              runSyncWithFeedback(context, SyncKind.manual);
            },
      icon: RotationTransition(
        turns: _spin,
        child: EpIcon(Ep.refresh, color: syncing ? kPrimary : null),
      ),
    );
  }
}
