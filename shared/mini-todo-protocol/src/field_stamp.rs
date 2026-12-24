//! 字段组版本：排序与提醒各有自己的版本，与整条记录的 `updatedAt` 分开合并（契约见
//! `.trellis/spec/backend/sync-protocol.md` §3.3.1，PC core 与 cloud 都只用这里的判定）。
//!
//! 为什么要分开：整条记录只有一个版本时，提醒到点、置顶、拖动排序这类只动一两个字段的写入也得把 `updatedAt` 刷成现在，
//! 本机那份还没同步的旧标题、旧描述就跟着"变新"，盖掉别的设备刚改好的内容。
//!
//! # 文档里的形式
//!
//! 记录上多一个字符串键（待办 `sortStamp` / `remindStamp`，子任务 `sortStamp`）：`"<版本时间>|<内容>"`。内容是盖章时这组字段
//! 的值：不认识章的旧版 cloud 会原样留着它、只改字段，这时两者对不上，说明这组字段在盖章之后又被改过，版本按记录的
//! `updatedAt` 算（[`read_stamp`]）。没有这个核对，经旧版 cloud 改的提醒时间会被当成旧的丢掉。
//!
//! # 谁更新
//!
//! 1. 两边都有版本：时间晚的胜出；时间相同比内容（[`RemindFields`] 的次序 = 提醒推进的次序，排序取较大的）。提醒到点推进
//!    **不刷新版本时间**：它只让内容往后走，所以盖不掉别处刚改的提醒设置，同一设置下又总是推进得远的胜出
//! 2. 没有版本（旧版本写的）、记录却比对方新：旧版本改过这条，整条都算它 `updatedAt` 那一刻的版本
//! 3. 没有版本、记录也不比对方新：只是一份不知道新旧的副本，让给对方。提醒例外：它的 `updatedAt` 不早于对方的版本时，
//!    可能是同一设置下推进得更远的那一份，按内容比（早于对方的版本就肯定是旧设置）
//! 4. 两边都没有版本：跟着记录走，`updatedAt` 相同时比内容
//!
//! 判定与参数顺序无关（两端各自合并得到同一个结果），见本模块的穷举测试与多设备模拟。

use std::cmp::Ordering;

/// 待办 / 子任务排序的章
pub const SORT_STAMP_KEY: &str = "sortStamp";
/// 待办提醒的章
pub const REMIND_STAMP_KEY: &str = "remindStamp";

/// 待办的提醒字段组：这 8 个字段总是一起取自同一边，不会拼出"甲的时间 + 乙的重复规则"。
///
/// 缺失值按 PC 模型的默认值填（`notifyBefore` 0、`notified` / `repeatEnabled` false、`repeatInterval` 1），
/// `notify_at` 用规范时间（`YYYY-MM-DD HH:MM:SS`）。空串与没有值是一回事：旧数据里两种写法都有，cloud 的 `PATCH` 会把空串写成
/// `null`；当成不同的话两端会各自认为对方落后、一直互相上传
#[derive(Debug, Clone)]
pub struct RemindFields {
    pub notify_at: Option<String>,
    pub notify_before: i64,
    pub notified: bool,
    pub repeat_enabled: bool,
    pub repeat_type: Option<String>,
    pub repeat_interval: i64,
    pub repeat_weekdays: Option<String>,
    pub repeat_month_day: Option<i64>,
}

impl Default for RemindFields {
    fn default() -> Self {
        Self {
            notify_at: None,
            notify_before: 0,
            notified: false,
            repeat_enabled: false,
            repeat_type: None,
            repeat_interval: 1,
            repeat_weekdays: None,
            repeat_month_day: None,
        }
    }
}

