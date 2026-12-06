use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::ToolResult;
use serde_json::{json, Value};

const LOCK_PATIENCE: Duration = Duration::from_secs(30);

pub(crate) fn real_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub(crate) fn rewrite<T>(
    path: &Path,
    mut edit: impl FnMut(&str) -> Result<(String, T), String>,
) -> Result<T, String> {
    let target = real_path(path);
    let deadline = Instant::now() + LOCK_PATIENCE;
    while Instant::now() < deadline {
        let mut file = OpenOptions::new()
            .read(true)
            .open(&target)
            .map_err(|e| format!("read failed: {e}"))?;
        lock(&file)?;
        let held = file.metadata().map_err(|e| format!("read failed: {e}"))?;
        if !same_inode(&held, &target) {
            continue;
        }
        let mut original = String::new();
        file.read_to_string(&mut original)
            .map_err(|e| format!("read failed: {e}"))?;
        let (updated, out) = edit(&original)?;
        if updated != original {
            replace_contents(&target, &updated, Some(&held))?;
        }
        return Ok(out);
    }
    Err(format!("{} kept changing underneath; nothing written", target.display()))
}

pub(crate) fn create_new(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = parent_dir(path)
        && !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir -p failed: {e}"))?;
        }
    let (tmp, mut file) = temp_beside(path)?;
    if let Err(e) = file.write_all(content.as_bytes()).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write failed: {e}"));
    }
    drop(file);
    let linked = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(format!("{} already exists", path.display())),
        Err(_) => {
            let mut direct = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|e| match e.kind() {
                    ErrorKind::AlreadyExists => format!("{} already exists", path.display()),
                    _ => format!("write failed: {e}"),
                })?;
            direct.write_all(content.as_bytes()).map_err(|e| format!("write failed: {e}"))
        }
    }
}

fn lock(file: &File) -> Result<(), String> {
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(format!("lock failed: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

fn same_inode(held: &Metadata, path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(now) => now.ino() == held.ino() && now.dev() == held.dev(),
        Err(_) => false,
    }
}

fn replace_contents(target: &Path, content: &str, keep: Option<&Metadata>) -> Result<(), String> {
    let (tmp, mut file) = temp_beside(target)?;
    let written = file.write_all(content.as_bytes()).and_then(|_| {
        if let Some(meta) = keep {
            file.set_permissions(meta.permissions())?;
        }
        file.sync_all()
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write failed: {e}"));
    }
    fs::rename(&tmp, target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("write failed: {e}")
    })
}

fn parent_dir(path: &Path) -> Option<&Path> {
    path.parent().filter(|p| !p.as_os_str().is_empty())
}

fn temp_beside(path: &Path) -> Result<(PathBuf, File), String> {
    let dir = parent_dir(path).unwrap_or(Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    for attempt in 0..100u32 {
        let tmp = dir.join(format!(".{name}.runuz-{}-{nanos}-{attempt}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("write failed: {e}")),
        }
    }
    Err("write failed: no free temporary name".into())
}

pub(crate) fn ok(msg: String, path: &Path, extra: Option<Value>) -> ToolResult {
    let mut meta = json!({ "path": path.display().to_string() });
    if let (Some(Value::Object(add)), Value::Object(base)) = (extra, &mut meta) {
        base.extend(add);
    }
    ToolResult {
        output: msg,
        title: Some(path.display().to_string()),
        metadata: Some(meta),
        is_error: false,
    }
}

#[cfg(test)]
pub(crate) fn tmp(seq: &AtomicUsize, tag: &str, ext: &str) -> PathBuf {
    let n = seq.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("runuz-{tag}-{}-{}.{}", std::process::id(), n, ext))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn rewrite_keeps_mode_and_leaves_no_temp() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("secret.env");
        fs::write(&p, "A=1\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        rewrite(&p, |s| Ok((s.replace('1', "2"), ()))).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "A=2\n");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1, "stray files: {names:?}");
    }

    #[test]
    fn rewrite_follows_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        let link = dir.path().join("link.toml");
        fs::write(&real, "a = 1\n").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        rewrite(&link, |s| Ok((s.replace('1', "2"), ()))).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "a = 2\n");
    }

    #[test]
    fn rewrite_spares_sibling_tmp_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("foo.tmp"), "keep me").unwrap();
        let p = dir.path().join("foo.rs");
        fs::write(&p, "x").unwrap();
        rewrite(&p, |_| Ok(("y".to_string(), ()))).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("foo.tmp")).unwrap(), "keep me");
    }

    #[test]
    fn rewrite_error_writes_nothing() {
        let p = tmp(&SEQ, "io", "txt");
        fs::write(&p, "same").unwrap();
        let r: Result<(), String> = rewrite(&p, |_| Err("nope".into()));
        assert!(r.is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "same");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn concurrent_rewrites_lose_nothing() {
        let p = tmp(&SEQ, "io", "txt");
        fs::write(&p, "").unwrap();
        let handles: Vec<_> = (0..8).map(|i| {
            let p = p.clone();
            std::thread::spawn(move || {
                for j in 0..10 {
                    rewrite(&p, |s| Ok((format!("{s}{i}-{j}\n"), ()))).unwrap();
                }
            })
        }).collect();
        for h in handles { h.join().unwrap(); }
        assert_eq!(fs::read_to_string(&p).unwrap().lines().count(), 80);
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn create_new_refuses_existing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        create_new(&p, "one").unwrap();
        assert!(create_new(&p, "two").is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "one");
    }
}
