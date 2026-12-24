// ReminderScheduler：结算 + 重排、通知 id 分配、点通知、权限。用假的通知平台、内存记录，以及一个按 core 语义简化的
// 提醒模型（每条提醒一串触发时刻；结算时到点的：系统弹过 → 静默推进，否则返回补弹并推进）。

import 'package:flutter_test/flutter_test.dart';
import 'package:mini_todo/data/repository.dart';
import 'package:mini_todo/logic/datetime.dart';
import 'package:mini_todo/services/reminder_scheduler.dart';
import 'package:mini_todo/services/reminder_store.dart';

import 'support/fake_notifications.dart';
import 'support/fake_repository.dart';

/// 一条提醒：一串触发时刻（非重复只有一个），`index` = 当前这一次
class _Row {
  _Row(this.todoId, this.title, this.fires);

  final int todoId;
  String title;
  String body = '待办事项提醒';
  final List<DateTime> fires;
  int index = 0;
  bool notified = false;

  DateTime? get current =>
      notified || index >= fires.length ? null : fires[index];
}

/// 按 core 语义简化的提醒模型
class _ModelRepository extends FakeRepository {
  _ModelRepository(this.clock);

  final DateTime Function() clock;
  final List<_Row> rows = [];
  final List<List<ShownReminder>> settled = [];

  /// 下一次读取接下来的提醒时抛错
  bool failNext = false;

  _Row add(int todoId, String title, List<DateTime> fires) {
    final row = _Row(todoId, title, fires);
    rows.add(row);
    return row;
  }

  @override
  Future<List<UpcomingReminder>> upcomingReminders(
    int withinDays,
    int limit,
  ) async {
    if (failNext) {
      failNext = false;
      throw '数据库忙';
    }
    final now = clock();
    final until = now.add(Duration(days: withinDays));
    final out = <UpcomingReminder>[];
    for (final r in rows) {
      if (r.notified) continue;
      for (final f in r.fires.skip(r.index)) {
        if (f.isAfter(now) && !f.isAfter(until)) {
          out.add(
            UpcomingReminder(
              todoId: r.todoId,
              title: r.title,
              body: r.body,
              fireAt: formatCanonical(f),
            ),
          );
        }
      }
    }
    out.sort((a, b) {
      final c = a.fireAt.compareTo(b.fireAt);
      return c != 0 ? c : a.todoId.compareTo(b.todoId);
    });
    return out.take(limit).toList();
  }

  @override
  Future<List<UpcomingReminder>> settleDueReminders(
    List<ShownReminder> shown,
  ) async {
    settled.add(shown);
    final now = clock();
    final out = <UpcomingReminder>[];
    for (final r in rows) {
      final current = r.current;
      if (current == null || current.isAfter(now)) continue;
      final key = formatCanonical(current);
      if (!shown.any((s) => s.todoId == r.todoId && s.fireAt == key)) {
        out.add(
          UpcomingReminder(
            todoId: r.todoId,
            title: r.title,
            body: r.body,
            fireAt: key,
          ),
        );
      }
      // 推进：重复 → 下一个在 now 之后的，否则已通知
      while (r.index < r.fires.length && !r.fires[r.index].isAfter(now)) {
        r.index++;
      }
      if (r.index >= r.fires.length) r.notified = true;
    }
    return out;
  }
}

