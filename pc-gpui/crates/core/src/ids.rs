//! 新建同步记录的 id（待办、子任务、待办清单都用它）：与 cloud `src/api/ids.rs` 同一算法、常量逐字相同
//! （两端都用共享协议 crate `mini_todo_protocol::ids`）。
//!
//! 改算法或常量时同步考虑 cloud（契约见 `.trellis/tasks/11-09-multi-list-windows/contract.md` §7）。
//!
//! 取值 = 当前 UNIX 毫秒 × 1000 + 随机 0..=999：
//! - 大致按时间递增，同一毫秒内的并发靠随机后缀区分；两台设备离线各建一条也几乎不会撞号（同步合并按 id 做记录级 LWW，
//!   两台设备各建的不同记录撞了 id 会被当成同一条的两个版本，较旧的一条静默丢失——以前待办 / 子任务用 SQLite
//!   AUTOINCREMENT，两台设备在两次同步之间各建一条必然撞号）。真撞上本机已有 id 时走普通 INSERT、遇主键冲突换一个
//!   id 重试（[`insert_with_fresh_id`]，最多 [`MAX_ID_ATTEMPTS`] 次），绝不覆盖已有记录
//! - 必须小于 JavaScript 安全整数上限 2^53 − 1（旧前端 / 其它 JSON 消费方按 double 解析数字），毫秒 × 1000
//!   在 2255 年之前都满足；万一越界（时钟异常），退回 `[FALLBACK_MIN_ID, MAX_SAFE_ID]` 内的随机值
//! - 一个事务里连续新建多条（从文件批量导入子任务）用 [`batch_id_generator`]：同一毫秒里随机后缀可能重复，
//!   它保证这一批 id 严格递增、互不相同
//!
//! 随机数只求"不撞号"、不用于安全场景：用标准库 `RandomState`（每个实例的种子不同）混入计数与纳秒，
//! 不为此引入新的依赖。

#[cfg(test)]
use mini_todo_protocol::ids::fallback_id;
pub use mini_todo_protocol::ids::{
    compose_id, new_id, FALLBACK_MIN_ID, MAX_ID_ATTEMPTS, MAX_SAFE_ID,
};

/// 非加密的随机 u64（只求不撞号）
pub(crate) fn random_u64() -> u64 {
    mini_todo_protocol::ids::random_u64()
}

/// 主键（或唯一键）冲突：换一个 id 重试的条件（与 cloud `repo::is_primary_key_conflict` 相同）
pub fn is_primary_key_conflict(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(err, _)
            if err.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                || err.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    )
}

