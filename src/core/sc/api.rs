use super::model::ScTrackItem;
use crate::core::stream::youtube::{find_yt_dlp, hidden_cmd};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

const SEARCH_LIMIT: usize = 30;

fn yt_dlp(proxy: Option<&str>) -> Result<Command, String> {
    let bin =
        find_yt_dlp().ok_or("yt-dlp не найден. Нажми I, чтобы установить его автоматически")?;
    let mut command = hidden_cmd(&bin);
    command.args([
        "--ignore-config",
        "--no-cache-dir",
        "--no-plugin-dirs",
        "--no-warnings",
        "--socket-timeout",
        "15",
        "--retries",
        "1",
        "--extractor-retries",
        "1",
    ]);
    if let Some(proxy) = proxy.map(str::trim).filter(|proxy| !proxy.is_empty()) {
        command.arg("--proxy").arg(proxy);
    }
    Ok(command)
}

fn run(mut command: Command) -> Result<String, String> {
    let output = command
        .output()
        .map_err(|error| format!("Не удалось запустить yt-dlp: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .chain(stdout.lines())
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("yt-dlp завершился с ошибкой")
            .trim();
        return Err(format!("SoundCloud: {detail}"));
    }
    Ok(stdout)
}

pub fn search(proxy: Option<&str>, query: &str) -> Result<Vec<ScTrackItem>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut command = yt_dlp(proxy)?;
    let limit = SEARCH_LIMIT.to_string();
    let search = format!("scsearch{SEARCH_LIMIT}:{query}");
    command.args([
        "--flat-playlist",
        "--dump-single-json",
        "--playlist-end",
        limit.as_str(),
        search.as_str(),
    ]);
    let stdout = run(command)?;
    parse_search_json(stdout.as_bytes())
}

/// SoundCloud сейчас отдаёт в основном HLS, поэтому для воспроизведения
/// скачиваем трек в локальный кэш и играем файл. Для уже скачанных треков
/// повторный запрос не нужен.
pub fn fetch_audio(proxy: Option<&str>, item: &ScTrackItem) -> Result<PathBuf, String> {
    let dir = cache_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Не удалось создать кэш SoundCloud: {error}"))?;
    let stem = cache_stem(item);
    if let Some(path) = cached_file(&dir, &stem) {
        return Ok(path);
    }
    let template = dir.join(format!("{stem}.%(ext)s"));
    let template = template.to_string_lossy().to_string();
    let mut command = yt_dlp(proxy)?;
    command.args([
        "--no-playlist",
        "--no-overwrites",
        "-f",
        "bestaudio/best",
        "-o",
        template.as_str(),
        item.webpage_url.as_str(),
    ]);
    run(command)?;
    cached_file(&dir, &stem).ok_or_else(|| {
        "SoundCloud: yt-dlp не сохранил аудио (возможно, трек защищён DRM)".to_string()
    })
}

pub fn download(
    proxy: Option<&str>,
    item: &ScTrackItem,
    dest_dir: &PathBuf,
) -> Result<(String, PathBuf), String> {
    std::fs::create_dir_all(dest_dir)
        .map_err(|error| format!("Не удалось создать папку загрузки: {error}"))?;
    let template = dest_dir.join("%(uploader)s - %(title)s.%(ext)s");
    let template = template.to_string_lossy().to_string();
    let mut command = yt_dlp(proxy)?;
    command.args([
        "--no-playlist",
        "--no-overwrites",
        "-f",
        "bestaudio/best",
        "-o",
        template.as_str(),
        item.webpage_url.as_str(),
    ]);
    run(command)?;
    Ok((item.title.clone(), dest_dir.clone()))
}

fn cache_dir() -> PathBuf {
    crate::config::app_data_dir().join("sc-cache")
}

const CACHE_EXTENSIONS: [&str; 7] = ["m4a", "mp3", "opus", "ogg", "webm", "aac", "mp4"];

