//! 数据文件位置与窗口状态文件。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::model::{decode_tasks, encode_tasks, Stamp};

/// 所有数据文件的路径。
#[derive(Clone)]
pub struct Paths {
    /// 当前便签（用户数据目录）。
    pub notes: PathBuf,
    /// 旧版本的便携文件，仅用于迁移。
    pub fallback_notes: PathBuf,
    /// exe 同目录的额外副本，主文件和上一版都丢失时用它恢复。
    pub safety_notes: PathBuf,
    /// 上一版内容。
    pub backup_notes: PathBuf,
    /// 窗口位置、大小和字号。
    pub window_state: PathBuf,
}

/// `window.txt` 的内容：`x,y,w,h,字号,字重`，后四项可缺省（兼容旧格式）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub font_size: Option<i32>,
    pub font_weight: Option<i32>,
}

impl Paths {
    /// 解析数据目录，并完成启动时的迁移、恢复和每日快照。
    pub fn open() -> Self {
        let exe = env::current_exe().unwrap_or_default();
        let exe_dir = exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();

        // 数据放到用户 AppData，不再和 exe 放在一起；重新编译/替换 exe 不会碰到便签。
        let mut data_dir = env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| exe_dir.clone())
            .join("极简便签");
        // 调试构建导出界面截图时，可以指向一份样例数据，不碰真实的便签。
        #[cfg(debug_assertions)]
        if let Some(dir) = env::var_os("TINYNOTS_DATA_DIR") {
            data_dir = PathBuf::from(dir);
            let _ = fs::create_dir_all(&data_dir);
        }
        if fs::create_dir_all(&data_dir).is_err() {
            data_dir = exe_dir.clone();
        }
        let paths = Paths {
            notes: data_dir.join("notes.txt"),
            fallback_notes: exe_dir.join("notes.txt"),
            safety_notes: exe_dir.join("notes-backup.txt"),
            backup_notes: data_dir.join("notes.bak"),
            window_state: data_dir.join("window.txt"),
        };

        // 优先恢复数据目录中的上一版，再迁移旧版便携文件。空文件代表用户已清空列表。
        if !paths.notes.exists() {
            for candidate in [
                &paths.backup_notes,
                &paths.fallback_notes,
                &paths.safety_notes,
            ] {
                if let Ok(bytes) = fs::read(candidate) {
                    let _ = write_atomic(&paths.notes, &bytes);
                    break;
                }
            }
        }

        // 每天第一次启动留一份独立快照。
        if paths.notes.exists() {
            let backup_dir = data_dir.join("backups");
            if fs::create_dir_all(&backup_dir).is_ok() {
                let day = &Stamp::now().storage()[..10];
                let snapshot = backup_dir.join(format!("notes-{day}.txt"));
                if !snapshot.exists() {
                    let _ = fs::copy(&paths.notes, snapshot);
                }
            }
        }

