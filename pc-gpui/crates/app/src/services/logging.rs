//! 日志：与旧版 tauri-plugin-log 相同的文件位置与轮转规则。
//!
//! - 文件：`%LOCALAPPDATA%\com.tauri-app.mini-todo\logs\mini-todo.log`（Linux：`dirs::data_local_dir()` 下同名目录）；
//!   macOS：`~/Library/Logs/com.tauri-app.mini-todo/mini-todo.log`（2.5.0 mac 版 tauri-plugin-log `LogDir` 的位置，
//!   即 Tauri `app_log_dir()` 的 mac 分支，没有 `logs` 子目录）；
//!   开发专用数据隔离（`MINI_TODO_DATA_DIR`，仅 debug）时为 `<dir>/logs/mini-todo.log`
//! - 超过 2MB 轮转：当前文件改名为 `mini-todo_<YYYY-MM-DD_HH-MM-SS>.log`，只保留 1 份旧日志
//! - 本地时间；格式 `[YYYY-MM-DD][HH:MM:SS][target][LEVEL] message`
//! - 级别：本应用与 core 为 Info，其它 crate（GPUI / wgpu 等）为 Warn；同时输出到标准输出
//! - 已知无害的第三方错误降为 Debug（不落盘）：GPUI 的拖放图像助手 `IDropTargetHelper` 在拖放源的数据对象没有拖动图像时
//!   每次 DragEnter / DragOver / Drop 都报 `DV_E_FORMATETC`（"Invalid FORMATETC structure (0x80040064)"），不影响拖入
//! - panic 也记一条（[`install_panic_hook`]）：版本、线程名、源码位置、panic 消息；消息跨行时后面的行以 `    | ` 开头，与首行是同一条。
//!   不管这次 panic 最后让程序闪退，还是被 `catch_unwind` 接住（`db::spawn_io`、更新下载线程……，它们随后自己报"异常中止"），
//!   都只记这一条。不写回溯：release 版去掉了符号，回溯只剩一串地址，也没有留着能对上的调试信息；源码位置在 strip 之后仍在。
//!   访问违例、栈溢出这类原生崩溃不经过 panic hook，日志里没有
//!
//! release 版是 Windows 子系统程序（没有控制台；mac 从 Finder / Dock 启动同样看不到标准输出），日志必须落盘；
//! 业务代码统一用 `log::{info,warn,error}!`。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, TryLockError};
use std::time::Duration;

use log::{Level, LevelFilter, Log, Metadata, Record};

use crate::state::APP_VERSION;

/// 旧版 Tauri identifier（日志目录名沿用）
pub const LOG_IDENTIFIER: &str = "com.tauri-app.mini-todo";
pub const LOG_FILE_NAME: &str = "mini-todo.log";
const LOG_STEM: &str = "mini-todo";
/// 每条开头的时间
const STAMP_FORMAT: &str = "[%Y-%m-%d][%H:%M:%S]";
/// 单个日志文件上限（与旧版 `max_file_size(2 * 1024 * 1024)` 一致）
pub const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024;
/// 保留的旧日志份数（旧版 `RotationStrategy::KeepSome(1)`）
pub const KEEP_ROTATED: usize = 1;
/// 写 panic 时试几次锁、每次隔多久；还拿不到就另开句柄写
const PANIC_LOCK_TRIES: u32 = 10;
const PANIC_LOCK_INTERVAL: Duration = Duration::from_millis(10);
/// panic 消息最多记多少字（`assert_eq!` 之类会把两边的内容整个带进来）
const MAX_PANIC_CHARS: usize = 4096;

/// 日志目录
pub fn log_dir() -> PathBuf {
    if let Some(dir) = mini_todo_core::db::paths::dev_data_dir_override() {
        return dir.join("logs");
    }
    platform_log_dir()
}

/// Windows / Linux：`<data_local_dir>/com.tauri-app.mini-todo/logs`
#[cfg(not(target_os = "macos"))]
fn platform_log_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(LOG_IDENTIFIER)
        .join("logs")
}

/// macOS：`~/Library/Logs/com.tauri-app.mini-todo`（与 2.5.0 mac 版相同）
#[cfg(target_os = "macos")]
fn platform_log_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library")
        .join("Logs")
        .join(LOG_IDENTIFIER)
}

#[derive(Default)]
struct FileState {
    file: Option<File>,
    size: u64,
}

struct AppLogger {
    dir: PathBuf,
    state: Mutex<FileState>,
}

