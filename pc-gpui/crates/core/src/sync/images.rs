//! 同步图片传输（K5）：本地 ↔ WebDAV 有限并发下载与上传，仅传输被引用的安全文件名图片。

use super::doc::SyncData;
use crate::db::paths::is_safe_image_name;
use crate::services::webdav::WebDavClient;
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

pub(super) const REMOTE_IMAGES_DIR: &str = "/mini-todo/images";

/// 单次同步里图片并发下载 / 上传的最大线程数
const IMAGE_TRANSFER_CONCURRENCY: usize = 4;

fn remote_image_path(name: &str) -> String {
    format!("{}/{}", REMOTE_IMAGES_DIR, name)
}

/// 一次同步里的图片传输状态
pub(super) struct ImageTransfer<'a> {
    client: &'a WebDavClient,
    dir: &'a Path,
    /// 已确认存在于远端的图片名（PROPFIND 列表 + 本次上传成功的）
    remote_known: BTreeSet<String>,
    /// 本次上传的结果：`None` = 本次没有核对过，`Some(true)` = 还有图片没能确认已在远端
    /// （同步收尾时落库，见 `settings::KEY_IMAGES_PENDING`）
    pub upload_pending: Option<bool>,
    tried_download: HashSet<String>,
    pub uploaded: u32,
    pub downloaded: u32,
}

impl<'a> ImageTransfer<'a> {
    pub(super) fn new(client: &'a WebDavClient, dir: &'a Path) -> Self {
        Self {
            client,
            dir,
            remote_known: BTreeSet::new(),
            upload_pending: None,
            tried_download: HashSet::new(),
            uploaded: 0,
            downloaded: 0,
        }
    }

    /// 本地图片目录里名字安全的文件；目录还没建 = 没有图片
    fn local_names(&self) -> std::io::Result<Vec<String>> {
        let entries = match std::fs::read_dir(self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|name| {
                let ok = is_safe_image_name(name);
                if !ok && !name.starts_with('.') {
                    log::warn!("[sync] 跳过文件名不安全的本地图片: {:?}", name);
                }
                ok
            })
            .collect();
        names.sort();
        Ok(names)
    }

