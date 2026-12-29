use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::Config;
use crate::format;
use crate::model::Macro;

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(exe_dir);
    let p = base.join("TinyMacro");
    let _ = fs::create_dir_all(&p);
    p
}

pub fn macros_dir() -> PathBuf {
    let p = data_dir().join("macros");
    let _ = fs::create_dir_all(&p);
    p
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.toml")
}

fn read_settings() -> (Config, Option<PathBuf>) {
    let path = settings_path();
    match fs::read_to_string(&path) {
        Ok(t) => Config::from_toml(&t).unwrap_or_else(|| {
            let _ = fs::copy(&path, path.with_extension("toml.bak"));
            (Config::new(), None)
        }),
        Err(_) => (Config::new(), None),
    }
}

fn write_settings(c: &Config, last_file: Option<&Path>) -> bool {
    fs::write(settings_path(), c.to_toml(last_file)).is_ok()
}

pub fn load_config() -> Config {
    read_settings().0
}

pub fn save_config(c: &Config) {
    write_settings(c, read_settings().1.as_deref());
}

pub fn load_macro(path: &Path) -> Result<(Macro, String), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    Ok((format::parse(&text)?, text))
}

pub fn save_macro(path: &Path, m: &Macro, expected: Option<&str>) -> Result<String, String> {
    use std::io::Write;
    let text = format::write(m);
    let tmp = path.with_extension(format!("macro.{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp).map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        drop(file);
        if let Some(original) = expected {
            if fs::read_to_string(path).as_deref().ok() != Some(original) {
                return Err("File changed on disk. Save a copy or reopen it.".into());
            }
        }
        fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(text)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn backup_path() -> PathBuf {
    data_dir().join("draft.macro")
}

pub fn backup_last(m: &Macro) -> Result<(), String> {
    save_macro(&backup_path(), m, None).map(|_| ())
}

pub fn remove_backup() {
    let _ = fs::remove_file(backup_path());
}

pub fn load_backup() -> Option<Macro> {
    load_macro(&backup_path()).ok().map(|(m, _)| m).filter(|m| !m.segments.is_empty())
}

pub fn remember_file(path: &Path) {
    write_settings(&read_settings().0, Some(path));
}

pub fn last_file() -> Option<PathBuf> {
    read_settings().1.filter(|p| p.is_file())
}

pub fn mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_rejects_external_changes_even_when_they_do_not_parse() {
        let path = std::env::temp_dir().join(format!("tinymacro-test-{}.macro", std::process::id()));
        let original = save_macro(&path, &Macro::new(), None).unwrap();
        for edit in ["repeat 5", "[segment"] {
            fs::write(&path, edit).unwrap();
            assert!(save_macro(&path, &Macro::new(), Some(&original)).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), edit);
        }
        fs::remove_file(&path).unwrap();
        assert!(save_macro(&path, &Macro::new(), Some(&original)).is_err());
    }
}
