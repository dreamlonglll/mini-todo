//! 可选端到端加密（`config.toml` 的 `sync_passphrase`）与同步基准的绑定。
//!
//! 基准 ETag 命中 304 时远端既不下载也不解密，推送接着就 `If-Match` 覆盖它。所以基准只有在
//! "得到它时用的口令 = 现在配置的口令"时才能用：口令改了、去掉了、新加了之后，必须先拿到远端
//! 全文并用现在的口令解开，否则密文会被明文、或被错误口令加密的内容覆盖，其它设备全都解不开。
//!
//! 做法：meta 里存一个口令校验值（[`mk::PASSPHRASE_CHECK`]），本进程第一次用基准之前与配置
//! 比对（口令只在启动时读一次，进程内不会变）。对不上就在同一事务里作废基准 ETag 并换上新的
//! 校验值。之后只有"全文解开并合并"或"合并后上传成功"才会重新记下基准，所以作废之后哪怕还没
//! GET 就崩溃、或 WebDAV 离线期间重启多次，下一次 GET 仍然是无条件的，绕不过去。

use anyhow::Context as _;
use mini_todo_protocol::crypto;
use tracing::info;

use crate::db::repo::{self, meta_keys as mk};
use crate::sync::SyncCtx;

/// 校验值里加密的固定内容。校验值就是用口令加密它得到的封包（随机盐 + PBKDF2），不存口令的
/// 快速哈希：拿到 data.db 的人猜口令的代价与猜远端密文相同。
const CHECK_PLAINTEXT: &[u8] = b"minitodo-cloud passphrase check";

/// 校验值的存储形式：加密封包的 JSON 字节数组；没有口令时是 `null`。
fn new_check(passphrase: Option<&str>) -> anyhow::Result<String> {
    let sealed = passphrase
        .map(|p| crypto::encrypt(CHECK_PLAINTEXT, p))
        .transpose()
        .map_err(|e| anyhow::anyhow!("生成口令校验值失败: {}", e))?;
    Ok(serde_json::to_string(&sealed)?)
}

/// 存着的校验值是否对应 `passphrase`。没有校验值（旧库升级上来）或读不懂 = 未知，按不一致处理。
fn check_matches(stored: Option<&str>, passphrase: Option<&str>) -> bool {
    let sealed = stored.and_then(|raw| serde_json::from_str::<Option<Vec<u8>>>(raw).ok());
    match (sealed, passphrase) {
        (Some(None), None) => true,
        (Some(Some(sealed)), Some(p)) => {
            crypto::decrypt(&sealed, p).is_ok_and(|plain| plain == CHECK_PLAINTEXT)
        }
        _ => false,
    }
}

/// 保证基准与现在配置的口令对应（每个进程只比对一次，见模块注释）。读基准之前调用，
/// 只能在同步锁内。口令派生有意做得很慢，在数据库锁外算，不挡 API 请求。
pub(crate) fn bind_base_to_passphrase(ctx: &SyncCtx) -> anyhow::Result<()> {
    if ctx.base_bound.get().is_some() {
        return Ok(());
    }
    let passphrase = ctx.cfg.sync_passphrase.as_deref();
    let stored = ctx
        .db
        .with_conn(|c| repo::get_meta(c, mk::PASSPHRASE_CHECK))
        .context("读口令校验值失败")?;
    if !check_matches(stored.as_deref(), passphrase) {
        let check = new_check(passphrase)?;
        ctx.db
            .with_conn(|c| -> rusqlite::Result<()> {
                let tx = c.transaction()?;
                repo::delete_meta(&tx, mk::BASE_ETAG)?;
                repo::set_meta(&tx, mk::PASSPHRASE_CHECK, &check)?;
                tx.commit()
            })
            .context("作废同步基准失败")?;
        info!(
            target: "minitodo_cloud::sync",
            "sync_passphrase 与上次运行时不同（或首次记录）：先全量拉取并用现在的口令验证远端，再允许推送"
        );
    }
    let _ = ctx.base_bound.set(());
    Ok(())
}

/// 远端是密文而本地没配口令。
pub(crate) fn passphrase_missing_error() -> anyhow::Error {
    anyhow::anyhow!(
        "远端 sync-data 已加密，但 config.toml 没有配置 sync_passphrase；\
         填上与 PC / 手机相同的加密口令后重启服务，在此之前本地改动不会上传"
    )
}

/// 取出远端 sync-data 的 gzip 内容，返回 `(内容, 远端是否密文)`；明文原样返回。
pub(crate) fn open_remote_body(
    body: Vec<u8>,
    passphrase: Option<&str>,
) -> anyhow::Result<(Vec<u8>, bool)> {
    if !crypto::is_encrypted(&body) {
        return Ok((body, false));
    }
    let passphrase = passphrase.ok_or_else(passphrase_missing_error)?;
    let gzipped = crypto::decrypt(&body, passphrase).map_err(|e| {
        anyhow::anyhow!(
            "config.toml 的 sync_passphrase 解不开远端 sync-data，\
             改成与 PC / 手机相同的加密口令后重启服务，在此之前本地改动不会上传: {}",
            e
        )
    })?;
    Ok((gzipped, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_only_matches_the_same_passphrase() {
        let none = new_check(None).unwrap();
        assert!(check_matches(Some(&none), None));
        assert!(!check_matches(Some(&none), Some("a")));

        let a = new_check(Some("a")).unwrap();
        assert!(check_matches(Some(&a), Some("a")));
        assert!(!check_matches(Some(&a), Some("b")));
        assert!(!check_matches(Some(&a), None));

        for unknown in [None, Some(""), Some("garbage"), Some("[1,2,3]")] {
            assert!(!check_matches(unknown, Some("a")), "{:?}", unknown);
        }
        assert!(
            !check_matches(None, None),
            "旧库没有校验值：未知，不等于没口令"
        );
    }
}
