use super::secrets::{PrivateDir, write_private};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const ORIGIN: &str = "https://music.youtube.com";
const MAX_JAR: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Firefox,
    Chrome,
    Edge,
    Vivaldi,
}

impl Browser {
    pub const ALL: [Self; 4] = [Self::Firefox, Self::Chrome, Self::Edge, Self::Vivaldi];

    pub fn label(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Chrome => "Chrome",
            Self::Edge => "Edge",
            Self::Vivaldi => "Vivaldi",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CookieJar {
    cookies: Vec<Cookie>,
    auth_user: u16,
}

#[derive(Clone, Serialize, Deserialize)]
struct Cookie {
    domain: String,
    subdomains: bool,
    path: String,
    expires: u64,
    name: String,
    value: String,
    http_only: bool,
}

fn allowed_path(path: &str) -> bool {
    path == "/"
        || [
            "/youtubei",
            "/watch",
            "/playlist",
            "/s/player",
            "/api",
            "/signin",
        ]
        .iter()
        .any(|prefix| {
            path == *prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|suffix| suffix.starts_with('/'))
        })
}

impl Cookie {
    fn valid(&self, now: u64) -> bool {
        matches!(
            self.domain.as_str(),
            "youtube.com" | "music.youtube.com" | "google.com"
        ) && (self.expires == 0 || self.expires > now)
            && allowed_path(&self.path)
            && self.path.bytes().all(|c| (0x21..=0x7e).contains(&c))
            && !self.name.is_empty()
            && self
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_|~".contains(&c))
            && self
                .value
                .bytes()
                .all(|c| (0x21..=0x7e).contains(&c) && !b";,\\\"".contains(&c))
    }

    fn matches(&self, host: &str, path: &str, now: u64) -> bool {
        self.valid(now)
            && (host == self.domain
                || (self.subdomains
                    && host
                        .strip_suffix(&self.domain)
                        .is_some_and(|p| p.ends_with('.'))))
            && (path == self.path
                || path
                    .strip_prefix(&self.path)
                    .is_some_and(|rest| self.path.ends_with('/') || rest.starts_with('/')))
    }
}

impl CookieJar {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self::parse(
            "#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfixture\n",
            unix_time(),
            2,
        )
    }

    fn parse(text: &str, now: u64, auth_user: u16) -> Self {
        let cookies = text
            .lines()
            .filter_map(|line| {
                let http_only = line.starts_with("#HttpOnly_");
                let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
                if line.is_empty() || line.starts_with('#') {
                    return None;
                }
                let mut fields = line.split('\t');
                let domain = fields.next()?.trim_start_matches('.').to_ascii_lowercase();
                let subdomains = match fields.next()? {
                    "TRUE" => true,
                    "FALSE" => false,
                    _ => return None,
                };
                let path = fields.next()?.to_owned();
                if fields.next()? != "TRUE" {
                    return None;
                }
                let expires = fields.next()?.parse().ok()?;
                let name = fields.next()?.to_owned();
                let value = fields.next()?.to_owned();
                let cookie = Cookie {
                    domain,
                    subdomains,
                    path,
                    expires,
                    name,
                    value,
                    http_only,
                };
                (fields.next().is_none() && cookie.valid(now)).then_some(cookie)
            })
            .collect();
        Self { cookies, auth_user }
    }

    pub fn read(path: &Path, auth_user: u16) -> Result<Self, &'static str> {
        let mut text = String::new();
        fs::File::open(path)
            .and_then(|file| file.take(MAX_JAR + 1).read_to_string(&mut text))
            .map_err(|_| "Не удалось прочитать cookies.txt")?;
        if text.len() as u64 > MAX_JAR {
            return Err("Файл cookies.txt слишком большой");
        }
        let jar = Self::parse(text.trim_start_matches('\u{feff}'), unix_time(), auth_user);
        if jar
            .headers("/youtubei/v1/account/account_menu", unix_time())
            .is_none()
        {
            return Err("В cookies.txt нет действующей сессии YouTube Music");
        }
        Ok(jar)
    }

    pub fn headers(&self, path: &str, now: u64) -> Option<(String, String, String)> {
        let mut cookies: Vec<_> = self
            .cookies
            .iter()
            .filter(|c| c.matches("music.youtube.com", path, now))
            .collect();
        cookies.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));
        let sid = ["SAPISID", "__Secure-3PAPISID"]
            .into_iter()
            .find_map(|name| {
                cookies
                    .iter()
                    .find(|c| c.name == name && !c.value.is_empty())
            })?;
        let header = cookies
            .iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ");
        Some((
            header,
            sapisid_hash(&sid.value, now),
            self.auth_user.to_string(),
        ))
    }

    pub fn export(&self) -> Result<PrivateDir, &'static str> {
        let now = unix_time();
        let dir = PrivateDir::temporary().map_err(|_| "Не удалось открыть каталог cookies")?;
        let mut text = String::from("# Netscape HTTP Cookie File\n");
        for c in self.cookies.iter().filter(|c| c.valid(now)) {
            use std::fmt::Write as _;
            let prefix = if c.http_only { "#HttpOnly_" } else { "" };
            let dot = if c.subdomains { "." } else { "" };
            let subdomains = if c.subdomains { "TRUE" } else { "FALSE" };
            let _ = writeln!(
                text,
                "{prefix}{dot}{}\t{subdomains}\t{}\tTRUE\t{}\t{}\t{}",
                c.domain, c.path, c.expires, c.name, c.value
            );
        }
        write_private(&dir.path(), text.as_bytes())
            .map_err(|_| "Не удалось записать временные cookies")?;
        Ok(dir)
    }
}