        paths
    }

    /// 用同一份字节解析列表和生成备份，避免两次读取取到不同版本。
    pub fn load_content(&self) -> Vec<u8> {
        [
            &self.notes,
            &self.backup_notes,
            &self.fallback_notes,
            &self.safety_notes,
        ]
        .into_iter()
        .find_map(|file| fs::read(file).ok())
        .unwrap_or_default()
    }

    pub fn pending_path(&self) -> PathBuf {
        self.fallback_notes.with_file_name("notes-pending.txt")
    }

    // 前半段为最新列表，后半段是上次成功保存的原文。用长度区分清空和截断。
    // 两份内容一起原子替换，避免依赖系统时间或把旧版便携文件误当成新数据。
    pub fn store_pending(&self, base: &[u8], current: &[u8]) -> std::io::Result<()> {
        let mut bytes = format!("TinyNotes/1 {} {}\n", current.len(), base.len()).into_bytes();
        bytes.extend_from_slice(current);
        bytes.extend_from_slice(base);
        write_atomic(&self.pending_path(), &bytes)
    }

    pub fn load_pending(&self, base: &[u8]) -> Option<Vec<u8>> {
        let bytes = fs::read(self.pending_path()).ok()?;
        let line = bytes.iter().position(|&b| b == b'\n')?;
        let header = std::str::from_utf8(&bytes[..line])
            .ok()?
            .strip_prefix("TinyNotes/1 ")?;
        let (n, m) = header.split_once(' ')?;
        let (current, original) = bytes[line + 1..].split_at_checked(n.parse().ok()?)?;
        // 其它目录的实例可能已更新过主文件，不能用旧副本覆盖。
        if original.len() != m.parse::<usize>().ok()? || original != base || current == base {
            return None;
        }
        // 文件若被编辑或损坏，禁止把解析后缺行的数据写回主文件。
        (encode_tasks(&decode_tasks(current)).as_bytes() == current).then(|| current.to_vec())
    }

    pub fn save_primary(&self, base: &[u8], current: &[u8]) -> std::io::Result<()> {
        // 主文件被占用、无权读取或已被其它程序改动时，不进行盲目替换。
        match fs::read(&self.notes) {
            Ok(bytes) if bytes != base && bytes != current => {
                return Err(std::io::Error::other("主文件已在外部修改"));
            }
            Ok(bytes) if bytes == current => return Ok(()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        if !base.is_empty() && fs::read(&self.backup_notes).as_deref().ok() != Some(base) {
            let _ = write_atomic(&self.backup_notes, base);
        }
        write_atomic(&self.notes, current)?;
        let _ = write_atomic(&self.safety_notes, current);
        Ok(())
    }
}

/// 先写同目录的临时文件，再替换目标文件。
///
/// 直接写目标文件时要先清空再写，中途断电或崩溃会留下空文件或半截内容；
/// 临时文件使用独立名称，避免与 notes.bak、同名文件和其他运行实例冲突。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = path.as_os_str().to_owned();
    name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(name);
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(bytes);
    drop(file);
    let result = result.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// 读取窗口位置与可选尺寸、字号。
pub fn load_window_state(path: &Path) -> Option<WindowState> {
    let text = fs::read_to_string(path).ok()?;
    let mut it = text.trim().split(',');
    let parse = |s: Option<&str>| s.and_then(|s| s.trim().parse().ok());
    Some(WindowState {
        x: it.next()?.trim().parse().ok()?,
        y: it.next()?.trim().parse().ok()?,
        width: parse(it.next()),
        height: parse(it.next()),
        font_size: parse(it.next()),
        font_weight: parse(it.next()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的临时文件，放在 `target\test-data` 下（系统临时目录不一定可写）。
    fn temp_file(name: &str, text: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}.txt"));
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn window_state_reads_all_fields() {
        assert!(
            load_window_state(Path::new("Z:\\tiny-notes-does-not-exist\\window.txt")).is_none()
        );

        let path = temp_file("window", "12, -34, 480, 640, 16, 600\n");
        assert_eq!(
            load_window_state(&path),
            Some(WindowState {
                x: 12,
                y: -34,
                width: Some(480),
                height: Some(640),
                font_size: Some(16),
                font_weight: Some(600),
            })
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn window_state_accepts_old_five_field_format() {
        let path = temp_file("window-font-size-only", "100,200,360,504,18");
        assert_eq!(
            load_window_state(&path),
            Some(WindowState {
                x: 100,
                y: 200,
                width: Some(360),
                height: Some(504),
                font_size: Some(18),
                font_weight: None,
            })
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn window_state_accepts_old_four_field_format() {
        let path = temp_file("window-old", "100,200,360,504");
        assert_eq!(
            load_window_state(&path),
            Some(WindowState {
                x: 100,
                y: 200,
                width: Some(360),
                height: Some(504),
                font_size: None,
                font_weight: None,
            })
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn window_state_rejects_garbage() {
        let path = temp_file("window-bad", "不是坐标");
        assert!(load_window_state(&path).is_none());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn atomic_write_creates_and_replaces_content() {
        let path = temp_file("atomic", "");
        let tmp = path.with_extension("tmp");

        write_atomic(&path, b"first").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert!(!tmp.exists());

        // 目标已存在时整体替换，旧内容不会残留。
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert!(!tmp.exists());

        let _ = fs::remove_file(&path);
        assert!(write_atomic(&path, b"x").is_ok());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn atomic_write_keeps_old_file_when_it_cannot_write() {
        // 目录不存在：写入失败，并且不会在别处留下文件。
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data")
            .join("no-such-dir");
        let path = dir.join("notes.txt");
        assert!(write_atomic(&path, b"x").is_err());
        assert!(!dir.exists());
    }
}