impl RemindFields {
    /// 章里的内容
    pub fn content(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            self.notify_at.as_deref().unwrap_or(""),
            self.notify_before,
            u8::from(self.notified),
            u8::from(self.repeat_enabled),
            self.repeat_type.as_deref().unwrap_or(""),
            self.repeat_interval,
            self.repeat_weekdays.as_deref().unwrap_or(""),
            self.repeat_month_day
                .map(|d| d.to_string())
                .unwrap_or_default(),
        )
    }
}

impl PartialEq for RemindFields {
    /// 与次序、章的内容用同一口径
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for RemindFields {}

impl Ord for RemindFields {
    /// 先比提醒时间、再比是否已提醒：同一设置下推进只会让它变大（重复提醒推到下一次、单次提醒变成已提醒）。
    /// 其余字段只用来在同一秒改出不同设置时选出确定的一边
    fn cmp(&self, other: &Self) -> Ordering {
        let notify_at = |f: &Self| f.notify_at.clone().unwrap_or_default();
        notify_at(self)
            .cmp(&notify_at(other))
            .then_with(|| self.notified.cmp(&other.notified))
            .then_with(|| self.content().cmp(&other.content()))
    }
}

impl PartialOrd for RemindFields {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// 盖章：`"<版本时间>|<内容>"`。排序的内容就是 `sortOrder` 的十进制写法（[`sort_content`]）
pub fn format_stamp(at: &str, content: &str) -> String {
    format!("{at}|{content}")
}

pub fn sort_content(sort_order: i64) -> String {
    sort_order.to_string()
}

/// 读章，得到这组字段的版本。`content` 是记录里现在的字段内容，`updated_at` 是记录版本（规范时间）
///
/// - 没有章、或写法不对 → `None`（没有版本）
/// - 章里的内容与现在一致 → 章上的时间
/// - 不一致 → 不认识章的写入方改过这组字段：就是记录最后一次修改的时间（不早于章上的时间）
pub fn read_stamp(raw: Option<&str>, content: &str, updated_at: &str) -> Option<String> {
    let (at, stamped) = raw?.split_once('|')?;
    if !is_canonical_time(at) {
        return None;
    }
    Some(
        if stamped == content {
            at
        } else {
            at.max(updated_at)
        }
        .to_string(),
    )
}

/// `YYYY-MM-DD HH:MM:SS` 的写法（只看格式：版本时间按字符串比较，非规范写法会比错）
fn is_canonical_time(s: &str) -> bool {
    s.len() == 19
        && s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b' ',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        })
}

/// 一条记录在合并一侧的样子：记录版本、字段组版本（`None` = 没有）、字段组内容
#[derive(Debug, Clone, Copy)]
pub struct Side<'a, T> {
    pub updated_at: &'a str,
    pub at: Option<&'a str>,
    pub value: T,
}

/// 合并结论
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// 取对方的内容（内容相同时为 `false`）
    pub theirs: bool,
    /// 结果的字段组版本；`None` = 仍然没有，跟着合并后的记录走
    pub at: Option<String>,
}

pub fn resolve_sort(ours: Side<'_, i64>, theirs: Side<'_, i64>) -> Resolved {
    resolve(ours, theirs, false)
}

pub fn resolve_remind(ours: Side<'_, &RemindFields>, theirs: Side<'_, &RemindFields>) -> Resolved {
    resolve(ours, theirs, true)
}