fn sapisid_hash(sid: &str, now: u64) -> String {
    let digest = Sha1::digest(format!("{now} {sid} {ORIGIN}"));
    format!("SAPISIDHASH {now}_{digest:x}")
}

pub fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn import_error(stderr: &str) -> &'static str {
    let lower = stderr.to_ascii_lowercase();
    if [
        "could not copy",
        "permissionerror",
        "locked",
        "app-bound",
        "appbound",
        "dpapi",
        "decrypt",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        "Браузер заблокировал базу cookies или её шифрование. Используй Firefox или импорт cookies.txt"
    } else {
        "yt-dlp не смог экспортировать cookies. Проверь браузер и профиль или импортируй cookies.txt"
    }
}

pub fn from_browser(
    browser: Browser,
    profile: &str,
    auth_user: u16,
    cancel: &AtomicBool,
) -> Result<CookieJar, &'static str> {
    use crate::core::stream::youtube::{find_yt_dlp, hidden_cmd};
    let bin = find_yt_dlp().ok_or("Сначала установи yt-dlp в настройках")?;
    let temp = PrivateDir::temporary().map_err(|_| "Не удалось открыть каталог cookies")?;
    let path = temp.path();
    let browser = browser.label().to_ascii_lowercase();
    let source = if profile.is_empty() {
        browser
    } else {
        format!("{browser}:{profile}")
    };
    let (reader, writer) = std::io::pipe().map_err(|_| "Не удалось открыть канал импорта")?;
    let mut process = hidden_cmd(&bin)
        .args([
            "--ignore-config",
            "--no-cache-dir",
            "--no-plugin-dirs",
            "--cookies-from-browser",
            &source,
            "--cookies",
        ])
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(writer)
        .spawn()
        .map_err(|_| "Не удалось запустить yt-dlp")?;
    let diagnostics = std::thread::spawn(move || {
        let mut stderr = Vec::new();
        let mut reader = reader.take(64 * 1024);
        let _ = reader.read_to_end(&mut stderr);
        let _ = std::io::copy(&mut reader.into_inner(), &mut std::io::sink());
        stderr
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            let _ = process.kill();
            let _ = process.wait();
            return Err("Импорт cookies отменён или истекло время ожидания");
        }
        match process.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => {
                let _ = process.kill();
                let _ = process.wait();
                return Err("Не удалось дождаться экспорта cookies");
            }
        }
    };
    let result = CookieJar::read(&path, auth_user);
    temp.close()
        .map_err(|_| "Не удалось очистить временный экспорт cookies")?;
    let stderr = diagnostics.join().unwrap_or_default();
    if result.is_err() && !status.success() {
        return Err(import_error(&String::from_utf8_lossy(&stderr)));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_netscape_rows_and_signs_the_selected_account() {
        let jar = CookieJar::parse(
            concat!(
                "# Netscape HTTP Cookie File\n",
                "#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfixture\n",
                "music.youtube.com\tFALSE\t/youtubei\tTRUE\t101\tPATH_OK\tyes\n",
                "music.youtube.com\tFALSE\t/youtubeix\tTRUE\t0\tWRONG_PATH\tno\n",
                ".youtube.com\tTRUE\t/\tTRUE\t90\tEXPIRED\tno\n",
                ".youtube.com\tTRUE\t/\tFALSE\t0\tINSECURE\tno\n",
                ".other.com\tTRUE\t/\tTRUE\t0\tOTHER\tno\n",
                ".google.com\tTRUE\t/\tTRUE\t0\tGOOGLE\tgood\n",
            ),
            100,
            2,
        );
        let (cookie, hash, user) = jar.headers("/youtubei/v1/browse", 100).unwrap();
        assert_eq!(cookie, "PATH_OK=yes; SAPISID=fixture");
        assert_eq!(user, "2");
        assert_eq!(
            hash,
            "SAPISIDHASH 100_d256043018d12b1155cce95a310f1d4f191f2d31"
        );
        assert_eq!(jar.cookies.len(), 3);
        assert!(jar.cookies[0].http_only);
        assert!(import_error("ERROR: Could not copy Chrome cookie database").contains("Firefox"));
        assert!(import_error("ERROR: Failed to decrypt with DPAPI").contains("cookies.txt"));
    }
}
