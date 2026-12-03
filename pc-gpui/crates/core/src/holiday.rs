//! 法定节假日 / 调休数据（原 `commands/holiday.rs`，日历视图用）。
//!
//! 策略（缓存优先 + TTL 刷新 + 镜像兜底）：
//! - 历史年份（`< 今年`）：法定节假日不再变化，命中本地缓存 `<数据目录>/holidays/{year}.json` 直接返回，不联网；
//! - 当年及未来年份：命中本地缓存且在 TTL（7 天）内直接返回，避免打开日历时卡在 GitHub 网络超时上；
//! - 缓存缺失或已过期时联网拉取（先直连 `raw.githubusercontent.com`，失败自动回退到 jsDelivr CDN 镜像），
//!   成功则更新本地缓存；全部源均失败且存在旧缓存时优雅降级返回旧缓存，无缓存才报错。
//!
//! 复用 [`crate::services::http::shared_client`]（阻塞调用，放后台线程执行，不能在 tokio runtime 上下文里调用）。

use chrono::{Datelike as _, Local};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 节假日信息
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HolidayInfo {
    /// `YYYY-MM-DD`
    pub date: String,
    pub name: String,
    /// true = 放假，false = 调休上班
    pub is_off_day: bool,
}

/// NateScarlet/holiday-cn 数据格式
#[derive(Debug, Deserialize)]
struct HolidayCnResponse {
    days: Vec<HolidayCnDay>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HolidayCnDay {
    name: String,
    date: String,
    is_off_day: bool,
}

/// 当年及未来年份缓存有效期（7 天）；历史年份缓存永不过期
const CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

fn source_urls(year: i32) -> [String; 2] {
    [
        format!(
            "https://raw.githubusercontent.com/NateScarlet/holiday-cn/master/{}.json",
            year
        ),
        format!(
            "https://cdn.jsdelivr.net/gh/NateScarlet/holiday-cn@master/{}.json",
            year
        ),
    ]
}

/// 节假日缓存目录
fn cache_dir() -> PathBuf {
    crate::db::paths::app_data_dir().join("holidays")
}

fn cache_path(dir: &Path, year: i32) -> PathBuf {
    dir.join(format!("{}.json", year))
}

struct CachedHolidays {
    items: Vec<HolidayInfo>,
    modified: Option<SystemTime>,
}

/// 从本地缓存读取节假日数据及修改时间
fn read_cache(dir: &Path, year: i32) -> Option<CachedHolidays> {
    let path = cache_path(dir, year);
    let data = std::fs::read_to_string(&path).ok()?;
    let items: Vec<HolidayInfo> = serde_json::from_str(&data).ok()?;
    let modified = std::fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok());
    Some(CachedHolidays { items, modified })
}

/// 判断缓存是否仍然新鲜（空数组不视为新鲜缓存，便于补拉新发布年份的数据）
fn is_cache_fresh(
    year: i32,
    current_year: i32,
    cached: &CachedHolidays,
    ttl: Duration,
    now: SystemTime,
) -> bool {
    if cached.items.is_empty() {
        return false;
    }
    if year < current_year {
        return true;
    }
    if ttl.is_zero() {
        return false;
    }
    cached
        .modified
        .and_then(|m| now.duration_since(m).ok())
        .is_some_and(|age| age < ttl)
}

/// 将节假日数据原子写入本地缓存（失败只是少了离线兜底，不报错）
fn write_cache(dir: &Path, year: i32, holidays: &[HolidayInfo]) {
    let _ = std::fs::create_dir_all(dir);
    if let Ok(data) = serde_json::to_string(holidays) {
        let target = cache_path(dir, year);
        let temp = dir.join(format!(".{}.json.part", year));
        if std::fs::write(&temp, data).is_ok() && std::fs::rename(&temp, &target).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
    }
}

/// 从单个 URL 获取节假日数据（复用进程级共享 HTTP 客户端）
fn fetch_from_url(url: &str) -> Result<Vec<HolidayInfo>, String> {
    let api_response: HolidayCnResponse = crate::services::http::get_json(url, None)?;
    Ok(api_response
        .days
        .into_iter()
        .map(|day| HolidayInfo {
            date: day.date,
            name: day.name,
            is_off_day: day.is_off_day,
        })
        .collect())
}

/// 依次尝试多个数据源，任一成功即返回
fn fetch_from_sources(urls: &[String]) -> Result<Vec<HolidayInfo>, String> {
    let mut last_err = String::from("没有可用的节假日数据源");
    for (idx, url) in urls.iter().enumerate() {
        match fetch_from_url(url) {
            Ok(holidays) => return Ok(holidays),
            Err(err) => {
                if idx + 1 < urls.len() {
                    log::debug!("[holiday] 数据源 {} 获取失败（{}），尝试备用镜像", url, err);
                }
                last_err = err;
            }
        }
    }
    Err(last_err)
}

/// 指定年份的节假日（`fetch_holidays`）：缓存优先，历史年份不联网，当年/未来年份按 TTL 刷新，失败回退旧缓存。阻塞。
pub fn fetch(year: i32) -> Result<Vec<HolidayInfo>, String> {
    let urls = source_urls(year);
    fetch_with_options(
        year,
        &urls,
        &cache_dir(),
        Local::now().year(),
        CACHE_TTL,
        SystemTime::now(),
    )
}