/// 用 `next_id` 生成 id 并调用 `insert`（普通 INSERT）；主键冲突时换一个 id 重试，最多 [`MAX_ID_ATTEMPTS`] 次。
/// 其它错误立即返回。成功返回最终使用的 id。
pub fn insert_with_fresh_id(
    mut next_id: impl FnMut() -> i64,
    mut insert: impl FnMut(i64) -> rusqlite::Result<()>,
) -> rusqlite::Result<i64> {
    let mut last_err = None;
    for _ in 0..MAX_ID_ATTEMPTS {
        let id = next_id();
        match insert(id) {
            Ok(()) => return Ok(id),
            Err(e) if is_primary_key_conflict(&e) => {
                log::debug!("[ids] id {} 已被占用，换一个重试", id);
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.expect("MAX_ID_ATTEMPTS > 0"))
}

/// 同一批（一个事务里连续新建多条）的 id 生成器：每次取 [`new_id`]，不大于这一批上一个 id 时改用上一个 + 1。
///
/// 同一毫秒里连续生成时随机后缀可能相同或变小（插入很快时一毫秒能建几十上百条，生日问题下撞号很常见），
/// 只靠 [`insert_with_fresh_id`] 重试的话这一毫秒的号段越占越满、重试也越容易失败；这样这一批里互不相同，
/// 仍落在时间型 id 的范围里（最多顺延到后面几毫秒的号段）。与本机已有记录撞号仍交给 [`insert_with_fresh_id`]。
pub fn batch_id_generator() -> impl FnMut() -> i64 {
    batch_ids_from(new_id)
}

/// [`batch_id_generator`] 换一个"新值"来源（测试用来模拟时钟停住 / 后缀重复）
pub(crate) fn batch_ids_from(mut fresh: impl FnMut() -> i64) -> impl FnMut() -> i64 {
    let mut last = 0;
    move || {
        let id = next_batch_id(last, fresh());
        last = id;
        id
    }
}

/// [`batch_id_generator`] 的一步：`fresh` 大于 `last` 时用 `fresh`，否则 `last + 1`；
/// `last` 已到 [`MAX_SAFE_ID`]（时钟异常、走了越界兜底）时不再 +1，直接用 `fresh`（撞号交给重试）
fn next_batch_id(last: i64, fresh: i64) -> i64 {
    if fresh > last || last >= MAX_SAFE_ID {
        fresh
    } else {
        last + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use rusqlite::Connection;

    fn millis(y: i32, m: u32, d: u32) -> i64 {
        Utc.with_ymd_and_hms(y, m, d, 0, 0, 0)
            .unwrap()
            .timestamp_millis()
    }

    /// 与 cloud `ids_are_js_safe_until_2255` 同一组断言：两端算法一致
    #[test]
    fn ids_are_js_safe_until_2255() {
        let now = new_id();
        assert!(now > FALLBACK_MIN_ID && now <= MAX_SAFE_ID, "{now}");
        assert!(compose_id(millis(2026, 10, 2), 999).unwrap() < 2_000_000_000_000_000);
        assert!(compose_id(millis(2255, 1, 1), 999).is_some());
        assert_eq!(
            compose_id(millis(2256, 1, 1), 0),
            None,
            "越界时不生成不安全的 id"
        );
        assert_eq!(compose_id(i64::MAX, 0), None);
        assert_eq!(compose_id(0, 0), None, "0 不是合法 id");
        assert_eq!(
            compose_id(1_731_000_000_000, 123),
            Some(1_731_000_000_000_123)
        );
    }

    #[test]
    fn new_ids_use_the_current_millisecond_and_a_suffix_below_1000() {
        let before = Utc::now().timestamp_millis();
        let id = new_id();
        let after = Utc::now().timestamp_millis();
        assert!((before * 1000..=after * 1000 + 999).contains(&id), "{id}");
        // 同一毫秒内连续生成：后缀随机，不保证不同，但不应总是相同
        let ids: std::collections::HashSet<i64> = (0..50).map(|_| new_id()).collect();
        assert!(ids.len() > 1, "{ids:?}");
    }

    #[test]
    fn fallback_ids_stay_in_the_safe_range() {
        for r in [0, 1, u64::MAX, u64::MAX / 2, 7_007_199_254_740_991] {
            let id = fallback_id(r);
            assert!((FALLBACK_MIN_ID..=MAX_SAFE_ID).contains(&id), "{r} -> {id}");
        }
    }

    #[test]
    fn batch_ids_strictly_increase_within_the_time_based_range() {
        // 后缀相同 / 变小 / 时钟回拨：顺延到上一个 + 1
        assert_eq!(
            next_batch_id(0, 1_731_000_000_000_500),
            1_731_000_000_000_500
        );
        assert_eq!(
            next_batch_id(1_731_000_000_000_500, 1_731_000_000_000_500),
            1_731_000_000_000_501
        );
        assert_eq!(
            next_batch_id(1_731_000_000_000_500, 1_731_000_000_000_017),
            1_731_000_000_000_501
        );
        assert_eq!(
            next_batch_id(1_731_000_000_000_999, 1_731_000_000_000_999),
            1_731_000_000_001_000,
            "可以顺延进下一毫秒的号段"
        );
        // 新的一毫秒：直接用新值
        assert_eq!(
            next_batch_id(1_731_000_000_000_501, 1_731_000_000_001_042),
            1_731_000_000_001_042
        );
        // 已到安全上限：不越界，交给 insert_with_fresh_id 的重试
        assert_eq!(
            next_batch_id(MAX_SAFE_ID, FALLBACK_MIN_ID + 7),
            FALLBACK_MIN_ID + 7
        );

        let before = Utc::now().timestamp_millis();
        let mut next = batch_id_generator();
        let ids: Vec<i64> = (0..2000).map(|_| next()).collect();
        assert!(ids.windows(2).all(|w| w[1] > w[0]), "严格递增");
        assert!(ids[0] >= before * 1000, "{}", ids[0]);
        assert!(*ids.last().unwrap() <= MAX_SAFE_ID);
    }

    fn mem_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
            .unwrap();
        c
    }

    fn insert(c: &Connection, id: i64, v: &str) -> rusqlite::Result<()> {
        c.execute(
            "INSERT INTO t (id, v) VALUES (?1, ?2)",
            rusqlite::params![id, v],
        )
        .map(|_| ())
    }

    #[test]
    fn conflicting_id_is_regenerated_without_overwriting() {
        let c = mem_db();
        insert(&c, 100, "existing").unwrap();
        let mut candidates = vec![100, 100, 200].into_iter();
        let id = insert_with_fresh_id(|| candidates.next().unwrap(), |id| insert(&c, id, "new"))
            .unwrap();
        assert_eq!(id, 200);
        let existing: String = c
            .query_row("SELECT v FROM t WHERE id = 100", [], |r| r.get(0))
            .unwrap();
        assert_eq!(existing, "existing", "已有记录不能被覆盖");
    }

    #[test]
    fn gives_up_after_bounded_attempts_and_propagates_other_errors() {
        let c = mem_db();
        insert(&c, 1, "x").unwrap();
        let mut calls = 0;
        let err = insert_with_fresh_id(
            || 1,
            |id| {
                calls += 1;
                insert(&c, id, "y")
            },
        )
        .unwrap_err();
        assert!(is_primary_key_conflict(&err));
        assert_eq!(calls, MAX_ID_ATTEMPTS);

        let mut calls = 0;
        let err = insert_with_fresh_id(
            || 2,
            |_| {
                calls += 1;
                c.execute("INSERT INTO no_such_table VALUES (1)", [])
                    .map(|_| ())
            },
        )
        .unwrap_err();
        assert!(!is_primary_key_conflict(&err));
        assert_eq!(calls, 1);
    }
}
