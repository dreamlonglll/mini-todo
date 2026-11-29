// 纯逻辑：时间、图片引用 / 尺寸 / 链接白名单、象限颜色、文案、清单名、日历筛选与跨天条。期望值照抄 PC 的单测。

import 'package:flutter_test/flutter_test.dart';
import 'package:mini_todo/data/repository.dart';
import 'package:mini_todo/logic/calendar_logic.dart';
import 'package:mini_todo/logic/datetime.dart';
import 'package:mini_todo/logic/markdown_refs.dart';
import 'package:mini_todo/logic/todo_logic.dart';

import 'support/fake_repository.dart';

void main() {
  group('datetime', () {
    test('解析兼容空格 / T、有无秒、小数秒、仅日期', () {
      expect(
        parseLocalDateTime('2026-10-02 18:45:00', DateTimeKind.notify),
        DateTime(2026, 10, 2, 18, 45),
      );
      expect(
        parseLocalDateTime('2026-10-02T09:05', DateTimeKind.generic),
        DateTime(2026, 10, 2, 9, 5),
      );
      expect(
        parseLocalDateTime('2026-10-02T09:05:07.999', DateTimeKind.generic),
        DateTime(2026, 10, 2, 9, 5, 7),
      );
      expect(
        parseLocalDateTime('2026-10-02', DateTimeKind.start),
        DateTime(2026, 10, 2),
      );
      expect(
        parseLocalDateTime('2026-10-02', DateTimeKind.end),
        DateTime(2026, 10, 2, 23, 59),
      );
      expect(
        parseLocalDateTime('2026-10-02', DateTimeKind.notify),
        DateTime(2026, 10, 2, 9),
      );
    });

    test('带时区后缀的换算成本机墙钟', () {
      final utc = DateTime.utc(2026, 10, 2, 8, 30).toLocal();
      expect(
        parseLocalDateTime('2026-10-02T08:30:00Z', DateTimeKind.generic),
        DateTime(utc.year, utc.month, utc.day, utc.hour, utc.minute),
      );
      expect(
        parseLocalDateTime('2026-10-01T22:30:00-02:00', DateTimeKind.generic),
        parseLocalDateTime('2026-10-02T00:30:00Z', DateTimeKind.generic),
      );
      expect(
        parseLocalDateTime('2026-10-02T10:30+0200', DateTimeKind.generic),
        parseLocalDateTime('2026-10-02T08:30Z', DateTimeKind.generic),
      );
    });

    test('非法输入返回 null（不进位）', () {
      for (final bad in [
        'tomorrow',
        '2026/10/02 09:00',
        '20261002',
        '2026-02-30',
        '2026-10-02 25:00',
        '2026-10-02X09:00',
        '',
      ]) {
        expect(
          parseLocalDateTime(bad, DateTimeKind.generic),
          isNull,
          reason: bad,
        );
      }
      expect(parseLocalDateTime(null, DateTimeKind.generic), isNull);
    });

    test('选择器的值拼成规范格式、拆回选择器', () {
      expect(
        composeDateTime(
          DateTime(2026, 10, 2),
          const HourMinute(14, 30),
          DateTimeKind.notify,
        ),
        '2026-10-02 14:30:00',
      );
      expect(
        composeDateTime(DateTime(2026, 10, 2), null, DateTimeKind.end),
        '2026-10-02 23:59:00',
      );
      expect(
        composeDateTime(null, const HourMinute(1, 2), DateTimeKind.start),
        isNull,
      );
      final parts = splitDateTime('2026-10-20T14:30', DateTimeKind.notify)!;
      expect(parts.date, DateTime(2026, 10, 20));
      expect(parts.time, const HourMinute(14, 30));
      expect(formatLastSync('2026-11-29 10:05:09'), '2026-11-29 10:05');
    });
  });

  group('图片引用与链接', () {
    test('安全文件名', () {
      for (final ok in ['a', 'img_1.png', '1700000000000_ab12cd.png']) {
        expect(isSafeImageName(ok), isTrue, reason: ok);
      }
      for (final bad in [
        '',
        '.hidden.png',
        '-x.png',
        '../x.png',
        'a..b.png',
        'a/b.png',
        'a b.png',
        '图片.png',
        'A' * 129,
      ]) {
        expect(isSafeImageName(bad), isFalse, reason: bad);
      }
    });

    test('规范引用不变；旧 asset URL 换回规范引用（幂等）', () {
      const md = '![a](minitodo-image://1700_a.png)\n\ntext';
      expect(toStorageMarkdown(md), md);
      const legacy =
          'before ![shot](http://asset.localhost/C%3A%5CUsers%5Cbob%5CAppData%5CLocal%5Cmini-todo%5Cimages%5C1700_abc.png) after';
      expect(
        toStorageMarkdown(legacy),
        'before ![shot](minitodo-image://1700_abc.png) after',
      );
      expect(
        toStorageMarkdown(toStorageMarkdown(legacy)),
        toStorageMarkdown(legacy),
      );
      const mac =
          '![x](asset://localhost/%2FUsers%2Fbob%2FLibrary%2Fmini-todo%2Fimages%2Fb.webp)';
      expect(toStorageMarkdown(mac), '![x](minitodo-image://b.webp)');
    });

    test('图片地址 → 本机文件名', () {
      expect(imageNameOfUrl('minitodo-image://a.png'), 'a.png');
      expect(imageNameOfUrl('minitodo-image://../a.png'), isNull);
      expect(imageNameOfUrl('https://example.com/a.png'), isNull);
      expect(
        imageNameOfUrl('http://asset.localhost/%2Fhome%2Fimages%2Fz.png'),
        'z.png',
      );
    });

    test('尺寸后缀', () {
      expect(splitSizeSuffix('截图|300'), ('截图', const ImageSize(300)));
      expect(splitSizeSuffix('截图|300x200'), ('截图', const ImageSize(300, 200)));
      expect(splitSizeSuffix('a|b.png|240'), ('a|b.png', const ImageSize(240)));
      expect(splitSizeSuffix('截图|0'), ('截图|0', null));
      expect(splitSizeSuffix('截图|abc'), ('截图|abc', null));
      expect(splitSizeSuffix('截图|123456'), ('截图|123456', null));
      expect(splitSizeSuffix('截图'), ('截图', null));
    });

    test('插入的图片 Markdown', () {
      expect(
        imageMarkdown('a.png', 'a.png'),
        '![a.png](minitodo-image://a.png)',
      );
      expect(
        imageMarkdown('a.png', 'a.png', width: 240),
        '![a.png|240](minitodo-image://a.png)',
      );
      expect(
        imageMarkdown('[x]', 'a.png'),
        r'![\[x\]](minitodo-image://a.png)',
      );
      expect(insertWidthFor(1000, 500), 240);
      expect(insertWidthFor(200, 500), isNull);
      expect(insertWidthFor(null, null), isNull);
      expect(resolveImageExtension('shot.PNG', null), 'png');
      expect(resolveImageExtension('x', 'image/jpeg'), 'jpg');
      expect(resolveImageExtension('x.tiff', 'image/tiff'), isNull);
    });

    test('链接白名单：只放行 http / https / mailto', () {
      expect(
        resolveLinkTarget('https://example.com/a?b=1'),
        isA<ExternalLink>(),
      );
      expect(resolveLinkTarget('HTTP://example.com'), isA<ExternalLink>());
      expect(resolveLinkTarget('mailto:a@b.c'), isA<ExternalLink>());
      for (final bad in [
        'javascript:alert(1)',
        'JaVa\tScript:alert(1)',
        'data:text/html,x',
        'file:///C:/a.txt',
        'ftp://x',
        '/relative',
        '#anchor',
        '',
        'http://',
      ]) {
        expect(resolveLinkTarget(bad), isA<BlockedLink>(), reason: bad);
      }
    });
  });

  group('象限与颜色', () {
    test('颜色还是旧象限默认色时跟随新象限', () {
      expect(resolveQuadrantColor('#ef4444', 1, 3), '#3B82F6');
      expect(resolveQuadrantColor(' #EF4444 ', 1, 2), '#F59E0B');
      expect(resolveQuadrantColor('#6366F1', 2, 4), '#6366F1');
      expect(quadrantColor(9), kDefaultTodoColor);
      expect(presetQuadrantColor(null), (4, '#10B981'));
      expect(presetQuadrantColor(1), (1, '#EF4444'));
      expect(presetQuadrantColor(7), (4, '#10B981'));
      expect(quadrantIndex(0), 0);
      expect(quadrantIndex(4), 3);
    });

    test('象限顺序合并回全局、移动', () {
      expect(mergeQuadrantOrder([1, 2, 3, 4, 5], [5, 3]), [1, 2, 5, 4, 3]);
      expect(mergeQuadrantOrder([1, 2], [2, 9]), [1, 2, 9]);
      expect(moveTo([1, 2, 3, 4], 1, 2), [2, 3, 1, 4]);
      expect(moveTo([4, 2, 3, 1], 9, 99), [4, 2, 3, 1, 9]);
    });

    test('优先级由颜色派生', () {
      expect(priorityOfColor('#ef4444'), '高');
      expect(priorityOfColor('#F59E0B'), '中');
      expect(priorityOfColor('#10B981'), '低');
      expect(priorityOfColor('#3B82F6'), isNull);
      expect(parseHexColor('#abc'), 0xFFAABBCC);
      expect(parseHexColor('zz'), isNull);
    });
  });

  group('文案', () {
    Todo repeat(String kind, int interval, {String? weekdays, int? day}) =>
        makeTodo(
          1,
          't',
          repeatEnabled: true,
          repeatType: kind,
          repeatInterval: interval,
          repeatWeekdays: weekdays,
          repeatMonthDay: day,
        );

    test('重复提醒说明（同旧前端）', () {
      expect(repeatTooltip(repeat('daily', 1)), '每天重复');
      expect(repeatTooltip(repeat('daily', 3)), '每 3 天重复');
      expect(repeatTooltip(repeat('daily', 0)), '每天重复');
      expect(
        repeatTooltip(repeat('weekly', 1, weekdays: '1,3,5')),
        '每周 周一、三、五',
      );
      expect(repeatTooltip(repeat('weekly', 1)), '每周');
      expect(repeatTooltip(repeat('weekly', 2, weekdays: '7,x')), '每 2 周 周日、x');
      expect(repeatTooltip(repeat('monthly', 1, day: 25)), '每月 25 号');
      expect(repeatTooltip(repeat('monthly', 3)), '每 3 月 1 号');
      expect(repeatTooltip(repeat('yearly', 1)), '重复提醒');
      expect(repeatTooltip(makeTodo(1, 't')), '');
    });

    test('待办行的提醒 / 截止时间', () {
      expect(
        notifyText(makeTodo(1, 't', notifyAt: '2026-10-15 17:30:00')),
        '10-15 17:30',
      );
      expect(
        notifyText(makeTodo(1, 't', notifyAt: '2026-10-16')),
        '10-16 09:00',
      );
      expect(notifyText(makeTodo(1, 't', notifyAt: 'garbage')), isNull);
      final due = makeTodo(1, 't', endTime: '2026-10-16');
      expect(endText(due), '10-16 23:59');
      expect(isOverdue(due, DateTime(2026, 10, 17)), isTrue);
      expect(isOverdue(due, DateTime(2026, 10, 16, 12)), isFalse);
    });

    test('只读详情的提醒徽章', () {
      expect(
        notifyStatusText(null, '2026-10-20 14:30:00', 15),
        '提醒 2026-10-20 14:30（提前 15 分钟）',
      );
      expect(
        notifyStatusText(null, '2026-10-20 14:30:00', 0),
        '提醒 2026-10-20 14:30',
      );
      expect(notifyStatusText(null, null, 15), '');
      expect(
        notifyStatusText(
          const RepeatSummary(RepeatType.weekly, 2, [3, 1], 1),
          '2026-10-20 09:00:00',
          15,
        ),
        '每 2 周重复（周一、周三），下次 2026-10-20 09:00',
      );
      expect(
        notifyStatusText(
          const RepeatSummary(RepeatType.monthly, 1, [], 31),
          null,
          0,
        ),
        '每 1 月重复（每月 31 号）',
      );
      expect(listBadgeText('工作'), '所属清单：工作');
    });

    test('错误与同步结果', () {
      expect(errorText('同步失败', ' 网络错误 '), '同步失败：网络错误');
      expect(errorText('同步失败', ''), '同步失败');
      expect(isSyncBusyError('同步正在进行中'), isTrue);
      expect(
        describeSyncReport(makeReport(todosInserted: 2, listsInserted: 1)),
        '已合并本地与云端的更改（新增待办 2，新增清单 1）',
      );
      expect(
        describeSyncReport(makeReport(status: SyncStatus.noChanges)),
        '已是最新，没有需要同步的更改',
      );
      expect(describeSkippedRecords(makeReport()), isNull);
      expect(
        describeSkippedRecords(makeReport(recordsSkipped: 3)),
        '有 3 条云端记录无法识别，已跳过（未删除任何本地数据）',
      );
    });
  });

  group('清单', () {
    test('新清单的默认名称', () {
      expect(nextListName(['待办清单']), '清单');
      expect(nextListName(['待办清单', '清单']), '清单 2');
      expect(nextListName([' 清单 ', '清单 2']), '清单 3');
    });

    test('删除确认文字', () {
      expect(deleteListMessage('工作', 3, '待办清单'), '确定删除清单「工作」吗？3 项待办将移到「待办清单」。');
      expect(deleteListMessage('空', 0, '收件箱'), '确定删除清单「空」吗？');
    });

    test('名称校验', () {
      String normalize(String s) {
        final t = s.trim();
        if (t.isEmpty) throw '清单名称不能为空';
        return t;
      }

      expect(
        checkListName(' 工作 ', '工作', ['生活'], normalize),
        isA<NameUnchanged>(),
      );
      expect(
        (checkListName('学习', '工作', ['生活'], normalize) as NameAccepted).name,
        '学习',
      );
      expect(
        (checkListName('生活', '工作', [
          ' 生活 ',
        ], normalize) as NameRejected).message,
        '已有同名清单「生活」',
      );
      expect(
        (checkListName('  ', null, [], normalize) as NameRejected).message,
        '清单名称不能为空',
      );
    });

    test('清单下拉的退回', () {
      bool exists(int id) => [1, 7].contains(id);
      expect(reconcileListChoice(7, 7, exists), (7, 7));
      expect(reconcileListChoice(9, 7, exists), (7, 7));
      expect(reconcileListChoice(9, 8, exists), (1, 1));
      expect(reconcileListChoice(7, 8, exists), (7, 1));
    });
  });

  group('日历', () {
    test('筛选：从全部取消一个 = 其余；勾满 / 一个不剩回到全部', () {
      const lists = [1, 7, 8];
      expect(nextCalendarFilter(null, lists, 7), [1, 8]);
      expect(nextCalendarFilter([1, 8], lists, 7), isNull);
      expect(nextCalendarFilter([8], lists, 8), isNull);
      expect(nextCalendarFilter([8], lists, 1), [1, 8]);
      expect(nextCalendarFilter([8], lists, 99), [8]);
      expect(effectiveCalendarFilter([9], lists), isNull);
      expect(effectiveCalendarFilter([7, 9], lists), [7]);
      bool exists(int id) => lists.contains(id);
      expect(newTodoListIdForCalendar(null, exists), 1);
      expect(newTodoListIdForCalendar([7], exists), 7);
      expect(newTodoListIdForCalendar([7, 8], exists), 1);
      expect(newTodoListIdForCalendar([9], exists), 1);
    });

    test('月网格周一开头 42 格', () {
      final cells = monthCells(2026, 10, DateTime(2026, 10, 15));
      expect(cells.length, 42);
      expect(cells.first.date, DateTime(2026, 9, 28));
      expect(cells.first.isCurrentMonth, isFalse);
      expect(cells[3].date.day, 1);
      expect(cells[17].isToday, isTrue);
      expect(cells[41].date, DateTime(2026, 11, 8));
      expect(monthCells(2027, 2, DateTime(2026, 10, 15)).first.date.day, 1);
      expect(shiftMonth(2026, 1, -1), (2025, 12));
      expect(shiftMonth(2026, 12, 1), (2027, 1));
      expect(monthText(2026, 10), '2026年10月');
      expect(holidayYears(2026, 1), [2026, 2025]);
      expect(holidayYears(2026, 12), [2026, 2027]);
      expect(holidayYears(2026, 6), [2026]);
      expect(newTodoStartTime(DateTime(2026, 11, 12)), '2026-11-12 00:00:00');
    });

    test('跨天条按行拆段、泳道避让（同 PC 单测）', () {
      final cells = monthCells(2026, 10, DateTime(2026, 10, 15));
      final a = makeTodo(
        1,
        'a',
        startTime: '2026-10-13 09:00:00',
        endTime: '2026-10-15 18:00:00',
      );
      final b = makeTodo(
        2,
        'b',
        startTime: '2026-10-16',
        endTime: '2026-10-20',
      );
      final c = makeTodo(3, 'c', createdAt: '2026-10-13 10:00:00');
      final outOfRange = makeTodo(4, 'd', startTime: '2026-12-01');
      final long = makeTodo(
        5,
        'e',
        startTime: '2026-08-01',
        endTime: '2026-09-29',
      );
      final bars = calendarBars(cells, [a, b, c, outOfRange, long]);
      expect(
        [
          for (final bar in bars)
            (
              bar.todoId,
              bar.row,
              bar.startCol,
              bar.endCol,
              bar.isStart,
              bar.lane,
            ),
        ],
        [
          (5, 0, 0, 1, false, 0),
          (3, 2, 1, 1, true, 0),
          (1, 2, 1, 3, true, 1),
          (2, 2, 4, 6, true, 0),
          (2, 3, 0, 1, false, 0),
        ],
      );
      expect(bars[4].isEnd, isTrue);
      expect(todoCoversDay(a, DateTime(2026, 10, 14)), isTrue);
      expect(todoCoversDay(a, DateTime(2026, 10, 16)), isFalse);
      expect(todoCoversDay(c, DateTime(2026, 10, 13)), isTrue);
    });
  });
}