fn fetch_with_options(
    year: i32,
    urls: &[String],
    cache: &Path,
    current_year: i32,
    ttl: Duration,
    now: SystemTime,
) -> Result<Vec<HolidayInfo>, String> {
    let cached = read_cache(cache, year);
    if let Some(ref entry) = cached {
        if is_cache_fresh(year, current_year, entry, ttl, now) {
            return Ok(entry.items.clone());
        }
    }

    match fetch_from_sources(urls) {
        Ok(holidays) => {
            if !holidays.is_empty() {
                write_cache(cache, year, &holidays);
            }
            Ok(holidays)
        }
        Err(network_err) => {
            log::warn!("Network fetch failed for year {}: {}", year, network_err);
            if let Some(entry) = cached {
                log::info!("Using cached holiday data for year {}", year);
                Ok(entry.items)
            } else {
                Err(format!(
                    "Failed to fetch holidays and no local cache: {}",
                    network_err
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "mini-todo-holiday-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 起一个只回应一次的本地 HTTP 服务，返回 (URL, 请求计数)
    fn serve_once(status: u16, body: &'static str) -> (String, Arc<AtomicUsize>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/2026.json", server.server_addr());
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        std::thread::spawn(move || {
            if let Ok(request) = server.recv() {
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let _ = request
                    .respond(tiny_http::Response::from_string(body).with_status_code(status));
            }
        });
        (url, hits)
    }

    const SAMPLE: &str = r#"{
        "$schema": "https://raw.githubusercontent.com/NateScarlet/holiday-cn/master/schema.json",
        "$id": "https://raw.githubusercontent.com/NateScarlet/holiday-cn/master/2026.json",
        "year": 2026,
        "papers": ["https://www.gov.cn/x"],
        "days": [
            {"name": "元旦", "date": "2026-01-01", "isOffDay": true},
            {"name": "春节", "date": "2026-02-14", "isOffDay": false}
        ]
    }"#;

    #[test]
    fn fresh_cache_short_circuits_network_and_expired_cache_falls_back_offline() {
        let cache = temp_dir("cache");
        let (ok_url, ok_hits) = serve_once(200, SAMPLE);
        let now = SystemTime::now();
        let got = fetch_with_options(2026, &[ok_url], &cache, 2026, CACHE_TTL, now).unwrap();
        assert_eq!(ok_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            got,
            vec![
                HolidayInfo {
                    date: "2026-01-01".to_string(),
                    name: "元旦".to_string(),
                    is_off_day: true
                },
                HolidayInfo {
                    date: "2026-02-14".to_string(),
                    name: "春节".to_string(),
                    is_off_day: false
                },
            ]
        );
        let cached = std::fs::read_to_string(cache.join("2026.json")).unwrap();
        assert!(cached.contains("\"isOffDay\":true"), "{cached}");

        // 缓存未过期：直接命中缓存，不发起网络请求
        let (unused_url, unused_hits) = serve_once(500, "should-not-be-called");
        let hit = fetch_with_options(
            2026,
            &[unused_url],
            &cache,
            2026,
            CACHE_TTL,
            SystemTime::now(),
        )
        .unwrap();
        assert_eq!(hit, got);
        assert_eq!(unused_hits.load(Ordering::SeqCst), 0, "有效缓存内不应联网");

        // 历史年份（< current_year）：即使 TTL=0 也直接走缓存不联网
        let (unused_past_url, past_hits) = serve_once(500, "should-not-be-called");
        let past_hit = fetch_with_options(
            2026,
            &[unused_past_url],
            &cache,
            2027,
            Duration::ZERO,
            SystemTime::now(),
        )
        .unwrap();
        assert_eq!(past_hit, got);
        assert_eq!(
            past_hits.load(Ordering::SeqCst),
            0,
            "历史年份命中缓存不应联网"
        );

        // 缓存过期且网络失败（500）：优雅回退旧缓存
        let (fail_url, fail_hits) = serve_once(500, "oops");
        let offline = fetch_with_options(
            2026,
            &[fail_url],
            &cache,
            2026,
            Duration::ZERO,
            SystemTime::now(),
        )
        .unwrap();
        assert_eq!(offline, got);
        assert_eq!(fail_hits.load(Ordering::SeqCst), 1);

        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn falls_back_to_mirror_source_when_primary_fails() {
        let cache = temp_dir("mirror");
        let (primary_url, primary_hits) = serve_once(503, "rate limited");
        let (mirror_url, mirror_hits) = serve_once(200, SAMPLE);
        let got = fetch_with_options(
            2026,
            &[primary_url, mirror_url],
            &cache,
            2026,
            CACHE_TTL,
            SystemTime::now(),
        )
        .unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(mirror_hits.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn failure_without_cache_is_an_error() {
        let cache = temp_dir("empty");
        let (url_404, _) = serve_once(404, "nope");
        let err = fetch_with_options(2031, &[url_404], &cache, 2026, CACHE_TTL, SystemTime::now())
            .unwrap_err();
        assert!(err.contains("no local cache"), "{err}");

        let (url_bad, _) = serve_once(200, "not json");
        let err = fetch_with_options(2031, &[url_bad], &cache, 2026, CACHE_TTL, SystemTime::now())
            .unwrap_err();
        assert!(err.contains("解析 JSON 失败"), "{err}");
        let _ = std::fs::remove_dir_all(&cache);
    }
}