void main() {
  late DateTime now;
  late _ModelRepository repo;
  late FakeNotificationPlatform platform;
  late MemoryReminderStore store;

  ReminderScheduler make({
    Duration debounce = const Duration(milliseconds: 10),
    Duration tick = const Duration(minutes: 1),
    bool rearmOnStart = true,
  }) => ReminderScheduler(
    repo: repo,
    platform: platform,
    store: store,
    clock: () => now,
    debounce: debounce,
    foregroundTick: tick,
    rearmOnStart: rearmOnStart,
  );

  setUp(() {
    now = DateTime(2026, 11, 29, 9, 0);
    repo = _ModelRepository(() => now);
    platform = FakeNotificationPlatform();
    store = MemoryReminderStore();
  });

  test('排上接下来的提醒：自己分配 32 位通知 id，payload 带待办 id，记住映射；没变化时不重排', () async {
    const bigId = 1764380000000123; // 时间型 id，超过 32 位
    repo.add(bigId, '买牛奶', [now.add(const Duration(hours: 1))]);
    repo.add(2, '吃药', [
      now.add(const Duration(hours: 2)),
      now.add(const Duration(days: 1, hours: 2)),
    ]);
    final scheduler = make();
    await scheduler.start();

    expect(platform.pending.length, 3);
    final ids = platform.pending.keys.toList();
    expect(ids.toSet().length, 3);
    expect(ids.every((id) => id > 0 && id <= 0x7fffffff), isTrue);
    final milk = platform.pending.values.singleWhere((p) => p.title == '买牛奶');
    expect(milk.payload, 'todo:$bigId');
    expect(milk.at, DateTime(2026, 11, 29, 10, 0));
    expect(milk.exact, isTrue);
    expect(milk.body, '待办事项提醒');
    expect(store.data.entries.map((e) => e.todoId), [bigId, 2, 2]);
    expect(store.data.entries.first.fireAt, '2026-11-29 10:00:00');

    await scheduler.refresh();
    expect(platform.cancelled, isEmpty, reason: '没变化：不取消');
    expect(platform.pending.keys.toSet(), ids.toSet(), reason: '沿用原来的通知 id');
  });

  test('只重排变了的；系统已经弹出的通知不取消，结算时静默推进、不补弹', () async {
    final milk = repo.add(1, '买牛奶', [now.add(const Duration(minutes: 30))]);
    repo.add(2, '吃药', [
      now.add(const Duration(minutes: 10)),
      now.add(const Duration(days: 1, minutes: 10)),
    ]);
    final scheduler = make();
    await scheduler.start();
    final oldMilkId = platform.pending.values
        .singleWhere((p) => p.title == '买牛奶')
        .id;
    final firstPillId = platform.pending.values
        .firstWhere((p) => p.title == '吃药')
        .id;

    // 改了标题：旧的取消，新的排上
    milk.title = '买牛奶和面包';
    await scheduler.refresh();
    expect(platform.cancelled, [oldMilkId]);
    expect(platform.pending.values.map((p) => p.title), contains('买牛奶和面包'));
    expect(platform.pending.containsKey(firstPillId), isTrue, reason: '没变的保留');

    // 9:10 吃药的那次由系统弹出，之后回到 App
    now = DateTime(2026, 11, 29, 9, 15);
    platform.fire(now);
    expect(platform.fired.map((f) => f.id), [firstPillId]);
    platform.cancelled.clear();
    await scheduler.refresh();
    expect(repo.settled.last.map((s) => (s.todoId, s.fireAt)), [
      (2, '2026-11-29 09:10:00'),
    ]);
    expect(platform.shown, isEmpty, reason: '系统弹过的不补弹');
    expect(
      platform.cancelled,
      isNot(contains(firstPillId)),
      reason: '已显示的通知不能被取消',
    );
    expect(repo.rows[1].index, 1, reason: '重复提醒推进到明天');
    expect(store.data.entries.map((e) => e.fireAt), [
      '2026-11-29 09:30:00',
      '2026-11-30 09:10:00',
    ], reason: '弹过的从记录里去掉');

    // 再结算一次：不会把同一次当成"没弹过"补弹
    await scheduler.refresh();
    expect(repo.settled.last, isEmpty);
    expect(platform.shown, isEmpty);
  });

  test('没排过、触发时刻已过的（例如别的设备同步来的）立即补弹', () async {
    repo.add(7, '交房租', [now.subtract(const Duration(minutes: 10))]);
    final scheduler = make();
    await scheduler.start();
    expect(repo.settled.single, isEmpty);
    expect(platform.shown.single.title, '交房租');
    expect(platform.shown.single.payload, 'todo:7');
    expect(repo.rows.single.notified, isTrue);
    expect(platform.pending, isEmpty);

    await scheduler.refresh();
    expect(platform.shown.length, 1, reason: '不重复弹');
  });

  test('闹钟迟到（触发时刻已过、系统还挂着）：立即补弹，并取消那个还没响的闹钟', () async {
    repo.add(3, '开会', [now.add(const Duration(minutes: 1))]);
    final scheduler = make();
    await scheduler.start();
    final alarmId = platform.pending.keys.single;

    now = now.add(const Duration(minutes: 2)); // 非精确闹钟被系统推迟了，还没响
    await scheduler.refresh();
    expect(repo.settled.last, isEmpty, reason: '还挂着 = 没弹过');
    expect(platform.shown.single.title, '开会');
    expect(platform.cancelled, [alarmId]);
    expect(platform.pending, isEmpty);
  });

  // ---- 「强行停止」：系统闹钟被清空，插件的记录还在。另建一个调度器 = 重新打开 App（新进程）----

  test('强行停止后重新打开：把还没到点的重新排上，不变成两条', () async {
    repo.add(1, '买牛奶', [now.add(const Duration(hours: 1))]);
    repo.add(2, '吃药', [
      now.add(const Duration(hours: 2)),
      now.add(const Duration(days: 1, hours: 2)),
    ]);
    await make().start();
    final ids = platform.pending.keys.toSet();

    platform.forceStop();
    await make().start();
    expect(platform.alarms, ids, reason: '系统闹钟重新排上，沿用原来的通知 id');
    expect(platform.pending.keys.toSet(), ids);
    expect(platform.cancelled, isEmpty);
    expect(store.data.entries.map((e) => e.id).toSet(), ids);

    now = now.add(const Duration(days: 2));
    platform.fire(now);
    expect(platform.fired.map((f) => f.title), ['买牛奶', '吃药', '吃药']);
  });

  test('强行停止期间过点的补弹一次；之前系统弹过的不再弹、通知栏里的不动', () async {
    repo.add(1, '晨会', [now.add(const Duration(minutes: 5))]);
    repo.add(2, '吃药', [now.add(const Duration(minutes: 30))]);
    repo.add(3, '交房租', [now.add(const Duration(hours: 5))]);
    await make().start();

    now = now.add(const Duration(minutes: 5));
    platform.fire(now); // 晨会：系统按时弹出，还没打开过 App
    final meeting = platform.fired.single.id;
    platform.forceStop();
    now = now.add(const Duration(hours: 1)); // 吃药：到点时闹钟已经被清掉
    platform.fire(now);
    expect(platform.fired.map((f) => f.title), ['晨会']);

    final scheduler = make();
    await scheduler.start();
    await scheduler.refresh();
    expect(platform.shown.map((s) => s.title), ['吃药'], reason: '只补弹没弹过的，一次');
    expect(platform.tray, contains(meeting), reason: '通知栏里已经显示的不动');
    expect(platform.alarms.length, 1, reason: '还没到点的重新排上');

    now = now.add(const Duration(hours: 5));
    platform.fire(now);
    await scheduler.refresh();
    expect(platform.fired.map((f) => f.title), ['晨会', '交房租']);
    expect(platform.shown.length, 1);
  });

  test('只有第一次重排全部重新交给系统，之后仍是增量的', () async {
    final milk = repo.add(1, '买牛奶', [now.add(const Duration(hours: 1))]);
    repo.add(2, '吃药', [now.add(const Duration(hours: 2))]);
    await make().start();
    final [milkId, pillId] = [...platform.scheduleCalls];

    // 普通的冷启动（闹钟都还在）：按触发时刻先后各排一次，仍是同一条
    platform.scheduleCalls.clear();
    final scheduler = make();
    await scheduler.start();
    expect(platform.scheduleCalls, [milkId, pillId]);
    expect(platform.alarms, {milkId, pillId});

    platform.scheduleCalls.clear();
    await scheduler.refresh();
    expect(platform.scheduleCalls, isEmpty);
    milk.title = '买牛奶和面包';
    await scheduler.refresh();
    expect(platform.scheduleCalls.length, 1, reason: '只排变了的那条');
    expect(platform.cancelled, [milkId]);
  });

  for (final stopped in [false, true]) {
    test('马上就到点的不重新交给系统：'
        '${stopped ? '闹钟被清掉了，到点后补弹' : '闹钟还在，由它弹一次'}', () async {
      repo.add(1, '开会', [now.add(const Duration(minutes: 10))]);
      await make().start();
      platform.scheduleCalls.clear();
      if (stopped) platform.forceStop();

      now = now.add(const Duration(minutes: 9, seconds: 58));
      final scheduler = make();
      await scheduler.start();
      expect(platform.scheduleCalls, isEmpty);
      expect(platform.cancelled, isEmpty);

      now = now.add(const Duration(seconds: 3));
      platform.fire(now);
      await scheduler.refresh();
      expect(platform.fired.length, stopped ? 0 : 1);
      expect(platform.shown.length, stopped ? 1 : 0);
    });
  }

  test('后台任务里只做增量重排：已经排过的不重新交给系统', () async {
    repo.add(1, '买牛奶', [now.add(const Duration(hours: 1))]);
    await make().start();
    platform.scheduleCalls.clear();

    repo.add(2, '吃药', [now.add(const Duration(hours: 2))]); // 刚同步下来的
    await make(rearmOnStart: false).start();
    expect(platform.scheduleCalls, [store.data.entries.last.id]);
    expect(platform.pending.values.map((p) => p.title), ['买牛奶', '吃药']);
  });

  test('重新交给系统时失败：记录不丢，下次照常结算；第一次重排没做成时下次补做', () async {
    repo.add(1, '买牛奶', [now.add(const Duration(hours: 1))]);
    repo.add(2, '吃药', [now.add(const Duration(hours: 2))]);
    await make().start();
    final ids = store.data.entries.map((e) => e.id).toList();

    platform.scheduleError = (_) => StateError('busy');
    await make().start();
    expect(store.data.entries.map((e) => e.id), ids);
    expect(platform.cancelled, isEmpty);
    platform.scheduleError = null;

    platform.forceStop();
    repo.failNext = true;
    final scheduler = make();
    await scheduler.start();
    expect(platform.alarms, isEmpty);
    await scheduler.refresh();
    expect(platform.alarms, ids.toSet());
  });

  test('不能精确时退回非精确；授权后按精确重排', () async {
    platform.exactAllowed = false;
    repo.add(1, '跑步', [now.add(const Duration(hours: 1))]);
    final scheduler = make();
    await scheduler.start();
    expect(platform.pending.values.single.exact, isFalse);
    expect(store.data.entries.single.exact, isFalse);
    final inexactId = platform.pending.keys.single;

    expect(await scheduler.enableExactAlarms(), isTrue);
    expect(platform.exactRequests, 1);
    expect(platform.cancelled, [inexactId]);
    expect(platform.pending.values.single.exact, isTrue);

    // 精确闹钟排程失败（权限刚被收回）：同一条退回非精确
    platform.scheduleError = (exact) => exact ? StateError('denied') : null;
    repo.rows.single.title = '跑步 5 公里';
    await scheduler.refresh();
    expect(platform.pending.values.single.title, '跑步 5 公里');
    expect(platform.pending.values.single.exact, isFalse);
    expect(store.data.entries.single.exact, isFalse);
  });

  test('时区变了重排', () async {
    repo.add(1, '跑步', [now.add(const Duration(hours: 1))]);
    final scheduler = make();
    await scheduler.start();
    final oldId = platform.pending.keys.single;
    platform.zone = 'Asia/Tokyo';
    await scheduler.refresh();
    expect(platform.cancelled, [oldId]);
    expect(store.data.entries.single.zone, 'Asia/Tokyo');
  });

  test('点通知打开待办：冷启动等处理函数设好后回调，运行中直接回调；同一次点击报告两次只打开一次', () async {
    platform.launchPayload = 'todo:42';
    platform.launchId = 7;
    final scheduler = make();
    await scheduler.start();
    final opened = <int>[];
    scheduler.onOpenTodo = opened.add;
    expect(opened, [42]);

    // 进程被杀、任务还在时点通知：启动详情与 onNewIntent 回调各报告一次同一条通知
    platform.tap('todo:42', id: 7);
    expect(opened, [42]);

    platform.tap('todo:1764380000000123', id: 8);
    platform.tap(''); // 测试通知：不打开
    platform.tap(null);
    expect(opened, [42, 1764380000000123]);
    expect(ReminderScheduler.todoIdFromPayload('todo:x'), isNull);
  });

  test('第一次有带提醒的待办时才请求通知权限，只请求一次', () async {
    platform.enabled = false;
    final scheduler = make();
    await scheduler.start();
    expect(platform.permissionRequests, 0, reason: '没有提醒：启动时不弹授权框');

    repo.add(1, '跑步', [now.add(const Duration(hours: 1))]);
    await scheduler.refresh();
    expect(platform.permissionRequests, 1);
    expect(store.data.permissionAsked, isTrue);

    platform.enabled = false;
    await scheduler.refresh();
    expect(platform.permissionRequests, 1, reason: '只自动请求一次（之后在设置页里开）');
  });

  test('设置页：开启通知（系统不再弹框时去设置页）、测试通知、权限状态', () async {
    final scheduler = make();
    await scheduler.start();
    platform.enabled = false;
    platform.exactAllowed = false;
    var permissions = await scheduler.permissions();
    expect(permissions.notifications, isFalse);
    expect(permissions.exactAlarms, isFalse);

    platform.grantOnRequest = false;
    expect(await scheduler.enableNotifications(), isFalse);
    expect(platform.settingsOpened, 1, reason: '请求立刻被拒 = 系统不再弹框：打开通知设置页');
    expect(await scheduler.sendTestNotification(), isFalse);
    expect(platform.shown, isEmpty);

    platform.grantOnRequest = true;
    expect(await scheduler.sendTestNotification(), isTrue);
    expect(platform.shown.single.title, '测试通知');
    expect(platform.shown.single.payload, '');
    permissions = await scheduler.permissions();
    expect(permissions.notifications, isTrue);
  });

  test('并发的重排串行执行、合并成一次补跑，不会重复补弹', () async {
    repo.add(7, '交房租', [now.subtract(const Duration(minutes: 1))]);
    final scheduler = make();
    await Future.wait([
      scheduler.start(),
      scheduler.refresh(),
      scheduler.refresh(),
      scheduler.refresh(),
    ]);
    expect(repo.settled.length, lessThanOrEqualTo(2));
    expect(platform.shown.length, 1);
  });

  test('通知 id 到上限后从 1 重来，跳过还在用的', () async {
    store.data = ReminderStoreData(
      nextId: 0x7fffffff,
      entries: [
        ScheduledReminder(
          id: 1,
          todoId: 9,
          fireAt: '2026-11-29 08:00:00', // 已经弹过
          title: '旧',
          body: '',
          exact: true,
          zone: 'Asia/Shanghai',
        ),
      ],
    );
    repo.add(1, 'a', [now.add(const Duration(hours: 1))]);
    repo.add(2, 'b', [now.add(const Duration(hours: 2))]);
    await make().start();
    expect(store.data.entries.map((e) => e.id), [0x7fffffff, 2]);
    expect(store.data.nextId, 3);
  });

  test('前台时每分钟检查：排过的到点后尽快结算', () async {
    repo.add(1, '跑步', [now.add(const Duration(minutes: 1))]);
    final scheduler = make(tick: const Duration(milliseconds: 20));
    await scheduler.start();
    scheduler.setForeground(true);
    now = now.add(const Duration(minutes: 2));
    platform.fire(now);
    await Future<void>.delayed(const Duration(milliseconds: 80));
    expect(repo.rows.single.notified, isTrue, reason: '到点后结算：已通知');
    expect(platform.shown, isEmpty);
    scheduler.setForeground(false);
    final settledCount = repo.settled.length;
    await Future<void>.delayed(const Duration(milliseconds: 60));
    expect(repo.settled.length, settledCount, reason: '退到后台后不再检查');
    scheduler.dispose();
  });

  test('数据变了：去抖后重排', () async {
    final scheduler = make(debounce: const Duration(milliseconds: 20));
    await scheduler.start();
    expect(platform.pending, isEmpty);
    repo.add(1, '跑步', [now.add(const Duration(hours: 1))]);
    scheduler.scheduleRefresh();
    scheduler.scheduleRefresh();
    await Future<void>.delayed(const Duration(milliseconds: 80));
    expect(platform.pending.length, 1);
    expect(repo.settled.length, 2, reason: '启动一次 + 去抖合并成一次');
    scheduler.dispose();
  });

  test('本机记录：编码往返；坏掉的当作空记录', () {
    const data = ReminderStoreData(
      nextId: 17,
      permissionAsked: true,
      entries: [
        ScheduledReminder(
          id: 16,
          todoId: 1764380000000123,
          fireAt: '2026-11-29 10:00:00',
          title: '买牛奶',
          body: '两盒',
          exact: false,
          zone: 'Asia/Shanghai',
        ),
      ],
    );
    final back = ReminderStoreData.decode(data.encode());
    expect(back.nextId, 17);
    expect(back.permissionAsked, isTrue);
    expect(back.entries.single.toJson(), data.entries.single.toJson());
    expect(ReminderStoreData.decode('{oops').entries, isEmpty);
    expect(ReminderStoreData.decode('{"version":9}').nextId, 1);
    expect(ReminderStoreData.decode(null).entries, isEmpty);
  });
}