/// `progress`：内容本身有先后（提醒），不知道新旧的副本可以按内容比；否则它总是让给有版本的一边
fn resolve<T: Ord>(ours: Side<'_, T>, theirs: Side<'_, T>, progress: bool) -> Resolved {
    let by_value = theirs.value.cmp(&ours.value);
    let (order, ours_at, theirs_at) = match (ours.at, theirs.at) {
        (Some(o), Some(t)) => (t.cmp(o).then(by_value), Some(o), Some(t)),
        (None, None) => (
            theirs.updated_at.cmp(ours.updated_at).then(by_value),
            None,
            None,
        ),
        // 对方没有版本
        (Some(o), None) if theirs.updated_at > ours.updated_at => {
            (theirs.updated_at.cmp(o).then(by_value), Some(o), None)
        }
        (Some(o), None) => {
            let order = if progress && theirs.updated_at >= o {
                by_value
            } else {
                Ordering::Less
            };
            (order, Some(o), Some(o))
        }
        // 我方没有版本
        (None, Some(t)) if ours.updated_at > theirs.updated_at => {
            (t.cmp(ours.updated_at).then(by_value), None, Some(t))
        }
        (None, Some(t)) => {
            let order = if progress && ours.updated_at >= t {
                by_value
            } else {
                Ordering::Greater
            };
            (order, Some(t), Some(t))
        }
    };
    let theirs_won = order == Ordering::Greater;
    // 分不出先后（版本与内容都相同，只是一边没有版本）：留下有版本的
    let at = match order {
        Ordering::Greater => theirs_at,
        Ordering::Less => ours_at,
        Ordering::Equal => ours_at.or(theirs_at),
    };
    Resolved {
        theirs: theirs_won && by_value != Ordering::Equal,
        at: at.map(str::to_string),
    }
}

