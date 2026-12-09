//! 版本检查（旧 `appStore.checkForUpdates`）：GitHub 最新 release 的 `tag_name` 比当前版本新 →
//! 同步写入 `AppState.has_update / latest_version / release_url`（标题栏红点与设置页新版本徽标）
//! 以及 `services::updater::Updater`（版本更新弹窗的日志、资产匹配与静默更新状态机）。失败静默（只记日志）。
//! 启动检查（[`check_for_updates`]）、设置「关于 → 检查更新」（[`check`]）共用这一份实现。
//!
//! debug 构建可用 `MINI_TODO_DEBUG_LATEST_VERSION=v9.9.9` 跳过网络、直接当作最新版本（截图 / 冒烟用；release 忽略）。

use std::cmp::Ordering;

use gpui_kit::{App, Task};
use serde::Deserialize;

use crate::services::updater::Updater;
use crate::state::{APP_VERSION, AppState, GITHUB_OWNER, GITHUB_REPO};
use crate::util::version::compare_versions;

#[derive(Debug, Clone, Deserialize)]
struct RawReleaseAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<RawReleaseAsset>,
}

/// GitHub Release 中的单个可下载资产
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    /// GitHub API 可选返回的摘要（如 `"sha256:<64位hex>"`）
    pub digest: Option<String>,
}

/// GitHub 最新正式版元数据
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRelease {
    pub tag_name: String,
    /// 去掉前导 `v` / `V` 后的纯版本号
    pub version: String,
    pub html_url: Option<String>,
    /// GitHub Release 原始 Markdown 说明（远程 `assets/changelog.md` 拉取失败时的回退内容）
    pub body: String,
    /// ISO-8601 发布时间（如 `2026-12-03T12:00:00Z`）
    pub published_at: Option<String>,
    pub assets: Vec<ReleaseAsset>,
    /// 是否由 `MINI_TODO_DEBUG_LATEST_VERSION` 构造（不联网拉取远端 `changelog.md`）
    pub is_debug_override: bool,
}

impl UpdateRelease {
    /// 展示用版本号（统一带前导 `v`，如 `v3.2.3`）
    pub fn display_version(&self) -> String {
        format!("v{}", self.version)
    }

    /// 发布日期（取 `published_at` 前 10 位 `YYYY-MM-DD`）
    pub fn published_date(&self) -> Option<&str> {
        let raw = self.published_at.as_deref()?.trim();
        let date = raw.get(..10)?;
        let bytes = date.as_bytes();
        if bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        {
            Some(date)
        } else {
            None
        }
    }
}

/// 去掉前导 `v` / `V` 与首尾空白
pub fn normalize_version(tag: &str) -> String {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix(['v', 'V'])
        .unwrap_or(trimmed)
        .to_string()
}

/// 检查结果：有新版本时 `Some((版本, 发布页))`
pub type UpdateInfo = Option<(String, Option<String>)>;

fn latest_release_url() -> String {
    if let Some(url) = debug_update_api_url() {
        return url;
    }
    format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest")
}

