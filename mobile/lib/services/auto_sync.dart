// 自动同步（PC `services/auto_sync.rs` 的手机版，多了手机特有的时机）：
//
// - 前台：启动时、回到前台时（距上次自动同步不到 [AutoSyncController.resumeThrottle] 不再同步）各同步一次，之后每
//   `max(1, syncInterval || 15)` 分钟一次（同 PC）
// - 本地写操作（[AppState.onLocalWrite]）：去抖 3 秒（第一次修改后最多 15 秒）同步一次，尽快把手机上的修改推给其它设备；
//   离开前台时还有没同步的修改 → 立即同步（之后进程随时可能被系统冻结 / 杀掉）
// - 后台：WorkManager 周期任务（需要联网，`max(15, 间隔)` 分钟，系统可能推迟），开 / 关随设置走 [BackgroundSyncScheduler]，
//   任务本身见 background_sync.dart；App 进程还在、界面不在前台时任务转给这里的 [AutoSyncController.syncFromBackground]
// - 一律 `SyncKind.auto`（core 每第 10 轮无条件 GET 一次）；已有同步在进行（手动同步、覆盖操作、后台任务）时这一轮跳过，
//   有没同步的修改就过一会儿再试
// - 失败段只提示一次（`自动同步失败：…`，同 PC），成功后复位；"同步正在进行中"不算失败；不在前台时不提示
// - 设置页改了自动同步 / 间隔 / 服务器后调 [AutoSyncController.reload]
//
// 自动同步的开关与间隔是本机设置（core 的 `webdav_auto_sync` / `webdav_sync_interval`，不随同步传播），与 PC 同一组键。

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';

import '../data/repository.dart';
import '../logic/todo_logic.dart';
import '../state/app_state.dart';

/// 同步间隔选项（分钟，与 PC 设置页一致）
const List<int> kSyncIntervals = [5, 10, 15, 30, 60];

/// 前台自动同步的间隔（分钟）：`max(1, syncInterval || 15)`（同 PC `auto_sync::interval_minutes`）
int autoSyncIntervalMinutes(int syncInterval) =>
    math.max(1, syncInterval == 0 ? 15 : syncInterval);

/// 后台周期任务的间隔：WorkManager 的周期任务最短 15 分钟
Duration backgroundSyncFrequency(int syncInterval) =>
    Duration(minutes: math.max(15, autoSyncIntervalMinutes(syncInterval)));

/// 自动同步是否生效：开关打开、并且配置了服务器
bool autoSyncEnabled(SyncSettings settings) =>
    settings.autoSync && settings.webdavUrl.trim().isNotEmpty;

/// 后台周期同步的注册（Android 上是 WorkManager；测试里给假的）
abstract class BackgroundSyncScheduler {
  /// 开启后台周期同步，或按新的间隔更新
  Future<void> schedule(Duration frequency);

  /// 关闭后台周期同步
  Future<void> cancel();
}

class AutoSyncController {
  AutoSyncController({
    required this.state,
    this.background,
    this.debounce = const Duration(seconds: 3),
    this.maxDelay = const Duration(seconds: 15),
    this.resumeThrottle = const Duration(seconds: 30),
    this.busyRetry = const Duration(seconds: 5),
    Duration Function(int minutes)? intervalOf,
    DateTime Function()? clock,
  }) : _intervalOf = intervalOf ?? ((m) => Duration(minutes: m)),
       _clock = clock ?? DateTime.now;

  final AppState state;
  final BackgroundSyncScheduler? background;

  /// 本地修改后等多久同步（期间再改重新计时）
  final Duration debounce;

  /// 第一次修改后最多等多久（一直在改也要同步）
  final Duration maxDelay;

  /// 回到前台时，距上次自动同步不到这么久就不再同步（来回切换 App 不反复请求）
  final Duration resumeThrottle;

  /// 同步正忙、又有没同步的修改时，多久后再试
  final Duration busyRetry;

  final Duration Function(int minutes) _intervalOf;
  final DateTime Function() _clock;

  bool _enabled = false;
  Duration _interval = const Duration(minutes: 15);
  bool _foreground = true;
  bool _disposed = false;
  int _settingsSeq = 0;
  Timer? _periodic;

  /// 去抖 / 忙时重试的定时器
  Timer? _pending;

  /// 第一次没同步的本地修改的时刻（没有 = null）
  DateTime? _dirtySince;

  /// 上次自动同步开始的时刻
  DateTime? _lastRun;

  /// 当前处于失败段（只提示第一次）
  bool _failing = false;

  Future<void>? _inFlight;
  bool _rerun = false;

  /// 后台任务的开 / 关串行执行（连续改设置时按顺序生效）
  Future<void> _backgroundChain = Future<void>.value();

  /// 自动同步是否生效（开关打开且配了服务器）
  bool get enabled => _enabled;

  /// 有没同步的本地修改（测试用）
  @visibleForTesting
  bool get hasPendingChanges => _dirtySince != null;

  /// 启动：读设置，开着时立即同步一次
  Future<void> start() => reload(syncNow: true);

