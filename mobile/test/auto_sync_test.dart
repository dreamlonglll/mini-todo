// 自动同步（AutoSyncController）与两个 isolate 的协调（isolate_bridge）。时间都用很短的真实间隔。

import 'dart:async';
import 'dart:isolate';
import 'dart:ui' show IsolateNameServer;

import 'package:flutter_test/flutter_test.dart';
import 'package:mini_todo/data/model_ext.dart';
import 'package:mini_todo/data/repository.dart';
import 'package:mini_todo/services/auto_sync.dart';
import 'package:mini_todo/services/isolate_bridge.dart';
import 'package:mini_todo/state/app_state.dart';

import 'support/fake_repository.dart';

Future<void> wait(int ms) => Future<void>.delayed(Duration(milliseconds: ms));

void main() {
  late FakeRepository repo;
  late AppState state;
  late FakeBackground background;
  late List<String> errors;
  final controllers = <AutoSyncController>[];

  void enable({bool on = true, int interval = 15, String? url}) {
    repo.syncSettings = repo.syncSettings.copyWith(
      webdavUrl: url ?? 'https://dav.example.com/mini-todo/',
      autoSync: on,
      syncInterval: interval,
    );
  }

  AutoSyncController make({
    Duration debounce = const Duration(milliseconds: 30),
    Duration maxDelay = const Duration(milliseconds: 200),
    Duration resumeThrottle = const Duration(seconds: 30),
    Duration busyRetry = const Duration(milliseconds: 30),
    Duration Function(int minutes)? intervalOf,
  }) {
    final c = AutoSyncController(
      state: state,
      background: background,
      debounce: debounce,
      maxDelay: maxDelay,
      resumeThrottle: resumeThrottle,
      busyRetry: busyRetry,
      // 默认把间隔拉得很长：只测其它时机
      intervalOf: intervalOf ?? (m) => Duration(hours: m),
    );
    controllers.add(c);
    state.onLocalWrite = c.notifyLocalChange;
    return c;
  }

  setUp(() async {
    repo = FakeRepository(todos: [makeTodo(1, '买牛奶')]);
    state = AppState(repo);
    await state.init();
    background = FakeBackground();
    errors = [];
    state.errors.listen(errors.add);
  });

  tearDown(() {
    for (final c in controllers) {
      c.dispose();
    }
    controllers.clear();
    state.dispose();
  });

  test('间隔：0 按 15、最少 1 分钟；后台最短 15 分钟；开关打开且有服务器才生效', () {
    expect(autoSyncIntervalMinutes(0), 15);
    expect(autoSyncIntervalMinutes(-5), 1);
    expect(autoSyncIntervalMinutes(30), 30);
    expect(backgroundSyncFrequency(5), const Duration(minutes: 15));
    expect(backgroundSyncFrequency(60), const Duration(minutes: 60));
    enable();
    expect(autoSyncEnabled(repo.syncSettings), isTrue);
    enable(url: '  ');
    expect(autoSyncEnabled(repo.syncSettings), isFalse);
    enable(on: false);
    expect(autoSyncEnabled(repo.syncSettings), isFalse);
  });

  test('没开：启动不同步、取消后台任务，修改后也不同步', () async {
    final c = make();
    await c.start();
    expect(c.enabled, isFalse);
    await state.toggleCompleted(1);
    await wait(80);
    expect(repo.syncKinds, isEmpty);
    expect(background.calls, ['cancel']);
  });

  test('开着：启动时同步一次（auto），后台任务按 max(15, 间隔) 登记', () async {
    enable(interval: 5);
    final c = make();
    await c.start();
    await wait(10);
    expect(c.enabled, isTrue);
    expect(repo.syncKinds, [SyncKind.auto]);
    expect(background.calls, ['schedule 15']);
  });

  test('本地修改：去抖后同步一次；一直在改时最多等 maxDelay', () async {
    enable();
    final c = make(
      debounce: const Duration(milliseconds: 40),
      maxDelay: const Duration(milliseconds: 120),
    );
    await c.start();
    await wait(10);
    repo.syncKinds.clear();

    // 连改三下：只同步一次
    for (var i = 0; i < 3; i++) {
      await state.toggleCompleted(1);
      await wait(10);
    }
    expect(repo.syncKinds, isEmpty);
    expect(c.hasPendingChanges, isTrue);
    await wait(80);
    expect(repo.syncKinds, [SyncKind.auto]);
    expect(c.hasPendingChanges, isFalse);

    // 每 20ms 改一次、持续 300ms：最多等 120ms 就同步
    repo.syncKinds.clear();
    final watch = Stopwatch()..start();
    Duration? firstSync;
    while (watch.elapsedMilliseconds < 300) {
      c.notifyLocalChange();
      await wait(20);
      if (firstSync == null && repo.syncKinds.isNotEmpty) {
        firstSync = watch.elapsed;
      }
    }
    expect(firstSync, isNotNull);
    expect(firstSync!.inMilliseconds, lessThan(200));
    expect(repo.syncKinds.length, greaterThanOrEqualTo(2));
  });

  test('离开前台：有没同步的修改立即同步，没有就不同步', () async {
    enable();
    final c = make(debounce: const Duration(seconds: 10));
    await c.start();
    await wait(10);
    repo.syncKinds.clear();

    c.setForeground(false);
    await wait(10);
    expect(repo.syncKinds, isEmpty);

    c.setForeground(true);
    c.notifyLocalChange();
    c.setForeground(false);
    await wait(10);
    expect(repo.syncKinds, [SyncKind.auto]);
    expect(c.hasPendingChanges, isFalse);
  });

  test('回到前台：距上次自动同步不到 resumeThrottle 不同步；超过了、或有没同步的修改时同步', () async {
    enable();
    var c = make();
    await c.start();
    await wait(10);
    repo.syncKinds.clear();
    c.setForeground(false);
    c.setForeground(true);
    await wait(10);
    expect(repo.syncKinds, isEmpty);

    c.dispose();
    c = make(resumeThrottle: Duration.zero);
    await c.start();
    await wait(10);
    repo.syncKinds.clear();
    c.setForeground(false);
    c.setForeground(true);
    await wait(10);
    expect(repo.syncKinds, [SyncKind.auto]);
  });

  test('前台按间隔定时同步，后台时停', () async {
    enable();
    final c = make(intervalOf: (_) => const Duration(milliseconds: 40));
    await c.start();
    await wait(130);
    // 启动一次 + 定时至少两次
    expect(repo.syncKinds.length, greaterThanOrEqualTo(3));
    c.setForeground(false);
    await wait(10);
    final count = repo.syncKinds.length;
    await wait(130);
    expect(repo.syncKinds.length, count);
  });

  test('失败段只提示一次，成功后复位；"同步正在进行中"不算失败；不在前台不提示', () async {
    enable();
    final c = make(resumeThrottle: Duration.zero);
    repo.failures['runSync'] = '网络连接失败';
    await c.start();
    await wait(10);
    expect(errors, ['自动同步失败：网络连接失败']);
    expect(state.lastSyncError, '网络连接失败');

    // 同一个失败段：不再提示
    repo.failures['runSync'] = '网络连接失败';
    c.setForeground(false);
    c.setForeground(true);
    await wait(10);
    expect(errors, hasLength(1));

    // 成功后复位，再失败又提示
    c.setForeground(false);
    c.setForeground(true);
    await wait(10);
    repo.failures['runSync'] = '认证失败';
    c.setForeground(false);
    c.setForeground(true);
    await wait(10);
    expect(errors, ['自动同步失败：网络连接失败', '自动同步失败：认证失败']);

    // 忙：不提示
    repo.failures['runSync'] = '同步正在进行中';
    c.setForeground(false);
    c.setForeground(true);
    await wait(10);
    expect(errors, hasLength(2));

    // 不在前台：失败不提示（离开前台时推送修改失败）
    c.setForeground(true);
    await wait(10); // 先成功一次，复位失败段
    c.notifyLocalChange();
    repo.failures['runSync'] = '网络连接失败';
    c.setForeground(false);
    await wait(10);
    expect(errors, hasLength(2));
    // 修改没推上去：还记着，回到前台时同步
    expect(c.hasPendingChanges, isTrue);
  });

  test('手动同步在进行：这一轮跳过；有没同步的修改时稍后重试', () async {
    enable();
    final c = make(busyRetry: const Duration(milliseconds: 30));
    await c.start();
    await wait(10);
    repo.syncKinds.clear();

    final gate = repo.syncGate = Completer<void>();
    final manual = state.runSync(SyncKind.manual);
    await wait(5);
    expect(state.syncing, isTrue);
    c.notifyLocalChange();
    await wait(50); // 去抖到期：手动同步还在 → 跳过，记着修改
    expect(repo.syncKinds, [SyncKind.manual]);
    expect(c.hasPendingChanges, isTrue);

    repo.syncGate = null;
    gate.complete();
    await manual;
    await wait(50);
    expect(repo.syncKinds, [SyncKind.manual, SyncKind.auto]);
    expect(c.hasPendingChanges, isFalse);
  });

  test('在途时又来的触发合并成一次补跑', () async {
    enable();
    final c = make(debounce: Duration.zero);
    final gate = repo.syncGate = Completer<void>();
    unawaited(c.start());
    await wait(10);
    expect(repo.syncKinds, [SyncKind.auto]);
    c.notifyLocalChange();
    await wait(5);
    c.notifyLocalChange();
    await wait(5);
    repo.syncGate = null;
    gate.complete();
    await wait(20);
    expect(repo.syncKinds, [SyncKind.auto, SyncKind.auto]);
  });

  test('设置变了：刚打开时立即同步并登记后台任务，关掉时取消、不再定时', () async {
    final c = make(intervalOf: (_) => const Duration(milliseconds: 30));
    await c.start();
    expect(repo.syncKinds, isEmpty);

    enable(interval: 30);
    await c.reload();
    await wait(10);
    expect(repo.syncKinds, [SyncKind.auto]);
    expect(background.calls, ['cancel', 'schedule 30']);

    // 只改间隔：不立即同步
    enable(interval: 60);
    await c.reload();
    await wait(5);
    expect(background.calls.last, 'schedule 60');

    enable(on: false);
    await c.reload();
    final count = repo.syncKinds.length;
    await wait(100);
    expect(repo.syncKinds.length, count);
    expect(background.calls.last, 'cancel');
  });

  test('后台任务转来的同步：等在途的那次结束后再同步一次', () async {
    enable();
    final c = make();
    await c.start();
    await wait(10);
    repo.syncKinds.clear();
    c.setForeground(false);

    final gate = repo.syncGate = Completer<void>();
    c.notifyLocalChange();
    await wait(50); // 去抖到期：同步开始、卡在 gate
    expect(repo.syncKinds, [SyncKind.auto]);
    var done = false;
    unawaited(c.syncFromBackground().then((_) => done = true));
    await wait(10);
    expect(done, isFalse);
    repo.syncGate = null;
    gate.complete();
    await wait(20);
    expect(done, isTrue);
    expect(repo.syncKinds, [SyncKind.auto, SyncKind.auto]);
  });

  group('isolate 协调', () {
    var n = 0;
    late String mainName;
    late String workerName;

    setUp(() {
      n++;
      mainName = 'test.main.$n';
      workerName = 'test.worker.$n';
    });

    tearDown(() {
      IsolateNameServer.removePortNameMapping(mainName);
      IsolateNameServer.removePortNameMapping(workerName);
    });

    WorkerIsolateBridge worker() =>
        WorkerIsolateBridge(portName: workerName, mainPortName: mainName);

    test('没有界面：none', () async {
      final w = worker()..attach();
      expect(await w.askMain(), BridgeReply.none);
      w.detach();
      expect(IsolateNameServer.lookupPortByName(workerName), isNull);
    });

    test('界面在前台：foreground，不转交；不在前台：转交，做完 done', () async {
      var foreground = true;
      var synced = 0;
      final main = MainIsolateBridge(
        isForeground: () => foreground,
        onBackgroundSync: () async {
          await wait(20);
          synced++;
        },
        portName: mainName,
        workerPortName: workerName,
      )..attach();
      final w = worker()..attach();
      expect(await w.askMain(), BridgeReply.foreground);
      expect(synced, 0);
      foreground = false;
      expect(await w.askMain(), BridgeReply.done);
      expect(synced, 1);
      w.detach();
      main.detach();
    });

    test('转交的工作超时：timeout', () async {
      final main = MainIsolateBridge(
        isForeground: () => false,
        onBackgroundSync: () => wait(200),
        portName: mainName,
        workerPortName: workerName,
      )..attach();
      final w = worker()..attach();
      expect(
        await w.askMain(timeout: const Duration(milliseconds: 30)),
        BridgeReply.timeout,
      );
      w.detach();
      main.detach();
    });

    test('死的登记（没有回音）：等 ack 超时当作不在', () async {
      final dead = ReceivePort(); // 登记了但没人回话
      IsolateNameServer.registerPortWithName(dead.sendPort, mainName);
      final w = worker()..attach();
      expect(
        await w.askMain(ackTimeout: const Duration(milliseconds: 30)),
        BridgeReply.none,
      );
      w.detach();
      dead.close();
    });

    test('界面启动时后台任务在跑：等它结束；没在跑立即返回', () async {
      final main = MainIsolateBridge(
        isForeground: () => true,
        onBackgroundSync: () async {},
        portName: mainName,
        workerPortName: workerName,
      );
      final watch = Stopwatch()..start();
      await main.waitForWorker();
      expect(watch.elapsedMilliseconds, lessThan(500));

      final w = worker()..attach();
      var waited = false;
      final waiting = main.waitForWorker().then((_) => waited = true);
      await wait(30);
      expect(waited, isFalse);
      w.detach();
      await waiting;
      expect(waited, isTrue);
    });

    test('重新登记替换旧的；只有登记者自己删除登记', () async {
      final a = worker()..attach();
      final b = worker()..attach(); // 替换 a 的登记
      a.detach(); // a 不再是登记者：不删 b 的
      expect(IsolateNameServer.lookupPortByName(workerName), isNotNull);
      b.detach();
      expect(IsolateNameServer.lookupPortByName(workerName), isNull);
    });
  });
}
