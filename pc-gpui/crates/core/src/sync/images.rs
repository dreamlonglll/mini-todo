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
    upload_done: bool,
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
            upload_done: false,
            tried_download: HashSet::new(),
            uploaded: 0,
            downloaded: 0,
        }
    }

    /// 本地图片目录里名字安全的文件
    fn local_names(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.dir) else {
            return Vec::new();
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
        names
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
    /// 失败时退化为逐个 HEAD；单张失败只记日志，不阻断同步。
    pub(super) fn upload_missing(
        &mut self,
        referenced: impl FnOnce() -> Result<HashSet<String>, String>,
    ) {
        if self.upload_done {
            return;
        }
        self.upload_done = true;

        let mut names = self.local_names();
        if names.is_empty() {
            return;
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
            return;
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

        let mut to_upload: Vec<String> = Vec::new();
        for name in names {
            let present = match &listing {
                Some(list) => list.contains(&name),
                None => match self.client.exists(&remote_image_path(&name)) {
                    Ok(present) => present,
                    Err(e) => {
                        log::warn!("[sync] 检查远端图片 {} 失败，本次跳过: {}", name, e);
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
            return;
        }
        // 多图并发上传前先确保远端目录已存在，避免多个线程同时触发 404 → MKCOL 竞争
        if to_upload.len() > 1 {
            let _ = self.client.ensure_dir(REMOTE_IMAGES_DIR);
        }
        let workers = to_upload.len().min(IMAGE_TRANSFER_CONCURRENCY);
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
        self.uploaded += done.len() as u32;
        self.remote_known.extend(done);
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