impl AppLogger {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            state: Mutex::default(),
        }
    }

    /// 追加 `text`（自带换行）；会超过上限时先轮转
    fn append(&self, state: &mut FileState, text: &str, now: chrono::DateTime<chrono::Local>) {
        if state.file.is_some() && state.size + text.len() as u64 > MAX_FILE_SIZE {
            state.file = None;
            rotate(&self.dir, &now.format("%Y-%m-%d_%H-%M-%S").to_string());
            state.size = 0;
        }
        if state.file.is_none() {
            match open_log_file(&self.dir) {
                Ok((file, size)) => {
                    state.file = Some(file);
                    state.size = size;
                }
                Err(_) => return,
            }
        }
        if let Some(file) = state.file.as_mut()
            && file.write_all(text.as_bytes()).is_ok()
        {
            state.size += text.len() as u64;
        }
    }

    /// 在 panic hook 里记下这次 panic。hook 里不能一直等锁（写日志途中 panic 时锁就在本线程手里），也不能再 panic（进程会立刻
    /// 中止）：等一会儿还拿不到锁就另开一个句柄直接追加，只是不轮转
    fn log_panic(&self, info: &PanicHookInfo<'_>) {
        let now = chrono::Local::now();
        let thread = std::thread::current();
        let entry = panic_entry(
            &now.format(STAMP_FORMAT).to_string(),
            thread.name().unwrap_or("未命名"),
            &info
                .location()
                .map_or_else(|| "未知位置".to_string(), ToString::to_string),
            panic_message(info),
        );
        for attempt in 0..PANIC_LOCK_TRIES {
            if attempt > 0 {
                std::thread::sleep(PANIC_LOCK_INTERVAL);
            }
            let mut state = match self.state.try_lock() {
                Ok(state) => state,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => continue,
            };
            self.append(&mut state, &entry, now);
            if let Some(file) = state.file.as_mut() {
                let _ = file.flush();
            }
            return;
        }
        if let Ok((mut file, _)) = open_log_file(&self.dir) {
            let _ = file.write_all(entry.as_bytes());
            let _ = file.flush();
        }
    }
}

fn panic_message<'a>(info: &'a PanicHookInfo<'_>) -> &'a str {
    let payload = info.payload();
    payload
        .downcast_ref::<&'static str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("（没有文字说明）")
}

/// 一条 panic 的日志（自带换行）。首行照标准错误里的写法带 `panicked at`（e2e 脚本按它找）；消息原样，跨行时后面的行缩进，
/// 太长就截断
fn panic_entry(stamp: &str, thread: &str, location: &str, message: &str) -> String {
    let mut text: String = message.chars().take(MAX_PANIC_CHARS).collect();
    if text.len() < message.len() {
        text.push_str("…（已截断）");
    }
    let text = text.lines().collect::<Vec<_>>().join("\n    | ");
    format!(
        "{stamp}[mini_todo::panic][ERROR] v{APP_VERSION} 线程 '{thread}' panicked at {location}: {text}\n"
    )
}

/// 本应用与 core 的日志 Info 起，其它 crate Warn 起
fn level_for(target: &str) -> Level {
    if target.starts_with("mini_todo") {
        Level::Info
    } else {
        Level::Warn
    }
}

/// `DV_E_FORMATETC`：GPUI（gpui-pre-windows `window.rs`）的 `drop_target_helper.DragEnter / DragOver / Drop(..).log_err()`
/// 在数据对象没有拖动图像格式（.NET `DataObject` 等）时每次都返回它；只是拖动图像画不出来
const DROP_HELPER_NOISE: &str = "0x80040064";

/// 实际记录的级别：GPUI 拖放图像助手的已知无害错误降为 Debug，其它不变。
/// GPUI 的 `log_err` 按调用处文件推 target（注册表路径里没有 `crates/` 时为空串），所以按源文件判断
fn effective_level(record: &Record) -> Level {
    if record.level() == Level::Error
        && !record.target().starts_with("mini_todo")
        && record.file().is_some_and(|f| f.contains("gpui"))
        && record.args().to_string().contains(DROP_HELPER_NOISE)
    {
        Level::Debug
    } else {
        record.level()
    }
}

impl Log for AppLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= level_for(metadata.target())
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) || effective_level(record) > level_for(record.target())
        {
            return;
        }
        let now = chrono::Local::now();
        let line = format!(
            "{}[{}][{}] {}\n",
            now.format(STAMP_FORMAT),
            record.target(),
            record.level(),
            record.args()
        );
        let _ = std::io::stdout().lock().write_all(line.as_bytes());

        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.append(&mut state, &line, now);
    }

    fn flush(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = state.file.as_mut() {
            let _ = file.flush();
        }
    }
}

fn open_log_file(dir: &Path) -> std::io::Result<(File, u64)> {
    std::fs::create_dir_all(dir)?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(LOG_FILE_NAME))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    Ok((file, size))
}