/// 仅 debug 构建生效：把 `/releases/latest` 指向本机回环 mock 服务（E2E 测试用；release 恒为 `None`）
pub(crate) fn debug_update_api_url() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("MINI_TODO_DEBUG_UPDATE_API_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| v.starts_with("http://127.0.0.1:") || v.starts_with("http://localhost:"))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Release 页面（有检查结果时用它的 `html_url`，否则仓库的 releases 列表；旧 `getReleasesUrl`）
pub fn releases_url(cx: &App) -> String {
    AppState::global(cx)
        .read(cx)
        .release_url
        .clone()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases"))
}

fn debug_override() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("MINI_TODO_DEBUG_LATEST_VERSION")
            .ok()
            .filter(|v| !v.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn into_update_release(raw: RawRelease) -> UpdateRelease {
    let tag_name = raw.tag_name.trim().to_string();
    let version = normalize_version(&tag_name);
    let html_url = raw
        .html_url
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    let body = raw.body.unwrap_or_default().trim().to_string();
    let published_at = raw
        .published_at
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let assets = raw
        .assets
        .into_iter()
        .filter_map(|a| {
            let name = a.name.trim().to_string();
            let download_url = a.browser_download_url.trim().to_string();
            if name.is_empty() || download_url.is_empty() {
                return None;
            }
            let digest = a
                .digest
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty());
            Some(ReleaseAsset {
                name,
                download_url,
                size: a.size,
                digest,
            })
        })
        .collect();
    UpdateRelease {
        tag_name,
        version,
        html_url,
        body,
        published_at,
        assets,
        is_debug_override: false,
    }
}

fn fetch_latest() -> Result<UpdateRelease, String> {
    if let Some(tag) = debug_override() {
        let tag_name = tag.trim().to_string();
        let version = normalize_version(&tag_name);
        return Ok(UpdateRelease {
            tag_name,
            version,
            html_url: None,
            body: String::new(),
            published_at: None,
            assets: Vec::new(),
            is_debug_override: true,
        });
    }
    let raw: RawRelease = mini_todo_core::services::http::get_json(
        &latest_release_url(),
        Some("application/vnd.github.v3+json"),
    )
    .map_err(|e| {
        if let Some(status) = e.strip_prefix("HTTP ") {
            format!("GitHub 返回 {status}")
        } else {
            e
        }
    })?;
    Ok(into_update_release(raw))
}

/// 后台检查一次；有新版本时写进 `AppState` 与 `Updater`（返回值同时给设置页「检查更新」用）
pub fn check(cx: &mut App) -> Task<Result<UpdateInfo, String>> {
    let task = crate::db::spawn_io(cx, "update-check", fetch_latest);
    cx.spawn(async move |cx| {
        let release = task.await?;
        if compare_versions(&release.tag_name, APP_VERSION) != Ordering::Greater {
            return Ok(None);
        }
        let info = (release.tag_name.clone(), release.html_url.clone());
        cx.update(|cx| {
            AppState::global(cx).update(cx, |state, cx| {
                state.set_update_info(release.tag_name.clone(), release.html_url.clone(), cx);
            });
            Updater::set_release(release, cx);
        });
        Ok(Some(info))
    })
}

/// 启动时检查（不阻塞、失败静默）
pub fn check_for_updates(cx: &mut App) {
    let task = check(cx);
    cx.spawn(async move |_| match task.await {
        Ok(Some((version, _))) => log::info!("[update] 发现新版本 {version}"),
        Ok(None) => log::info!("[update] 已是最新版本 v{APP_VERSION}"),
        Err(e) => log::info!("[update] 检查更新失败（忽略）: {e}"),
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_release_json_with_assets_and_body() {
        let json = r###"{
            "tag_name": "v3.2.3",
            "html_url": "https://github.com/dreamlonglll/mini-todo/releases/tag/v3.2.3",
            "body": "## 更新内容\n\n- 新增应用内静默更新",
            "published_at": "2026-12-09T01:23:45Z",
            "assets": [
                {
                    "name": "mini-todo_3.2.3_x64-setup.exe",
                    "browser_download_url": "https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.3/mini-todo_3.2.3_x64-setup.exe",
                    "size": 25165824,
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                },
                {
                    "name": "",
                    "browser_download_url": "https://github.com/ignored"
                }
            ]
        }"###;
        let raw: RawRelease = serde_json::from_str(json).unwrap();
        let release = into_update_release(raw);
        assert_eq!(release.tag_name, "v3.2.3");
        assert_eq!(release.version, "3.2.3");
        assert_eq!(release.display_version(), "v3.2.3");
        assert_eq!(release.published_date(), Some("2026-12-09"));
        assert_eq!(release.assets.len(), 1);
        assert_eq!(release.assets[0].name, "mini-todo_3.2.3_x64-setup.exe");
        assert_eq!(release.assets[0].size, 25_165_824);
        assert!(release.assets[0].digest.is_some());
    }
}