fn cache_stem(item: &ScTrackItem) -> String {
    let cleaned: String = item
        .id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        .take(48)
        .collect();
    if !cleaned.is_empty() {
        return cleaned;
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    item.webpage_url.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn cached_file(dir: &PathBuf, stem: &str) -> Option<PathBuf> {
    CACHE_EXTENSIONS.iter().find_map(|extension| {
        let path = dir.join(format!("{stem}.{extension}"));
        path.is_file().then_some(path)
    })
}

pub fn parse_search_json(body: &[u8]) -> Result<Vec<ScTrackItem>, String> {
    let root: Value =
        serde_json::from_slice(body).map_err(|error| format!("Ответ SoundCloud: {error}"))?;
    let entries = root
        .get("entries")
        .and_then(Value::as_array)
        .ok_or("SoundCloud вернул неожиданный ответ")?;
    let mut tracks = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(entry) = entry.as_object() else {
            continue;
        };
        let webpage_url = entry
            .get("webpage_url")
            .or_else(|| entry.get("url"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !webpage_url.starts_with("http") {
            continue;
        }
        let id = match entry.get("id") {
            Some(Value::String(id)) => id.clone(),
            Some(Value::Number(id)) => id.to_string(),
            _ => webpage_url.clone(),
        };
        let title = entry
            .get("title")
            .or_else(|| entry.get("fulltitle"))
            .and_then(Value::as_str)
            .unwrap_or("SoundCloud")
            .to_string();
        let artist = entry
            .get("uploader")
            .or_else(|| entry.get("channel"))
            .or_else(|| entry.get("creator"))
            .or_else(|| entry.get("artist"))
            .and_then(Value::as_str)
            .unwrap_or("SoundCloud")
            .to_string();
        let duration_ms = entry
            .get("duration")
            .and_then(duration_ms)
            .or_else(|| entry.get("duration_ms").and_then(Value::as_u64));
        let thumbnail = entry
            .get("thumbnails")
            .and_then(Value::as_array)
            .and_then(|thumbnails| {
                thumbnails
                    .iter()
                    .filter_map(|thumbnail| thumbnail.get("url").and_then(Value::as_str))
                    .next_back()
            })
            .or_else(|| entry.get("thumbnail").and_then(Value::as_str))
            .map(str::to_string);
        tracks.push(ScTrackItem {
            id,
            title,
            artist,
            webpage_url,
            duration_ms,
            thumbnail,
        });
    }
    Ok(tracks)
}

fn duration_ms(value: &Value) -> Option<u64> {
    let seconds = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.parse().ok()?,
        _ => return None,
    };
    (seconds > 0.0).then_some((seconds * 1000.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_stem_keeps_safe_characters() {
        let mut item = ScTrackItem {
            id: "12/34".into(),
            title: String::new(),
            artist: String::new(),
            webpage_url: "https://soundcloud.com/a/b".into(),
            duration_ms: None,
            thumbnail: None,
        };
        assert_eq!(cache_stem(&item), "1234");
        item.id.clear();
        assert!(!cache_stem(&item).is_empty());
    }

    #[test]
    fn search_json_maps_soundcloud_entries() {
        let body = br#"{
            "entries": [
                {
                    "id": 123,
                    "title": "Track",
                    "uploader": "Artist",
                    "webpage_url": "https://soundcloud.com/artist/track",
                    "duration": 61.5,
                    "thumbnails": [{"url": "https://i1.example/1.jpg"}, {"url": "https://i1.example/2.jpg"}]
                },
                null,
                {"title": "No url"}
            ]
        }"#;
        let tracks = parse_search_json(body).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "123");
        assert_eq!(tracks[0].title, "Track");
        assert_eq!(tracks[0].artist, "Artist");
        assert_eq!(tracks[0].duration_ms, Some(61_500));
        assert_eq!(
            tracks[0].thumbnail.as_deref(),
            Some("https://i1.example/2.jpg")
        );
    }
}