/// 当前文件改名为带时间戳的旧日志，只保留最新 [`KEEP_ROTATED`] 份
fn rotate(dir: &Path, stamp: &str) {
    let current = dir.join(LOG_FILE_NAME);
    let mut target = dir.join(format!("{LOG_STEM}_{stamp}.log"));
    let mut n = 1;
    while target.exists() {
        target = dir.join(format!("{LOG_STEM}_{stamp}.{n}.log"));
        n += 1;
    }
    let _ = std::fs::rename(&current, &target);
    prune_rotated(dir, KEEP_ROTATED);
}

/// 删除多余的旧日志（文件名里的时间戳可按字典序比较新旧）
fn prune_rotated(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut rotated: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&format!("{LOG_STEM}_")) && n.ends_with(".log"))
        })
        .collect();
    rotated.sort();
    let excess = rotated.len().saturating_sub(keep);
    for path in rotated.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
}

/// 安装全局 logger 与 panic hook（进程启动后尽早调用一次；重复调用无效果）
pub fn init() {
    // 进程里只有这一个，活到进程结束：logger 与 panic hook 共用
    let logger: &'static AppLogger = Box::leak(Box::new(AppLogger::new(log_dir())));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(LevelFilter::Info);
        install_panic_hook(logger);
    }
}

