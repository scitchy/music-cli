//! Файловый лог приложения: паники, ошибки и важные события.
//!
//! Лог всегда пишется в `%LOCALAPPDATA%\term-player\logs\music.log`
//! (на других ОС — в каталог конфигурации). Каждая строка сразу
//! сбрасывается на диск, поэтому он переживает даже аварийное закрытие.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// После этого размера старый лог уезжает в `music.log.old`.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

static SINK: OnceLock<Mutex<Option<File>>> = OnceLock::new();
static INIT: OnceLock<()> = OnceLock::new();

pub fn log_path() -> PathBuf {
    crate::config::app_data_dir().join("logs").join("music.log")
}

/// Открывает лог, ставит обработчик паник и пишет заголовок запуска.
pub fn init() {
    if INIT.set(()).is_err() {
        return;
    }
    let path = log_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    rotate_if_needed(&path);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    let _ = SINK.set(Mutex::new(file));

    install_panic_hook();

    info(format!(
        "=== term-player {} запуск ===",
        env!("CARGO_PKG_VERSION")
    ));
    info(format!(
        "pid={} os={} arch={}",
        std::process::id(),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if let Ok(exe) = std::env::current_exe() {
        info(format!("exe={}", exe.display()));
    }
    if let Ok(cwd) = std::env::current_dir() {
        info(format!("cwd={}", cwd.display()));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        info(format!("args={args:?}"));
    }
    info(format!("log={}", path.display()));
}

fn rotate_if_needed(path: &std::path::Path) {
    let large = fs::metadata(path)
        .map(|meta| meta.len() > MAX_BYTES)
        .unwrap_or(false);
    if !large {
        return;
    }
    let old = path.with_file_name("music.log.old");
    let _ = fs::remove_file(&old);
    let _ = fs::rename(path, old);
}

fn install_panic_hook() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    if INSTALLED.set(()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("неизвестная паника");
        let location = info
            .location()
            .map(|location| {
                format!(
                    "{}:{}:{}",
                    location.file(),
                    location.line(),
                    location.column()
                )
            })
            .unwrap_or_else(|| "неизвестное место".to_string());
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("без имени");
        write(&format!("PANIC thread={thread} at {location}: {payload}"));
        write(&format!(
            "BACKTRACE:\n{}",
            std::backtrace::Backtrace::force_capture()
        ));
        // Пусть стандартный обработчик тоже покажет панику после выхода
        // из alternate screen.
        previous(info);
    }));
}

pub fn info(message: impl AsRef<str>) {
    write(&format!("INFO  {}", message.as_ref()));
}

pub fn warn(message: impl AsRef<str>) {
    write(&format!("WARN  {}", message.as_ref()));
}

pub fn error(context: &str, message: impl AsRef<str>) {
    write(&format!("ERROR {context}: {}", message.as_ref()));
}

fn write(message: &str) {
    let Some(lock) = SINK.get() else {
        return;
    };
    let Ok(mut guard) = lock.lock() else {
        return;
    };
    if let Some(file) = guard.as_mut() {
        let _ = writeln!(file, "[{}] {message}", timestamp());
        let _ = file.flush();
    }
}

/// Последние строки лога для окна просмотра.
pub fn read_tail(limit: usize) -> Vec<String> {
    let path = log_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return vec![
            format!("Лог-файл ещё не создан: {}", path.display()),
            "Если приложение уже падало — проверь, что каталог доступен на запись.".into(),
        ];
    };
    let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
    if lines.len() > limit {
        lines.drain(..lines.len() - limit);
        lines.insert(0, format!("… показаны последние {limit} строк …"));
    }
    if lines.is_empty() {
        lines.push("Лог пуст.".into());
    }
    lines
}

fn timestamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let millis = now.subsec_millis();
    let days = (secs / 86_400) as i64;
    let second_of_day = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}.{millis:03} UTC",
        second_of_day / 3_600,
        (second_of_day % 3_600) / 60,
        second_of_day % 60
    )
}

/// Дата по числу дней от 1970-01-01 (алгоритм Говарда Хиннанта).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_are_correct_around_epoch_and_leap_years() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }
}
