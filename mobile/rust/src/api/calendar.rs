//! 日历：农历 / 节气 / 传统节日（core `lunar`，tyme4rs）与法定节假日（core `holiday`）。

use chrono::{Duration, NaiveDate};
use flutter_rust_bridge::frb;
use mini_todo_core::window_prefs::{self, WindowKey};
use mini_todo_core::{holiday, lunar};

use super::models::{HolidayInfo, LunarTextKind};

/// 日历格子里一天的农历信息
pub struct LunarDay {
    /// `YYYY-MM-DD`
    pub date: String,
    /// 格子里显示的文字：节日 > 节气 > 农历日（初一显示月份）
    pub text: String,
    pub kind: LunarTextKind,
    /// 完整农历日期（如「二〇二四年正月初一」）
    pub full_text: String,
}

/// 从 `start`（`YYYY-MM-DD`）起连续 `count` 天的农历信息（一个月网格一次取 42 天）
#[frb(sync)]
pub fn lunar_days(start: String, count: u32) -> Result<Vec<LunarDay>, String> {
    let first = NaiveDate::parse_from_str(&start, "%Y-%m-%d")
        .map_err(|_| format!("日期格式不对：{start}"))?;
    Ok((0..count.min(400))
        .map(|offset| {
            let date = first + Duration::days(i64::from(offset));
            let (text, kind) = lunar::lunar_display_text(date);
            LunarDay {
                date: date.format("%Y-%m-%d").to_string(),
                text,
                kind,
                full_text: lunar::lunar_info(date).full_text,
            }
        })
        .collect())
}

/// 某年的法定节假日与调休（网络优先，失败用本机缓存）
pub fn fetch_holidays(year: i32) -> Result<Vec<HolidayInfo>, String> {
    crate::state::db()?;
    holiday::fetch(year)
}

/// 日历的清单筛选：`None` = 全部清单（含以后新建的）；否则是一组现有清单的 id。
/// 设备本地（复用 PC 日历窗口的 `window_prefs`，key `calendar`），不同步
pub fn calendar_filter() -> Result<Option<Vec<i64>>, String> {
    let prefs = window_prefs::get_prefs(crate::state::db()?, WindowKey::Calendar)?;
    Ok(prefs.and_then(|p| p.calendar_filter))
}

/// 保存日历筛选，返回实际保存的值：去掉不存在的清单、去重升序，结果为空时回到 `None`（全部）。
/// "勾满 = 全部"由界面决定（同 PC），这里不判断
pub fn set_calendar_filter(filter: Option<Vec<i64>>) -> Result<Option<Vec<i64>>, String> {
    window_prefs::set_calendar_filter(crate::state::db()?, filter.as_deref())
}