/// panic 先写进日志，再照旧交给原来的 hook（写标准错误）。release 版没有控制台，不写日志的话用户只看到程序消失
fn install_panic_hook(logger: &'static AppLogger) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        logger.log_panic(info);
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试结束（含断言失败）时删掉临时目录
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 只比较本模块会产生的文件（`mini-todo*.log`，区分大小写）：Windows 上删除旧日志的瞬间，目录里偶尔会冒出别的程序
    /// 建的临时文件（实测是大写的 `MINI-TODO_<时间戳>.LOG.tmp`，很快自己消失；本机装有卡巴斯基，刚编译出的测试程序更常见），
    /// 以前按"目录里只有一个文件"断言，所以偶发失败。轮转本身（[`prune_rotated`]）也只认自己的文件名，不受影响
    #[test]
    fn rotation_keeps_one_old_file() {
        let dir = TempDir(
            std::env::temp_dir().join(format!("mini-todo-log-test-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).unwrap();
        for stamp in [
            "2026-10-01_00-00-00",
            "2026-10-02_00-00-00",
            "2026-10-03_00-00-00",
        ] {
            std::fs::write(dir.0.join(LOG_FILE_NAME), stamp).unwrap();
            rotate(&dir.0, stamp);
        }
        let mut names: Vec<String> = std::fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(LOG_STEM) && n.ends_with(".log"))
            .collect();
        names.sort();
        assert_eq!(names, vec!["mini-todo_2026-10-03_00-00-00.log".to_string()]);
    }

    /// 装着 panic hook 跑 `f`（返回里面的线程是不是都结束了），返回日志文件的内容与原来的 hook 被调用的次数。hook 是整个进程的：
    /// 同一时刻只有一个测试换它，用完换回来
    fn with_panic_hook(name: &str, f: impl FnOnce(&'static AppLogger) -> bool) -> (String, usize) {
        static HOOK: Mutex<()> = Mutex::new(());
        let _serial = HOOK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir(
            std::env::temp_dir().join(format!("mini-todo-panic-{name}-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        let logger: &'static AppLogger = Box::leak(Box::new(AppLogger::new(dir.0.clone())));
        let original = std::panic::take_hook();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        std::panic::set_hook(Box::new(move |_| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        install_panic_hook(logger);
        if !f(logger) {
            // 卡住的线程还占着 hook，换不回来、断言失败也会卡在里面：只能直接结束测试进程
            eprintln!("panic 的线程卡住了（{name}）");
            std::process::exit(101);
        }
        std::panic::set_hook(original);
        logger.state.lock().unwrap_or_else(|e| e.into_inner()).file = None;
        let text = std::fs::read_to_string(dir.0.join(LOG_FILE_NAME)).unwrap_or_default();
        (text, calls.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// 在名为 `name` 的线程里跑 `f`；5 秒内没结束算卡死，返回 false
    fn run_thread(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(f)
            .unwrap();
        let start = std::time::Instant::now();
        while !thread.is_finished() {
            if start.elapsed() > Duration::from_secs(5) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = thread.join();
        true
    }

    fn entries(text: &str) -> usize {
        text.lines().filter(|l| l.contains("panicked at")).count()
    }

    #[test]
    fn a_panic_leaves_one_entry_in_the_log() {
        let (text, previous_calls) = with_panic_hook("entry", |_| {
            run_thread("panic-test", || panic!("第 {} 步坏了\n第二行", 3))
        });
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        let first = lines[0];
        assert!(first.contains(&format!("v{APP_VERSION}")), "{first}");
        assert!(first.contains("'panic-test' panicked at"), "{first}");
        assert!(first.contains("logging.rs:"), "{first}");
        assert!(
            first.contains("[ERROR]") && first.ends_with("第 3 步坏了"),
            "{first}"
        );
        assert_eq!(lines[1], "    | 第二行", "跨行的消息要看得出是同一条");
        assert_eq!(previous_calls, 1, "原来的 hook 照旧执行");
    }

    #[test]
    fn a_caught_panic_is_logged_once() {
        // `db::spawn_io` 就是这样接住的
        let (text, _) = with_panic_hook("caught", |logger| {
            run_thread("update-notes", move || {
                let caught = std::panic::catch_unwind(|| panic!("解析失败"));
                assert!(caught.is_err());
                let after = format_args!("后台任务 update-notes 异常中止");
                logger.log(
                    &Record::builder()
                        .target("mini_todo::db")
                        .level(Level::Warn)
                        .args(after)
                        .build(),
                );
            })
        });
        assert_eq!(entries(&text), 1, "{text}");
        assert_eq!(text.lines().count(), 2, "{text}");
    }

    #[test]
    fn a_panic_while_the_log_is_locked_is_still_recorded() {
        // 写日志途中 panic：锁就在这个线程手里
        let (text, _) = with_panic_hook("own-lock", |logger| {
            let own = run_thread("own-lock", move || {
                let _held = logger.state.lock().unwrap_or_else(|e| e.into_inner());
                panic!("写日志途中");
            });
            // 锁中毒之后照常能写
            own && run_thread("after-poison", || panic!("之后的一条"))
        });
        assert_eq!(entries(&text), 2, "{text}");
        assert!(
            text.contains("写日志途中") && text.contains("之后的一条"),
            "{text}"
        );

        // 别的线程一直占着锁
        let (text, _) = with_panic_hook("other-lock", |logger| {
            let held = logger.state.lock().unwrap_or_else(|e| e.into_inner());
            let finished = run_thread("other-lock", || panic!("锁被占用"));
            drop(held);
            finished
        });
        assert_eq!(entries(&text), 1, "{text}");
        assert!(text.contains("锁被占用"), "{text}");
    }

    #[test]
    fn long_panic_messages_are_cut() {
        let (text, _) = with_panic_hook("long", |_| {
            run_thread("long", || panic!("{}", "长".repeat(MAX_PANIC_CHARS + 10)))
        });
        assert_eq!(entries(&text), 1);
        assert!(text.trim_end().ends_with("…（已截断）"));
        assert_eq!(text.matches('长').count(), MAX_PANIC_CHARS);
    }

    #[test]
    fn gpui_drop_helper_formatetc_errors_are_demoted() {
        let file = r"C:\Users\me\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\gpui-pre-windows-0.3.9\src\window.rs";
        let noise = format_args!("Invalid FORMATETC structure (0x80040064)");
        let record = Record::builder()
            .target("")
            .level(Level::Error)
            .file(Some(file))
            .args(noise)
            .build();
        assert_eq!(effective_level(&record), Level::Debug);
        assert!(effective_level(&record) > level_for(record.target()));

        // 同一处的其它错误、别的 crate 的同样文字、本应用自己的错误都不降级
        let other = format_args!("unable to set window content size");
        let record = Record::builder()
            .target("")
            .level(Level::Error)
            .file(Some(file))
            .args(other)
            .build();
        assert_eq!(effective_level(&record), Level::Error);
        let elsewhere = format_args!("Invalid FORMATETC structure (0x80040064)");
        let record = Record::builder()
            .target("rfd")
            .level(Level::Error)
            .file(Some("/src/rfd/lib.rs"))
            .args(elsewhere)
            .build();
        assert_eq!(effective_level(&record), Level::Error);
        let ours = format_args!("Invalid FORMATETC structure (0x80040064)");
        let record = Record::builder()
            .target("mini_todo::windows::fence")
            .level(Level::Error)
            .file(Some("crates/app/src/windows/fence/mod.rs"))
            .args(ours)
            .build();
        assert_eq!(effective_level(&record), Level::Error);
    }

    #[test]
    fn third_party_logs_start_at_warn() {
        assert_eq!(level_for("mini_todo::state"), Level::Info);
        assert_eq!(level_for("mini_todo_core::sync"), Level::Info);
        assert_eq!(level_for("wgpu_hal::vulkan"), Level::Warn);
    }
}
