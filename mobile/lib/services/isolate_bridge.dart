// App 进程里两个 Dart isolate 的协调：界面（main.dart 起的主 isolate）与 WorkManager 的后台任务（插件为每次任务新建一个
// FlutterEngine = 同一个进程里的另一个 isolate）。两边共用 Rust 侧同一个数据库与同步锁（进程级单例），但提醒的排程记录
// （reminder_store）只能有一方在改，否则会重复排、重复补弹。
//
// 约定（IsolateNameServer 是整个进程共享的端口登记表；请求 = 发一个 SendPort 过去，对方用它回话）：
// - 主 isolate 登记 [kMainPortName]。后台任务开始时问它：在前台 → 回 `foreground`（后台任务什么都不做，前台的自动同步负责）；
//   不在前台 → 回 `ack`，同步并重排提醒后回 `done`
// - 后台任务也登记 [kWorkerPortName]（在问主 isolate 之前登记，不留空档）。主 isolate 启动时先问它：在跑 → 回 `ack`、
//   结束时回 `done`；主 isolate 等它结束才开始排提醒
// - 登记可能是死的（那个 isolate 已经没了：从最近任务划掉后 Activity 销毁、进程还在）：发过去没有回音，等 ack 超时就当作不在。
//   只有登记者自己删除自己的登记（重新登记前先删掉同名的旧登记）

import 'dart:async';
import 'dart:isolate';
import 'dart:ui' show IsolateNameServer;

import 'package:flutter/foundation.dart';

const String kMainPortName = 'mini_todo.main';
const String kWorkerPortName = 'mini_todo.background_sync';

const String _replyForeground = 'foreground';
const String _replyAck = 'ack';
const String _replyDone = 'done';

/// 问另一个 isolate 的结果
enum BridgeReply {
  /// 没有登记，或者登记是死的（没有回音）
  none,

  /// 对方（主 isolate）在前台
  foreground,

  /// 对方做完了
  done,

  /// 对方回了 ack，但在时限内没做完
  timeout,
}

ReceivePort _register(String name) {
  final port = ReceivePort();
  IsolateNameServer.removePortNameMapping(name);
  IsolateNameServer.registerPortWithName(port.sendPort, name);
  return port;
}

void _unregister(String name, ReceivePort port) {
  if (IsolateNameServer.lookupPortByName(name) == port.sendPort) {
    IsolateNameServer.removePortNameMapping(name);
  }
  port.close();
}

Future<bool> _next(StreamIterator<Object?> events, Duration timeout) =>
    events.moveNext().timeout(timeout, onTimeout: () => false);

/// 向 [name] 登记的端口发请求：先等 ack / foreground（[ackTimeout]），是 ack 再等 done（[timeout]）
Future<BridgeReply> _ask(
  String name, {
  required Duration ackTimeout,
  required Duration timeout,
}) async {
  final target = IsolateNameServer.lookupPortByName(name);
  if (target == null) return BridgeReply.none;
  final reply = ReceivePort();
  final events = StreamIterator<Object?>(reply);
  try {
    target.send(reply.sendPort);
    if (!await _next(events, ackTimeout)) return BridgeReply.none;
    switch (events.current) {
      case _replyForeground:
        return BridgeReply.foreground;
      case _replyAck:
        break;
      default:
        return BridgeReply.none;
    }
    return await _next(events, timeout) && events.current == _replyDone
        ? BridgeReply.done
        : BridgeReply.timeout;
  } finally {
    await events.cancel();
    reply.close();
  }
}

/// 主 isolate 一侧
class MainIsolateBridge {
  MainIsolateBridge({
    required this.isForeground,
    required this.onBackgroundSync,
    this.portName = kMainPortName,
    this.workerPortName = kWorkerPortName,
  });

  /// 界面当前是否在前台
  final bool Function() isForeground;

  /// 后台任务转来的工作：同步并重排提醒（出错自己处理）
  final Future<void> Function() onBackgroundSync;

  final String portName;
  final String workerPortName;

  ReceivePort? _port;

  /// 登记，开始接受后台任务的请求
  void attach() {
    if (_port != null) return;
    final port = _port = _register(portName);
    port.listen((message) {
      if (message is! SendPort) return;
      if (isForeground()) {
        message.send(_replyForeground);
        return;
      }
      message.send(_replyAck);
      unawaited(() async {
        try {
          await onBackgroundSync();
        } catch (e) {
          debugPrint('[sync] 后台任务转来的同步出错：$e');
        }
        message.send(_replyDone);
      }());
    });
  }

  /// 后台任务正在跑（例如 App 进程是被它拉起的）：等它结束（最多 [timeout]）；没在跑立即返回
  Future<void> waitForWorker({
    Duration ackTimeout = const Duration(seconds: 1),
    Duration timeout = const Duration(minutes: 2),
  }) async {
    final watch = Stopwatch()..start();
    final reply = await _ask(
      workerPortName,
      ackTimeout: ackTimeout,
      timeout: timeout,
    );
    if (reply == BridgeReply.done || reply == BridgeReply.timeout) {
      debugPrint(
        '[sync] 启动时后台同步正在进行，等了 ${watch.elapsedMilliseconds} ms'
        '${reply == BridgeReply.timeout ? '（超时，不再等）' : ''}',
      );
    }
  }

  void detach() {
    final port = _port;
    if (port == null) return;
    _port = null;
    _unregister(portName, port);
  }
}

/// 后台任务一侧
class WorkerIsolateBridge {
  WorkerIsolateBridge({
    this.portName = kWorkerPortName,
    this.mainPortName = kMainPortName,
  });

  final String portName;
  final String mainPortName;

  ReceivePort? _port;
  final List<SendPort> _waiters = [];

  /// 登记"后台任务在跑"（主 isolate 启动时会等它结束）
  void attach() {
    if (_port != null) return;
    final port = _port = _register(portName);
    port.listen((message) {
      if (message is! SendPort) return;
      message.send(_replyAck);
      _waiters.add(message);
    });
  }

  /// 问主 isolate：在前台 → [BridgeReply.foreground]；在后台 → 交给它做，做完 [BridgeReply.done]；不在 → [BridgeReply.none]
  Future<BridgeReply> askMain({
    Duration ackTimeout = const Duration(seconds: 2),
    Duration timeout = const Duration(minutes: 3),
  }) => _ask(mainPortName, ackTimeout: ackTimeout, timeout: timeout);

  /// 结束：通知在等的主 isolate，删除登记
  void detach() {
    final port = _port;
    if (port == null) return;
    _port = null;
    for (final waiter in _waiters) {
      waiter.send(_replyDone);
    }
    _waiters.clear();
    _unregister(portName, port);
  }
}