/// 合并后的结果要不要为这个字段组补传：文档里那一份内容不同，或带着更旧的版本。文档里没有版本而内容相同时不补传——
/// 否则旧版本每上传一次，新版本就跟着多传一次
pub fn needs_upload<T: PartialEq>(
    merged_at: Option<&str>,
    merged: &T,
    remote_at: Option<&str>,
    remote: &T,
) -> bool {
    merged != remote || (remote_at.is_some() && remote_at != merged_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: [&str; 4] = [
        "2026-12-24 09:00:00",
        "2026-12-24 10:00:00",
        "2026-12-24 11:00:00",
        "2026-12-24 12:00:00",
    ];

    fn remind(notify_at: &str, notified: bool) -> RemindFields {
        RemindFields {
            notify_at: Some(notify_at.to_string()),
            notified,
            ..RemindFields::default()
        }
    }

    #[test]
    fn stamps_round_trip_and_notice_edits_by_unaware_writers() {
        let fields = RemindFields {
            notify_at: Some("2026-12-25 09:00:00".into()),
            notify_before: 15,
            repeat_enabled: true,
            repeat_type: Some("weekly".into()),
            repeat_weekdays: Some("1,3,5".into()),
            ..RemindFields::default()
        };
        assert_eq!(
            fields.content(),
            "2026-12-25 09:00:00|15|0|1|weekly|1|1,3,5|"
        );
        let stamp = format_stamp(T[0], &fields.content());
        let read = |fields: &RemindFields, updated_at: &str| {
            read_stamp(Some(&stamp), &fields.content(), updated_at)
        };
        assert_eq!(read(&fields, T[2]).as_deref(), Some(T[0]));
        // 只改字段、不改章的写入方：版本就是那次修改
        let edited = RemindFields {
            notify_at: Some("2026-12-25 18:00:00".into()),
            ..fields
        };
        assert_eq!(read(&edited, T[2]).as_deref(), Some(T[2]));
        assert_eq!(
            read(&edited, "2026-12-24 08:00:00").as_deref(),
            Some(T[0]),
            "不早于章上的时间"
        );

        let sort = |raw| read_stamp(raw, &sort_content(5), T[2]);
        assert_eq!(sort(Some("2026-12-24 09:00:00|5")).as_deref(), Some(T[0]));
        assert_eq!(sort(Some("2026-12-24 09:00:00|6")).as_deref(), Some(T[2]));
        assert_eq!(sort(None), None);
        for bad in [
            "",
            "5",
            "|5",
            "2026-12-24T09:00:00|5",
            "2026-12-24 9:00:00|5",
            "zzz|5",
        ] {
            assert_eq!(sort(Some(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn a_reminder_that_fired_never_beats_a_newer_setting() {
        // 甲 11 点把提醒改到下午；乙没同步，9:30 到点标成已提醒（不刷新版本）
        let edited = remind("2026-12-24 15:00:00", false);
        let fired = remind("2026-12-24 09:30:00", true);
        let a = Side {
            updated_at: T[2],
            at: Some(T[2]),
            value: &edited,
        };
        let b = Side {
            updated_at: T[0],
            at: Some(T[0]),
            value: &fired,
        };
        assert_eq!(
            resolve_remind(a, b),
            Resolved {
                theirs: false,
                at: Some(T[2].into())
            }
        );
        assert_eq!(
            resolve_remind(b, a),
            Resolved {
                theirs: true,
                at: Some(T[2].into())
            }
        );

        // 改到更早也一样：版本先于内容
        let earlier = remind("2026-12-24 08:00:00", false);
        let a = Side {
            updated_at: T[2],
            at: Some(T[2]),
            value: &earlier,
        };
        assert!(!resolve_remind(a, b).theirs);
    }

    #[test]
    fn progress_wins_within_the_same_setting() {
        let today = remind("2026-12-24 09:30:00", false);
        let fired = remind("2026-12-24 09:30:00", true);
        let tomorrow = remind("2026-12-25 09:30:00", false);
        // 一边改过标题（记录更新）、还没推进；另一边推进了
        for progressed in [&fired, &tomorrow] {
            let a = Side {
                updated_at: T[1],
                at: Some(T[0]),
                value: &today,
            };
            let b = Side {
                updated_at: T[0],
                at: Some(T[0]),
                value: progressed,
            };
            assert!(resolve_remind(a, b).theirs);
            assert!(!resolve_remind(b, a).theirs);
        }
    }

    #[test]
    fn an_edit_by_an_unaware_writer_counts_as_a_whole_record_edit() {
        // 旧版本 11 点改过这条（没有版本）
        let theirs = Side {
            updated_at: T[2],
            at: None,
            value: 3,
        };
        let ours = Side {
            updated_at: T[0],
            at: Some(T[1]),
            value: 7,
        };
        assert_eq!(
            resolve_sort(ours, theirs),
            Resolved {
                theirs: true,
                at: None
            }
        );
        // 本机的排序比那次修改还晚：本机的留下
        let ours = Side {
            updated_at: T[0],
            at: Some(T[3]),
            value: 7,
        };
        assert_eq!(
            resolve_sort(ours, theirs),
            Resolved {
                theirs: false,
                at: Some(T[3].into())
            }
        );
    }

    #[test]
    fn a_copy_of_unknown_age_never_wins_a_sort() {
        // 旧版本重新上传的旧副本：记录版本相同，排序停在它上次看到的样子
        let ours = Side {
            updated_at: T[1],
            at: Some(T[0]),
            value: 2,
        };
        let theirs = Side {
            updated_at: T[1],
            at: None,
            value: 9,
        };
        assert_eq!(
            resolve_sort(ours, theirs),
            Resolved {
                theirs: false,
                at: Some(T[0].into())
            }
        );
        assert_eq!(
            resolve_sort(theirs, ours),
            Resolved {
                theirs: true,
                at: Some(T[0].into())
            }
        );
    }

    #[test]
    fn an_older_copy_without_a_stamp_never_beats_a_newer_setting() {
        // 旧版本那份（10 点的记录）停在明天已提醒；本机 11 点把提醒改到今天更早的时间
        let stale = remind("2026-12-26 09:15:00", true);
        let edited = remind("2026-12-24 09:38:00", false);
        let ours = Side {
            updated_at: T[2],
            at: Some(T[2]),
            value: &edited,
        };
        let theirs = Side {
            updated_at: T[1],
            at: None,
            value: &stale,
        };
        assert!(!resolve_remind(ours, theirs).theirs);
        assert!(resolve_remind(theirs, ours).theirs);

        // 本机只改过标题、提醒没动过（版本早于那份记录）：那一份推进得更远，采纳
        let same = remind("2026-12-26 09:15:00", false);
        let ours = Side {
            at: Some(T[0]),
            value: &same,
            ..ours
        };
        assert!(resolve_remind(ours, theirs).theirs);
    }

    #[test]
    fn blank_and_missing_values_are_the_same_content() {
        let missing = RemindFields::default();
        let blank = RemindFields {
            notify_at: Some(String::new()),
            repeat_type: Some(String::new()),
            repeat_weekdays: Some(String::new()),
            ..RemindFields::default()
        };
        assert_eq!(missing, blank);
        assert_eq!(missing.cmp(&blank), Ordering::Equal);
        assert_eq!(missing.content(), blank.content());
        for (a, b) in [(&missing, &blank), (&blank, &missing)] {
            let side = |value| Side {
                updated_at: T[0],
                at: Some(T[0]),
                value,
            };
            assert!(!resolve_remind(side(a), side(b)).theirs);
            assert!(!needs_upload(Some(T[0]), a, Some(T[0]), b), "不能来回上传");
        }
    }

    #[test]
    fn needs_upload_ignores_a_missing_stamp_with_equal_content() {
        assert!(!needs_upload(Some(T[0]), &5, None, &5));
        assert!(!needs_upload(None, &5, None, &5));
        assert!(!needs_upload(Some(T[0]), &5, Some(T[0]), &5));
        assert!(needs_upload(Some(T[1]), &5, Some(T[0]), &5));
        assert!(needs_upload(Some(T[0]), &5, None, &6));
    }

    /// 穷举：结论与参数顺序无关
    #[test]
    fn resolution_does_not_depend_on_argument_order() {
        let mut sides = Vec::new();
        for updated_at in T {
            for at in [None, Some(T[0]), Some(T[1]), Some(T[2]), Some(T[3])] {
                for value in 0..3i64 {
                    sides.push(Side {
                        updated_at,
                        at,
                        value,
                    });
                }
            }
        }
        for a in &sides {
            for b in &sides {
                for progress in [false, true] {
                    let outcome = |ours: &Side<'_, i64>, theirs: &Side<'_, i64>| {
                        let r = resolve(*ours, *theirs, progress);
                        (if r.theirs { theirs.value } else { ours.value }, r.at)
                    };
                    assert_eq!(outcome(a, b), outcome(b, a), "{a:?} {b:?} {progress}");
                }
            }
        }
    }

    // ---- 多设备模拟：几台设备经同一份文档同步，随机改动之后必须收敛到该有的值，且不会来回上传 ----

    /// 文档 / 本地库里的一条记录；章是文档里的原样字符串
    #[derive(Debug, Clone, PartialEq)]
    struct Rec {
        updated_at: String,
        title: u64,
        sort: i64,
        sort_stamp: Option<String>,
        remind: RemindFields,
        remind_stamp: Option<String>,
    }

    impl Rec {
        fn sort_at(&self) -> Option<String> {
            read_stamp(
                self.sort_stamp.as_deref(),
                &sort_content(self.sort),
                &self.updated_at,
            )
        }

        fn remind_at(&self) -> Option<String> {
            read_stamp(
                self.remind_stamp.as_deref(),
                &self.remind.content(),
                &self.updated_at,
            )
        }

        fn stamp(&mut self, sort_at: Option<String>, remind_at: Option<String>) {
            self.sort_stamp = sort_at.map(|at| format_stamp(&at, &sort_content(self.sort)));
            self.remind_stamp = remind_at.map(|at| format_stamp(&at, &self.remind.content()));
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Kind {
        /// 认识章的版本
        Aware,
        /// 旧版 PC / 手机：按 `updatedAt` 比整条，写出时丢掉章
        DropsStamps,
        /// 旧版 cloud：按 `updatedAt` 比整条，章原样留着、改字段时也不动它
        KeepsStamps,
    }

    /// 简单的线性同余随机数：结果固定，失败能重现
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }

    fn time(tick: u64) -> String {
        let s = tick * 10;
        format!(
            "2026-12-24 {:02}:{:02}:{:02}",
            s / 3600,
            s / 60 % 60,
            s % 60
        )
    }

    fn merge(ours: &Rec, theirs: &Rec) -> Rec {
        let mut out = if theirs.updated_at > ours.updated_at {
            theirs.clone()
        } else {
            ours.clone()
        };
        let (oa, ta) = (ours.sort_at(), theirs.sort_at());
        let sort = resolve_sort(
            Side {
                updated_at: &ours.updated_at,
                at: oa.as_deref(),
                value: ours.sort,
            },
            Side {
                updated_at: &theirs.updated_at,
                at: ta.as_deref(),
                value: theirs.sort,
            },
        );
        let (oa, ta) = (ours.remind_at(), theirs.remind_at());
        let remind = resolve_remind(
            Side {
                updated_at: &ours.updated_at,
                at: oa.as_deref(),
                value: &ours.remind,
            },
            Side {
                updated_at: &theirs.updated_at,
                at: ta.as_deref(),
                value: &theirs.remind,
            },
        );
        out.sort = if sort.theirs { theirs.sort } else { ours.sort };
        out.remind = if remind.theirs { theirs } else { ours }.remind.clone();
        out.stamp(sort.at, remind.at);
        out
    }

    fn differs(merged: &Rec, doc: &Rec) -> bool {
        merged.updated_at != doc.updated_at
            || needs_upload(
                merged.sort_at().as_deref(),
                &merged.sort,
                doc.sort_at().as_deref(),
                &doc.sort,
            )
            || needs_upload(
                merged.remind_at().as_deref(),
                &merged.remind,
                doc.remind_at().as_deref(),
                &doc.remind,
            )
    }

    /// 一台设备同步一次；返回是否上传
    fn sync(device: &mut Rec, doc: &mut Rec, kind: Kind, dirty: &mut bool) -> bool {
        if kind == Kind::Aware {
            *device = merge(device, doc);
        } else if doc.updated_at > device.updated_at {
            *device = doc.clone();
        }
        if kind == Kind::DropsStamps {
            device.stamp(None, None);
        }
        let upload = match kind {
            Kind::Aware => differs(device, doc),
            _ => *dirty || device.updated_at > doc.updated_at,
        };
        *dirty = false;
        if upload {
            *doc = device.clone();
        }
        upload
    }

    /// `stamped`：开始时文档里的记录已经有章（新版本写过一次）
    fn simulate(seed: u64, kinds: [Kind; 4], stamped: bool) {
        let mut rng = Rng(seed);
        let mut start = Rec {
            updated_at: time(0),
            title: 0,
            sort: 0,
            sort_stamp: None,
            remind: remind("2026-12-24 09:00:00", false),
            remind_stamp: None,
        };
        if stamped {
            start.stamp(Some(time(0)), Some(time(0)));
        }
        let mut doc = start.clone();
        let mut devices = vec![start; 4];
        let mut dirty = [false; 4];
        // 该有的结果：标题 = 最后一次改记录的设备当时的标题；排序 / 提醒时间 = 最后一次设置的值
        let mut title = 0;
        let mut sort = (0, 0, true);
        let mut notify_at = (0, "2026-12-24 09:00:00".to_string(), true);
        let mut fired = false;
        let (mut last_old_edit, mut last_touch) = (0, 0);
        for tick in 1..40u64 {
            let d = rng.below(4) as usize;
            let aware = kinds[d] == Kind::Aware;
            let rec = &mut devices[d];
            let (mut sort_at, mut remind_at) = (rec.sort_at(), rec.remind_at());
            let touched;
            match rng.below(5) {
                0 => {
                    touched = true;
                    rec.title = tick;
                }
                1 => {
                    // 取值不重复：旧版 cloud 改走又改回原值时章又对上了，认不出来（契约里的已知限制）
                    rec.sort = (rng.below(50) * 100 + tick) as i64;
                    sort = (tick, rec.sort, aware);
                    sort_at = Some(time(tick));
                    touched = !aware;
                }
                2 => {
                    let at = format!("2026-12-{} 09:{tick:02}:00", 24 + rng.below(3));
                    rec.remind = remind(&at, false);
                    notify_at = (tick, at, aware);
                    fired = false;
                    touched = true;
                }
                3 if !rec.remind.notified => {
                    rec.remind.notified = true;
                    fired |= rec.remind.notify_at.as_deref() == Some(notify_at.1.as_str());
                    touched = !aware;
                }
                _ => {
                    sync(rec, &mut doc, kinds[d], &mut dirty[d]);
                    continue;
                }
            }
            dirty[d] = true;
            if touched {
                // 改整条记录前，没有版本的字段组先定下它原来的版本
                sort_at.get_or_insert_with(|| rec.updated_at.clone());
                remind_at.get_or_insert_with(|| rec.updated_at.clone());
                rec.updated_at = time(tick);
                title = rec.title;
                last_touch = tick;
            }
            if aware {
                if notify_at.0 == tick {
                    remind_at = Some(time(tick));
                }
                rec.stamp(sort_at, remind_at);
            } else {
                last_old_edit = tick;
            }
        }
        // 停止改动后轮流同步：很快谁都不再上传，认识章的各端与文档一致
        let mut uploads = usize::MAX;
        for _ in 0..6 {
            uploads = 0;
            for d in 0..4 {
                uploads += usize::from(sync(&mut devices[d], &mut doc, kinds[d], &mut dirty[d]));
            }
        }
        assert_eq!(uploads, 0, "种子 {seed} {kinds:?}：还在来回上传");
        for (d, rec) in devices.iter().enumerate() {
            if kinds[d] == Kind::Aware {
                assert_eq!(
                    (rec.title, rec.sort, &rec.remind),
                    (doc.title, doc.sort, &doc.remind),
                    "种子 {seed} {kinds:?}"
                );
            }
        }
        assert_eq!(doc.title, title, "种子 {seed} {kinds:?}：标题被旧内容盖掉");
        if kinds == [Kind::Aware; 4] {
            assert_eq!(
                doc.remind.notified, fired,
                "种子 {seed}：已提醒的状态丢失会重复提醒，凭空出现会漏提醒"
            );
        }
        // 新版本改的：只要之后没有旧版本再改这条就不能丢。旧版本改的，或没有章可依据的（旧版 PC 会把章丢掉）：之后谁都
        // 没再改过这条时不能丢；别处又改过的话和升级前一样可能丢，不要求
        let settled = |by_aware: bool| {
            if by_aware && stamped && !kinds.contains(&Kind::DropsStamps) {
                last_old_edit
            } else {
                last_touch
            }
        };
        if settled(sort.2) <= sort.0 {
            assert_eq!(doc.sort, sort.1, "种子 {seed} {kinds:?}：排序丢失");
        }
        if settled(notify_at.2) <= notify_at.0 {
            assert_eq!(
                doc.remind.notify_at.as_deref(),
                Some(notify_at.1.as_str()),
                "种子 {seed} {kinds:?}：改过的提醒时间丢失"
            );
        }
    }

    #[test]
    fn devices_converge_to_the_latest_title_order_and_reminder() {
        use Kind::{Aware, DropsStamps, KeepsStamps};
        for seed in 0..1500 {
            for stamped in [false, true] {
                simulate(seed, [Aware; 4], stamped);
                simulate(seed, [Aware, Aware, Aware, DropsStamps], stamped);
                simulate(seed, [Aware, Aware, Aware, KeepsStamps], stamped);
                simulate(seed, [Aware, Aware, DropsStamps, KeepsStamps], stamped);
            }
        }
    }
}
