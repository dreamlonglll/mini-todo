//! 桌面端应用内更新的底层辅助：便携版 ZIP 安全解包与 Windows 安装目录探测。

#[cfg(any(feature = "export", windows))]
use std::path::Path;

/// 剥掉注册表值首尾包裹的引号（旧 Tauri 安装器写入的 `InstallLocation` / `UninstallString` 可能带引号）
pub fn strip_surrounding_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

/// 从便携版 ZIP 压缩包中安全提取单个顶层文件（如 `mini-todo.exe`）到 `dest_path`。
///
/// 拒绝包含路径穿越（`..`）或子目录的条目，并限制解压字节上限防止 zip bomb。
#[cfg(feature = "export")]
pub fn extract_file_from_zip(
    zip_path: &Path,
    target_name: &str,
    dest_path: &Path,
    max_bytes: u64,
) -> Result<u64, String> {
    use std::fs::File;
    use std::io::{Read as _, Write as _};

    let file = File::open(zip_path).map_err(|e| format!("打开更新压缩包失败: {}", e))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("解析更新压缩包失败: {}", e))?;

    let mut matched_index = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败: {}", e))?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().replace('\\', "/");
        let clean = raw_name.strip_prefix("./").unwrap_or(&raw_name);
        if clean.contains('/') || clean.contains("..") {
            continue;
        }
        if clean.eq_ignore_ascii_case(target_name) {
            if entry.size() > max_bytes {
                return Err(format!("压缩包中的 {} 体积超过上限", target_name));
            }
            matched_index = Some(i);
            break;
        }
    }

    let Some(idx) = matched_index else {
        return Err(format!("更新压缩包中未找到 {}", target_name));
    };

    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建解压目录失败: {}", e))?;
    }

    let mut entry = archive
        .by_index(idx)
        .map_err(|e| format!("读取压缩包条目失败: {}", e))?;
    let mut out = File::create(dest_path).map_err(|e| format!("创建临时程序文件失败: {}", e))?;
    let mut buf = [0u8; 64 * 1024];
    let mut written: u64 = 0;

    let copy_result: Result<(), String> = (|| {
        loop {
            let n = entry
                .read(&mut buf)
                .map_err(|e| format!("解压更新文件失败: {}", e))?;
            if n == 0 {
                break;
            }
            written = written.saturating_add(n as u64);
            if written > max_bytes {
                return Err("解压后的文件体积超过上限".to_string());
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("写入解压文件失败: {}", e))?;
        }
        out.flush()
            .map_err(|e| format!("刷新解压文件失败: {}", e))?;
        Ok(())
    })();

    drop(out);
    if let Err(err) = copy_result {
        let _ = std::fs::remove_file(dest_path);
        return Err(err);
    }
    Ok(written)
}

/// 读取当前用户通过 NSIS 安装器安装的 mini-todo 目录（仅 Windows）。
///
/// 口径与 `pc-gpui/scripts/windows-installer.nsi` `.onInit` 一致：
/// 读 `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\mini-todo` 下的 `UninstallString`，
/// 剥去引号后确认卸载器文件存在，返回其父目录。
#[cfg(windows)]
pub fn read_windows_install_dir() -> Option<std::path::PathBuf> {
    let raw = read_hkcu_string(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\mini-todo",
        "UninstallString",
    )?;
    let uninstaller = std::path::PathBuf::from(strip_surrounding_quotes(&raw));
    if !uninstaller.is_file() {
        return None;
    }
    uninstaller.parent().map(Path::to_path_buf)
}

#[cfg(windows)]
fn read_hkcu_string(subkey: &str, value_name: &str) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let subkey_h = HSTRING::from(subkey);
    let value_h = HSTRING::from(value_name);
    let mut size_bytes: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey_h,
            &value_h,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size_bytes),
        )
    };
    if status.is_err() || size_bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size_bytes as usize).div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey_h,
            &value_h,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size_bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_surrounding_quotes_only_when_paired() {
        assert_eq!(
            strip_surrounding_quotes(r#""C:\Users\me\AppData\Local\mini-todo\uninstall.exe""#),
            r"C:\Users\me\AppData\Local\mini-todo\uninstall.exe"
        );
        assert_eq!(
            strip_surrounding_quotes(r"  C:\Apps\mini-todo  "),
            r"C:\Apps\mini-todo"
        );
        assert_eq!(strip_surrounding_quotes(r#""unclosed"#), r#""unclosed"#);
    }

    #[cfg(feature = "export")]
    #[test]
    fn extract_file_from_zip_extracts_top_level_and_ignores_nested_paths() {
        let dir =
            std::env::temp_dir().join(format!("mini-todo-zip-extract-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let zip_path = dir.join("portable.zip");
        let out_path = dir.join("mini-todo.exe");

        {
            use std::io::Write as _;
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            writer.start_file("../evil/mini-todo.exe", opts).unwrap();
            writer.write_all(b"evil").unwrap();
            writer.start_file("sub/mini-todo.exe", opts).unwrap();
            writer.write_all(b"nested").unwrap();
            writer.start_file("mini-todo.exe", opts).unwrap();
            writer.write_all(b"MZ-real-binary").unwrap();
            writer.finish().unwrap();
        }

        let written = extract_file_from_zip(&zip_path, "mini-todo.exe", &out_path, 1024).unwrap();
        assert_eq!(written, 14);
        assert_eq!(std::fs::read(&out_path).unwrap(), b"MZ-real-binary");

        // 超出上限被拒并清理临时文件
        let too_small_out = dir.join("small.exe");
        let err = extract_file_from_zip(&zip_path, "mini-todo.exe", &too_small_out, 4).unwrap_err();
        assert!(err.contains("上限"));
        assert!(!too_small_out.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