  /// 同步设置变了（设置页保存后）：重新读取，按新的开关 / 间隔重建定时器与后台任务；刚打开时立即同步一次
  Future<void> reload({bool syncNow = false}) async {
    final seq = ++_settingsSeq;
    final SyncSettings settings;
    try {
      settings = await state.repo.getSyncSettings();
    } catch (e) {
      debugPrint('[sync] 读取同步设置失败，自动同步未启动：$e');
      return;
    }
    if (seq != _settingsSeq || _disposed) return;
    final wasEnabled = _enabled;
    _enabled = autoSyncEnabled(settings);
    _interval = _intervalOf(autoSyncIntervalMinutes(settings.syncInterval));
    _applyBackground(settings);
    _restartPeriodic();
    if (!_enabled) {
      _pending?.cancel();
      _pending = null;
      _dirtySince = null;
      if (wasEnabled) debugPrint('[sync] 自动同步已关闭');
      return;
    }
    if (!wasEnabled) {
      debugPrint('[sync] 自动同步每 ${_interval.inMinutes} 分钟一次（前台）');
    }
    if (_foreground && (syncNow || !wasEnabled)) _trigger();
  }

  void _applyBackground(SyncSettings settings) {
    final scheduler = background;
    if (scheduler == null) return;
    final enabled = autoSyncEnabled(settings);
    final frequency = backgroundSyncFrequency(settings.syncInterval);
    _backgroundChain = _backgroundChain.then((_) async {
      try {
        if (enabled) {
          await scheduler.schedule(frequency);
        } else {
          await scheduler.cancel();
        }
      } catch (e) {
        debugPrint('[sync] ${enabled ? '开启' : '关闭'}后台同步失败：$e');
      }
    });
  }

  /// App 进入 / 离开前台
  void setForeground(bool foreground) {
    if (_disposed || foreground == _foreground) return;
    _foreground = foreground;
    _restartPeriodic();
    if (!_enabled) return;
    if (foreground) {
      final last = _lastRun;
      if (_dirtySince != null ||
          last == null ||
          _clock().difference(last) >= resumeThrottle) {
        _trigger();
      }
    } else if (_dirtySince != null) {
      // 离开前台：立即推送没同步的修改
      _pending?.cancel();
      _pending = null;
      _trigger();
    }
  }

  /// 本地写操作（参与同步的数据）之后调用：去抖后同步
  void notifyLocalChange() {
    if (_disposed || !_enabled) return;
    final now = _clock();
    final since = _dirtySince ??= now;
    final left = maxDelay - now.difference(since);
    final wait = left < debounce
        ? (left.isNegative ? Duration.zero : left)
        : debounce;
    _pending?.cancel();
    _pending = Timer(wait, _trigger);
  }

  /// 后台任务转来的同步（App 进程还在、界面不在前台）：等在途的那次结束后再同步一次；不提示
  Future<void> syncFromBackground() async {
    if (_disposed || !_enabled) return;
    final inFlight = _inFlight;
    if (inFlight != null) await inFlight;
    await _run();
  }

  void _restartPeriodic() {
    _periodic?.cancel();
    _periodic = null;
    if (!_enabled || !_foreground || _disposed) return;
    _periodic = Timer.periodic(_interval, (_) => _trigger());
  }

  void _trigger() => unawaited(_run());

  /// 执行一次自动同步（单飞：在途时只记一次补跑，返回在途的那次）
  Future<void> _run() {
    final inFlight = _inFlight;
    if (inFlight != null) {
      _rerun = true;
      return inFlight;
    }
    final run = _inFlight = () async {
      try {
        do {
          _rerun = false;
          await _once();
        } while (_rerun && _enabled && !_disposed);
      } finally {
        _inFlight = null;
      }
    }();
    return run;
  }

  Future<void> _once() async {
    if (!_enabled || _disposed) return;
    _pending?.cancel();
    _pending = null;
    final dirtySince = _dirtySince;
    _dirtySince = null;
    _lastRun = _clock();
    if (state.syncing) {
      // 手动同步 / 覆盖操作在进行：这一轮跳过
      _retryLater(dirtySince);
      return;
    }
    try {
      final outcome = await state.runSync(SyncKind.auto);
      _failing = false;
      debugPrint('[sync] 自动同步完成：${describeSyncReport(outcome.report)}');
    } catch (e) {
      if (isSyncBusyError(e)) {
        // 后台任务（或别的入口）正在同步
        _retryLater(dirtySince);
        return;
      }
      debugPrint('[sync] 自动同步失败：${errorDetail(e)}');
      // 修改还没推上去：回到前台 / 离开前台时照样要同步（不在这里重试，网络不通时不反复请求）
      if (dirtySince != null) _dirtySince ??= dirtySince;
      if (!_failing) {
        _failing = true;
        if (_foreground && !_disposed) {
          state.reportError(errorText('自动同步失败', e));
        }
      }
    }
  }

  /// 同步正忙：有没同步的修改时过一会儿再试
  void _retryLater(DateTime? dirtySince) {
    if (dirtySince == null || _disposed) return;
    _dirtySince ??= dirtySince;
    _pending?.cancel();
    _pending = Timer(busyRetry, _trigger);
  }

  void dispose() {
    _disposed = true;
    _periodic?.cancel();
    _pending?.cancel();
  }
}