    /// 下载远端列出、本地缺失、且仍被本地待办 / 子任务引用的图片（最多 4 路有限并发）；失败只记日志。
    ///
    /// 没被引用的不下载：远端清单是各端的并集、只增不减，否则「清理未引用图片」删掉的旧图每次同步都会被下载回来。
    /// 必须在合并之后调用（引用按合并后的本地库算，远端新来的待办引用的图片照常下载）。
    /// `referenced` 要扫描全部描述，只在确有缺失图片时才调用；扫描失败时退回按远端清单全部下载。
    pub(super) fn download_missing(
        &mut self,
        names: &[String],
        referenced: impl FnOnce() -> Result<HashSet<String>, String>,
    ) {
        let mut pending: Vec<String> = Vec::new();
        for name in names {
            if !is_safe_image_name(name) {
                log::warn!("[sync] 跳过文件名不安全的远端图片: {:?}", name);
                continue;
            }
            if self.tried_download.contains(name) || self.dir.join(name).exists() {
                continue;
            }
            pending.push(name.clone());
        }
        if pending.is_empty() {
            return;
        }
        match referenced() {
            Ok(set) => {
                let before = pending.len();
                pending.retain(|name| set.contains(name));
                let skipped = before - pending.len();
                if skipped > 0 {
                    log::info!("[sync] 跳过 {skipped} 张没有被任何待办 / 子任务引用的远端图片");
                }
            }
            Err(e) => log::warn!("[sync] {e}，按远端清单下载全部缺失图片"),
        }
        // 只记真正尝试过的：本轮 412 重试时新合并进来的待办引用了先前跳过的图片，仍能下载
        pending.retain(|name| self.tried_download.insert(name.clone()));
        if pending.is_empty() {
            return;
        }
        let workers = pending.len().min(IMAGE_TRANSFER_CONCURRENCY);
        let queue = std::sync::Mutex::new(pending.into_iter());
        let ok_count = AtomicU32::new(0);
        let client = self.client;
        let dir = self.dir;
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| loop {
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some(name) = next else { break };
                    let local = dir.join(&name);
                    match client.download_file(&remote_image_path(&name), &local) {
                        Ok(true) => {
                            ok_count.fetch_add(1, Ordering::Relaxed);
                        }
                        Ok(false) => log::warn!("[sync] 远端缺少图片 {}", name),
                        Err(e) => log::warn!("[sync] 下载图片 {} 失败: {}", name, e),
                    }
                });
            }
        });
        self.downloaded += ok_count.load(Ordering::Relaxed);
    }

    /// 上传远端缺失且被当前待办 / 子任务引用的本地图片（每次同步只做一次，最多 4 路有限并发）。
    ///
    /// 未被引用的本地孤儿图片（如草稿取消保存或删除待办后残留）不上传，避免污染只增不减的远端
    /// `images` 清单；引用扫描失败时退回上传全部合法本地图片。远端清单用一次 PROPFIND Depth 1，
    /// 失败时退化为逐个 HEAD；单张失败只记日志，不阻断同步，结果记在 [`Self::upload_pending`]。
    /// 真的要开始传之前先调 `before_upload`（落下"待上传"标记）。
    pub(super) fn upload_missing(
        &mut self,
        referenced: impl FnOnce() -> Result<HashSet<String>, String>,
        before_upload: impl FnOnce(),
    ) {
        if self.upload_pending.is_none() {
            let pending = self.try_upload_missing(referenced, before_upload);
            self.upload_pending = Some(pending);
        }
    }

    /// [`Self::upload_missing`] 本体；返回是否还有没能确认已在远端的图片。
    ///
    /// 每次都按"现在本地有、且仍被引用"重新算要传哪些，不记具体文件名：引用没了、本地文件删了的图片自然不再算遗留
    fn try_upload_missing(
        &mut self,
        referenced: impl FnOnce() -> Result<HashSet<String>, String>,
        before_upload: impl FnOnce(),
    ) -> bool {
        let mut names = match self.local_names() {
            Ok(names) => names,
            Err(e) => {
                log::warn!("[sync] 读取本地图片目录失败，本次不上传图片: {}", e);
                return true;
            }
        };
        if names.is_empty() {
            return false;
        }
        match referenced() {
            Ok(set) => {
                let before = names.len();
                names.retain(|name| set.contains(name));
                let skipped = before - names.len();
                if skipped > 0 {
                    log::info!("[sync] 跳过上传 {skipped} 张没有被任何待办 / 子任务引用的本地图片");
                }
            }
            Err(e) => log::warn!("[sync] {e}，按目录清单上传全部本地图片"),
        }
        if names.is_empty() {
            return false;
        }
        let listing: Option<HashSet<String>> = match self.client.list_names(REMOTE_IMAGES_DIR) {
            Ok(list) => Some(list.into_iter().collect()),
            Err(e) => {
                log::warn!("[sync] 列出远端图片失败，改为逐个检查: {}", e);
                None
            }
        };
        if let Some(list) = &listing {
            self.remote_known
                .extend(list.iter().filter(|n| is_safe_image_name(n)).cloned());
        }

        let mut unchecked = false;
        let mut to_upload: Vec<String> = Vec::new();
        for name in names {
            let present = match &listing {
                Some(list) => list.contains(&name),
                None => match self.client.exists(&remote_image_path(&name)) {
                    Ok(present) => present,
                    Err(e) => {
                        log::warn!("[sync] 检查远端图片 {} 失败，本次跳过: {}", name, e);
                        unchecked = true;
                        continue;
                    }
                },
            };
            if present {
                self.remote_known.insert(name);
            } else {
                to_upload.push(name);
            }
        }
        if to_upload.is_empty() {
            return unchecked;
        }
        before_upload();
        // 多图并发上传前先确保远端目录已存在，避免多个线程同时触发 404 → MKCOL 竞争
        if to_upload.len() > 1 {
            let _ = self.client.ensure_dir(REMOTE_IMAGES_DIR);
        }
        let wanted = to_upload.len();
        let workers = wanted.min(IMAGE_TRANSFER_CONCURRENCY);
        let queue = std::sync::Mutex::new(to_upload.into_iter());
        let uploaded_names = std::sync::Mutex::new(Vec::<String>::new());
        let client = self.client;
        let dir = self.dir;
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| loop {
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some(name) = next else { break };
                    match client.upload_file(
                        &remote_image_path(&name),
                        &dir.join(&name),
                        REMOTE_IMAGES_DIR,
                    ) {
                        Ok(()) => {
                            uploaded_names
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(name);
                        }
                        Err(e) => log::warn!("[sync] 上传图片 {} 失败: {}", name, e),
                    }
                });
            }
        });
        let done = uploaded_names
            .into_inner()
            .unwrap_or_else(|e| e.into_inner());
        let failed = done.len() < wanted;
        self.uploaded += done.len() as u32;
        self.remote_known.extend(done);
        unchecked || failed
    }

    /// 本次核对 / 上传图片之后，是否需要为它们再传一次文档：其它设备（含旧版本）只按文档的 `images` 清单下载，
    /// 远端文档没变时它们连清单都不会再看
    pub(super) fn needs_doc_upload(&self, remote: &SyncData) -> bool {
        if self.uploaded > 0 {
            return true;
        }
        let listed: HashSet<&str> = remote.images.iter().map(String::as_str).collect();
        self.remote_known
            .iter()
            .any(|name| !listed.contains(name.as_str()))
    }

    /// 上传文档里的图片清单：远端原清单 ∪ 已知存在于远端的图片（只保留安全文件名）
    pub(super) fn merged_list(&self, remote: Option<&SyncData>) -> Vec<String> {
        let mut names = self.remote_known.clone();
        if let Some(r) = remote {
            names.extend(r.images.iter().filter(|n| is_safe_image_name(n)).cloned());
        }
        names.into_iter().collect()
    }
}
