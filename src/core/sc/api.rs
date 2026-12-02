use super::model::{ScPlaylist, ScTrackItem, ScUser};
use crate::core::stream::youtube::{find_yt_dlp, hidden_cmd};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use url::Url;

const API: &str = "https://api-v2.soundcloud.com";
const WEB: &str = "https://soundcloud.com/";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const SEARCH_LIMIT: usize = 30;
const LIST_LIMIT: usize = 50;
const MAX_JSON: u64 = 8 * 1024 * 1024;
const MAX_SEGMENT: u64 = 32 * 1024 * 1024;
const MAX_PROGRESSIVE: u64 = 256 * 1024 * 1024;

/// Клиент неофициального веб-API SoundCloud.
///
/// `client_id` берётся из JS веб-плеера и кешируется на время жизни клиента.
/// Если есть `oauth_token`, он отправляется в заголовке `Authorization: OAuth`.
pub struct ScApi {
    agent: ureq::Agent,
    proxy: Option<String>,
    token: Option<String>,
    client_id: Option<String>,
    /// id вошедшего пользователя: нужен для `/users/{id}/...`.
    user_id: Option<String>,
}

impl ScApi {
    pub fn new(proxy: Option<&str>, token: Option<&str>) -> Result<Self, String> {
        let proxy = proxy
            .map(str::trim)
            .filter(|proxy| !proxy.is_empty())
            .map(str::to_string);
        let mut builder = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(USER_AGENT);
        if let Some(proxy) = proxy.as_deref() {
            let parsed = ureq::Proxy::new(proxy)
                .map_err(|error| format!("Некорректный прокси SoundCloud: {error}"))?;
            builder = builder.proxy(Some(parsed));
        }
        Ok(Self {
            agent: builder.build().new_agent(),
            proxy,
            token: token
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(str::to_string),
            client_id: None,
            user_id: None,
        })
    }

    /// Подходит ли клиент для этих настроек (прокси и токен).
    pub fn matches(&self, proxy: Option<&str>, token: Option<&str>) -> bool {
        let proxy = proxy
            .map(str::trim)
            .filter(|proxy| !proxy.is_empty())
            .map(str::to_string);
        let token = token
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string);
        self.proxy == proxy && self.token == token
    }

    // ----- HTTP -----------------------------------------------------------

    fn get_bytes(&self, url: &str, auth: bool, limit: u64) -> Result<Vec<u8>, String> {
        let mut request = self.agent.get(url);
        if auth && let Some(token) = self.token.as_deref() {
            request = request.header("Authorization", &format!("OAuth {token}"));
        }
        let mut response = request
            .config()
            .http_status_as_error(false)
            .build()
            .call()
            .map_err(|error| format!("SoundCloud недоступен: {error}"))?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(limit)
            .read_to_end(&mut body)
            .map_err(|error| format!("Не удалось прочитать ответ SoundCloud: {error}"))?;
        if !(200..300).contains(&status) {
            return Err(status_error(status, &body));
        }
        Ok(body)
    }

    fn get_text(&self, url: &str) -> Result<String, String> {
        let body = self.get_bytes(url, false, MAX_JSON)?;
        let text = String::from_utf8_lossy(&body);
        Ok(text.trim_start_matches('\u{feff}').to_string())
    }

    fn get_json(&self, url: &str, auth: bool) -> Result<Value, String> {
        let body = self.get_bytes(url, auth, MAX_JSON)?;
        serde_json::from_slice(&body).map_err(|error| format!("Ответ SoundCloud: {error}"))
    }

    // ----- Client ID ------------------------------------------------------

    fn ensure_client_id(&mut self) -> Result<String, String> {
        if let Some(client_id) = &self.client_id {
            return Ok(client_id.clone());
        }
        if let Some(client_id) = shared_client_id().lock().ok().and_then(|slot| slot.clone()) {
            self.client_id = Some(client_id.clone());
            return Ok(client_id);
        }
        let client_id = self.discover_client_id()?;
        self.client_id = Some(client_id.clone());
        if let Ok(mut slot) = shared_client_id().lock() {
            *slot = Some(client_id.clone());
        }
        Ok(client_id)
    }

    fn discover_client_id(&self) -> Result<String, String> {
        let page = self.get_text(WEB)?;
        if let Some(client_id) = find_client_id(&page) {
            return Ok(client_id);
        }
        let mut last_error = None;
        for script in asset_urls(&page).into_iter().take(24) {
            match self.get_text(&script) {
                Ok(source) => {
                    if let Some(client_id) = find_client_id(&source) {
                        return Ok(client_id);
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            "Не удалось получить client_id SoundCloud. Попробуй позже".to_string()
        }))
    }

    fn api_url(
        &self,
        path: &str,
        client_id: &str,
        params: &[(&str, &str)],
    ) -> Result<String, String> {
        let mut url =
            Url::parse(&format!("{API}{path}")).map_err(|_| "Некорректный адрес SoundCloud")?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("client_id", client_id);
            for (key, value) in params {
                query.append_pair(key, value);
            }
        }
        Ok(url.into())
    }

    fn with_client_id(&self, href: &str, client_id: &str) -> Result<String, String> {
        let absolute = if href.starts_with("http://") || href.starts_with("https://") {
            href.to_string()
        } else if href.starts_with('/') {
            format!("{API}{href}")
        } else {
            format!("{API}/{href}")
        };
        let mut url = Url::parse(&absolute).map_err(|_| "Некорректная ссылка SoundCloud")?;
        if !url
            .query_pairs()
            .any(|(key, _)| key.eq_ignore_ascii_case("client_id"))
        {
            url.query_pairs_mut().append_pair("client_id", client_id);
        }
        Ok(url.into())
    }

    // ----- Публичное API --------------------------------------------------

    pub fn search(&mut self, query: &str) -> Result<Vec<ScTrackItem>, String> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let client_id = self.ensure_client_id()?;
        let limit = SEARCH_LIMIT.to_string();
        let url = self.api_url(
            "/search/tracks",
            &client_id,
            &[
                ("q", query),
                ("limit", &limit),
                ("linked_partitioning", "1"),
            ],
        )?;
        let value = self.get_json(&url, false)?;
        Ok(parse_tracks(collection(&value)))
    }

    pub fn me(&mut self) -> Result<ScUser, String> {
        if self.token.is_none() {
            return Err("SoundCloud: сначала войди в аккаунт (L)".into());
        }
        let client_id = self.ensure_client_id()?;
        let url = self.api_url("/me", &client_id, &[])?;
        let value = self.get_json(&url, true)?;
        let user = parse_user(&value)
            .ok_or_else(|| "SoundCloud вернул некорректный профиль".to_string())?;
        self.user_id = Some(user.id.clone());
        Ok(user)
    }

    /// id вошедшего пользователя. `/me/...` у SoundCloud отдаёт 404, поэтому
    /// ходим в `/users/{id}/...`, а id запоминаем после первого `/me`.
    fn ensure_user_id(&mut self) -> Result<String, String> {
        if let Some(id) = &self.user_id {
            return Ok(id.clone());
        }
        Ok(self.me()?.id)
    }

    /// Плейлисты пользователя: свои и лайкнутые (SoundCloud хранит и то, и другое
    /// в одном списке лайков с разным `kind`).
    pub fn playlists(&mut self) -> Result<Vec<ScPlaylist>, String> {
        self.require_token()?;
        let user_id = self.ensure_user_id()?;
        let client_id = self.ensure_client_id()?;
        let limit = LIST_LIMIT.to_string();

        let mut out = Vec::new();
        let mut url = self.api_url(
            &format!("/users/{user_id}/playlists"),
            &client_id,
            &[("limit", &limit), ("linked_partitioning", "1")],
        )?;
        for _ in 0..3 {
            let value = self.get_json(&url, true)?;
            out.extend(collection(&value).iter().filter_map(parse_playlist));
            match next_href(&value) {
                Some(href) => url = self.with_client_id(&href, &client_id)?,
                None => break,
            }
        }

        let mut liked_url = self.api_url(
            &format!("/users/{user_id}/likes"),
            &client_id,
            &[("limit", &limit), ("linked_partitioning", "1")],
        )?;
        for _ in 0..3 {
            let value = self.get_json(&liked_url, true)?;
            for entry in collection(&value) {
                if entry.get("kind").and_then(Value::as_str) != Some("like") {
                    continue;
                }
                let Some(playlist) = entry.get("playlist").and_then(parse_playlist) else {
                    continue;
                };
                if !out.iter().any(|known| known.id == playlist.id) {
                    out.push(playlist);
                }
            }
            match next_href(&value) {
                Some(href) => liked_url = self.with_client_id(&href, &client_id)?,
                None => break,
            }
        }
        Ok(out)
    }

    pub fn playlist_tracks(&mut self, id: &str) -> Result<Vec<ScTrackItem>, String> {
        self.require_token()?;
        let client_id = self.ensure_client_id()?;
        let safe_id = id
            .chars()
            .filter(|ch| ch.is_ascii_digit())
            .collect::<String>();
        if safe_id.is_empty() {
            return Err("SoundCloud: некорректный плейлист".into());
        }
        let url = self.api_url(
            &format!("/playlists/{safe_id}"),
            &client_id,
            &[("representation", "full")],
        )?;
        let value = self.get_json(&url, true)?;
        let values = value
            .get("tracks")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        // SoundCloud отдаёт полными только первые треки плейлиста, остальные —
        // заглушки `{id, kind}`. Догружаем их через `/tracks?ids=...`.
        let stub_ids: Vec<String> = values
            .iter()
            .filter(|value| track_is_stub(value))
            .filter_map(track_id)
            .collect();
        let mut hydrated = if stub_ids.is_empty() {
            std::collections::HashMap::new()
        } else {
            self.hydrate_tracks(&stub_ids, &client_id)?
        };
        let mut tracks = Vec::with_capacity(values.len());
        for value in values {
            if let Some(id) = track_id(value)
                && let Some(item) = hydrated.remove(&id)
            {
                tracks.push(item);
                continue;
            }
            if let Some(item) = parse_track(value) {
                tracks.push(item);
            }
        }
        Ok(tracks)
    }

    /// Достаёт полные метаданные треков пачками по 50 (`/tracks?ids=...`).
    fn hydrate_tracks(
        &self,
        ids: &[String],
        client_id: &str,
    ) -> Result<std::collections::HashMap<String, ScTrackItem>, String> {
        let mut out = std::collections::HashMap::new();
        let mut last_error = None;
        for chunk in ids.chunks(50) {
            let joined = chunk.join(",");
            let url = self.api_url("/tracks", client_id, &[("ids", &joined)])?;
            match self.get_json(&url, true) {
                Ok(value) => {
                    for item in value.as_array().map(Vec::as_slice).unwrap_or_default() {
                        if let Some(track) = parse_track(item) {
                            out.insert(track.id.clone(), track);
                        }
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        if out.is_empty()
            && !ids.is_empty()
            && let Some(error) = last_error
        {
            return Err(error);
        }
        Ok(out)
    }

    pub fn likes(&mut self) -> Result<Vec<ScTrackItem>, String> {
        self.require_token()?;
        let user_id = self.ensure_user_id()?;
        let client_id = self.ensure_client_id()?;
        let limit = LIST_LIMIT.to_string();
        let mut url = self.api_url(
            &format!("/users/{user_id}/likes"),
            &client_id,
            &[("limit", &limit), ("linked_partitioning", "1")],
        )?;
        let mut out = Vec::new();
        for _ in 0..4 {
            let value = self.get_json(&url, true)?;
            out.extend(
                collection(&value)
                    .iter()
                    .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("like"))
                    .filter_map(|entry| entry.get("track"))
                    .filter_map(parse_track),
            );
            match next_href(&value) {
                Some(href) => url = self.with_client_id(&href, &client_id)?,
                None => break,
            }
        }
        Ok(out)
    }

    /// Свежие треки подписок. Возвращает треки и ссылку на следующую страницу.
    pub fn feed(&mut self) -> Result<(Vec<ScTrackItem>, Option<String>), String> {
        self.require_token()?;
        let client_id = self.ensure_client_id()?;
        let limit = LIST_LIMIT.to_string();
        let url = self.api_url(
            "/stream",
            &client_id,
            &[("limit", &limit), ("linked_partitioning", "1")],
        )?;
        let value = self.get_json(&url, true)?;
        let tracks = collection(&value)
            .iter()
            .filter_map(|entry| {
                if entry.get("kind").and_then(Value::as_str) == Some("track") {
                    parse_track(entry)
                } else {
                    entry.get("track").and_then(parse_track)
                }
            })
            .collect();
        let next = next_href(&value).map(|href| self.with_client_id(&href, &client_id));
        Ok((tracks, next.transpose()?))
    }

    fn require_token(&self) -> Result<(), String> {
        if self.token.is_some() {
            Ok(())
        } else {
            Err("SoundCloud: сначала войди в аккаунт (L)".into())
        }
    }

    // ----- Воспроизведение ------------------------------------------------

    /// Скачивает трек в кэш (HLS fMP4) и возвращает путь к готовому файлу.
    pub fn download_audio(&mut self, item: &ScTrackItem) -> Result<PathBuf, String> {
        let dir = cache_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("Не удалось создать кэш SoundCloud: {error}"))?;
        let stem = cache_stem(item);
        if let Some(path) = cached_file(&dir, &stem) {
            return Ok(path);
        }

        let client_id = self.ensure_client_id()?;
        let track_id = item
            .id
            .chars()
            .filter(|ch| ch.is_ascii_digit())
            .collect::<String>();
        let track_id = if track_id.is_empty() {
            item.id.clone()
        } else {
            track_id
        };
        let url = self.api_url(&format!("/tracks/{track_id}"), &client_id, &[])?;
        let track = self.get_json(&url, true)?;
        if let Some(reason) = unplayable_reason(&track) {
            return Err(reason);
        }
        let track_authorization = track
            .get("track_authorization")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let candidates = stream_candidates(&track);
        if candidates.is_empty() {
            if has_drm(&track) {
                return Err(
                    "SoundCloud: трек защищён DRM и не воспроизводится нативным плеером".into(),
                );
            }
            return Err(
                "SoundCloud не отдал поток для этого трека (возможно, нужен SoundCloud Go+)".into(),
            );
        }

        let mut last_error = None;
        for candidate in candidates {
            let result = match candidate.protocol.as_str() {
                "hls" => self.store_hls(
                    &candidate.url,
                    &client_id,
                    &track_authorization,
                    &dir,
                    &stem,
                ),
                _ => self.store_progressive(
                    &candidate.url,
                    &client_id,
                    &track_authorization,
                    &candidate.extension,
                    &dir,
                    &stem,
                ),
            };
            match result {
                Ok(path) => {
                    enforce_cache_limit(&dir);
                    return Ok(path);
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| "SoundCloud не отдал ссылку на этот трек".into()))
    }

    fn store_hls(
        &self,
        transcoding_url: &str,
        client_id: &str,
        track_authorization: &str,
        dir: &Path,
        stem: &str,
    ) -> Result<PathBuf, String> {
        let mut stream_url =
            Url::parse(transcoding_url).map_err(|_| "Некорректная ссылка потока SoundCloud")?;
        {
            let mut query = stream_url.query_pairs_mut();
            query.append_pair("client_id", client_id);
            if !track_authorization.is_empty() {
                query.append_pair("track_authorization", track_authorization);
            }
        }
        let response = self.get_json(stream_url.as_str(), true)?;
        let playlist_url = response
            .get("url")
            .and_then(Value::as_str)
            .ok_or("SoundCloud не отдал HLS-плейлист")?;

        let mut base = Url::parse(playlist_url).map_err(|_| "Некорректный HLS-плейлист")?;
        let text = self.get_text(playlist_url)?;
        let mut playlist = parse_hls(&text, &base);
        if !playlist.variants.is_empty() {
            let (_, variant) = playlist
                .variants
                .iter()
                .max_by_key(|(bandwidth, _)| *bandwidth)
                .cloned()
                .ok_or("SoundCloud: пустой HLS-плейлист")?;
            base = Url::parse(&variant).map_err(|_| "Некорректный вариант HLS")?;
            let text = self.get_text(&variant)?;
            playlist = parse_hls(&text, &base);
        }
        if playlist.encrypted {
            return Err(
                "SoundCloud: трек защищён шифрованием/DRM, нативный плеер его не открывает".into(),
            );
        }
        if playlist.segments.is_empty() {
            return Err("SoundCloud: в HLS-плейлисте нет сегментов".into());
        }

        let destination = dir.join(format!("{stem}.m4a"));
        let temp = dir.join(format!(
            ".{stem}-{}.part",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or_default()
        ));
        let result = (|| -> Result<(), String> {
            let file = std::fs::File::create(&temp)
                .map_err(|error| format!("Не удалось создать файл кэша: {error}"))?;
            let mut writer = std::io::BufWriter::new(file);
            if let Some(map) = playlist.map.as_deref() {
                let bytes = self.get_bytes(map, false, MAX_SEGMENT)?;
                writer
                    .write_all(&bytes)
                    .map_err(|error| format!("Не удалось записать HLS init: {error}"))?;
            }
            for segment in &playlist.segments {
                let bytes = self
                    .get_bytes(segment, false, MAX_SEGMENT)
                    .map_err(|error| format!("HLS-сегмент SoundCloud: {error}"))?;
                writer
                    .write_all(&bytes)
                    .map_err(|error| format!("Не удалось записать HLS-сегмент: {error}"))?;
            }
            writer
                .flush()
                .map_err(|error| format!("Не удалось дописать кэш SoundCloud: {error}"))?;
            let file = writer
                .into_inner()
                .map_err(|error| format!("Не удалось закрыть кэш SoundCloud: {error}"))?;
            file.sync_all()
                .map_err(|error| format!("Не удалось сохранить кэш SoundCloud: {error}"))?;
            replace_file(&temp, &destination)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result.map(|()| destination)
    }

    fn store_progressive(
        &self,
        url: &str,
        client_id: &str,
        track_authorization: &str,
        extension: &str,
        dir: &Path,
        stem: &str,
    ) -> Result<PathBuf, String> {
        let mut url = Url::parse(url).map_err(|_| "Некорректная ссылка потока SoundCloud")?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("client_id", client_id);
            if !track_authorization.is_empty() {
                query.append_pair("track_authorization", track_authorization);
            }
        }
        let bytes = self.get_bytes(url.as_str(), true, MAX_PROGRESSIVE)?;
        if bytes.is_empty() {
            return Err("SoundCloud отдал пустой аудиофайл".into());
        }
        let destination = dir.join(format!("{stem}.{extension}"));
        let temp = dir.join(format!(
            ".{stem}-{}.part",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or_default()
        ));
        let write = std::fs::write(&temp, &bytes)
            .map_err(|error| format!("Не удалось записать аудио SoundCloud: {error}"));
        if let Err(error) = write {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        if let Err(error) = replace_file(&temp, &destination) {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        Ok(destination)
    }
}

fn status_error(status: u16, body: &[u8]) -> String {
    match status {
        401 => "SoundCloud просит войти заново: нажми L".into(),
        403 => "SoundCloud запретил запрос (403). Проверь прокси или войди заново".into(),
        404 => "SoundCloud: не найдено".into(),
        429 => "Слишком много запросов к SoundCloud, подожди немного".into(),
        _ => {
            let text = String::from_utf8_lossy(body);
            let detail = text.trim();
            if detail.is_empty() {
                format!("SoundCloud: HTTP {status}")
            } else {
                format!(
                    "SoundCloud: HTTP {status} — {}",
                    detail.chars().take(180).collect::<String>()
                )
            }
        }
    }
}

fn collection(value: &Value) -> &[Value] {
    value
        .get("collection")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn next_href(value: &Value) -> Option<String> {
    value
        .get("next_href")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|href| !href.is_empty())
        .map(str::to_string)
}

fn parse_tracks(values: &[Value]) -> Vec<ScTrackItem> {
    values.iter().filter_map(parse_track).collect()
}

fn track_id(value: &Value) -> Option<String> {
    match value.get("id")? {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

/// Трек-заглушка: SoundCloud оставляет в плейлисте только `id` и `kind`.
fn track_is_stub(value: &Value) -> bool {
    value.get("title").and_then(Value::as_str).is_none() || value.get("user").is_none()
}

fn parse_track(value: &Value) -> Option<ScTrackItem> {
    let object = value.as_object()?;
    let id = match object.get("id")? {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        _ => return None,
    };
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
        .unwrap_or("SoundCloud")
        .to_string();
    let artist = object
        .get("user")
        .and_then(|user| user.get("username"))
        .and_then(Value::as_str)
        .or_else(|| {
            object
                .get("publisher_metadata")
                .and_then(|meta| meta.get("artist"))
                .and_then(Value::as_str)
        })
        .filter(|artist| !artist.is_empty())
        .unwrap_or("SoundCloud")
        .to_string();
    let webpage_url = object
        .get("permalink_url")
        .and_then(Value::as_str)
        .filter(|url| url.starts_with("http"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://soundcloud.com/tracks/{id}"));
    let duration_ms = object
        .get("duration")
        .and_then(Value::as_u64)
        .filter(|duration| *duration > 0);
    let thumbnail = object
        .get("artwork_url")
        .and_then(Value::as_str)
        .or_else(|| {
            object
                .get("user")
                .and_then(|user| user.get("avatar_url"))
                .and_then(Value::as_str)
        })
        .filter(|url| url.starts_with("http"))
        .map(str::to_string);
    Some(ScTrackItem {
        id,
        title,
        artist,
        webpage_url,
        duration_ms,
        thumbnail,
    })
}

fn parse_playlist(value: &Value) -> Option<ScPlaylist> {
    let object = value.as_object()?;
    let id = match object.get("id")? {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        _ => return None,
    };
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
        .unwrap_or("SoundCloud")
        .to_string();
    let author = object
        .get("user")
        .and_then(|user| user.get("username"))
        .and_then(Value::as_str)
        .unwrap_or("SoundCloud")
        .to_string();
    let track_count = object
        .get("track_count")
        .and_then(Value::as_u64)
        .unwrap_or_default() as u32;
    let artwork_url = object
        .get("artwork_url")
        .and_then(Value::as_str)
        .or_else(|| {
            object
                .get("user")
                .and_then(|user| user.get("avatar_url"))
                .and_then(Value::as_str)
        })
        .filter(|url| url.starts_with("http"))
        .map(str::to_string);
    Some(ScPlaylist {
        id,
        title,
        author,
        track_count,
        artwork_url,
    })
}

fn parse_user(value: &Value) -> Option<ScUser> {
    let object = value.as_object()?;
    let id = match object.get("id")? {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        _ => return None,
    };
    let username = object
        .get("username")
        .and_then(Value::as_str)
        .filter(|username| !username.is_empty())?
        .to_string();
    Some(ScUser {
        id,
        username,
        permalink_url: object
            .get("permalink_url")
            .and_then(Value::as_str)
            .map(str::to_string),
        avatar_url: object
            .get("avatar_url")
            .and_then(Value::as_str)
            .map(str::to_string),
        likes_count: object
            .get("likes_count")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        playlist_count: object
            .get("playlist_count")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
    })
}

fn unplayable_reason(track: &Value) -> Option<String> {
    if track.get("streamable").and_then(Value::as_bool) == Some(false) {
        return Some(
            "SoundCloud: трек недоступен для прослушивания (SoundCloud Go+ или DRM)".into(),
        );
    }
    if track.get("access").and_then(Value::as_str) == Some("blocked") {
        return Some("SoundCloud: трек заблокирован для этого аккаунта/региона".into());
    }
    if track.get("policy").and_then(Value::as_str) == Some("BLOCK") {
        return Some("SoundCloud: трек заблокирован (policy=BLOCK)".into());
    }
    None
}

#[derive(Debug)]
struct StreamCandidate {
    score: u32,
    protocol: String,
    url: String,
    extension: String,
}

fn stream_candidates(track: &Value) -> Vec<StreamCandidate> {
    let mut out = Vec::new();
    let Some(transcodings) = track
        .get("media")
        .and_then(|media| media.get("transcodings"))
        .and_then(Value::as_array)
    else {
        return out;
    };
    for transcoding in transcodings {
        let Some(url) = transcoding.get("url").and_then(Value::as_str) else {
            continue;
        };
        let protocol = transcoding
            .get("format")
            .and_then(|format| format.get("protocol"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if protocol != "hls" && protocol != "progressive" {
            continue;
        }
        let preset = transcoding
            .get("preset")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // yt-dlp считает `abr`-пресеты сломанными; не тратим на них запросы.
        if preset.split('_').next() == Some("abr") {
            continue;
        }
        let mime = transcoding
            .get("format")
            .and_then(|format| format.get("mime_type"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let score = if protocol == "hls" {
            10_000 + preset_score(preset)
        } else {
            preset_score(preset)
        };
        let extension = if protocol == "hls" {
            "m4a".to_string()
        } else if mime.contains("mp4") || mime.contains("aac") {
            "m4a".to_string()
        } else {
            "mp3".to_string()
        };
        out.push(StreamCandidate {
            score,
            protocol: protocol.to_string(),
            url: url.to_string(),
            extension,
        });
    }
    out.sort_by(|a, b| b.score.cmp(&a.score));
    out
}

/// Транскодинги с DRM/шифрованием: их не обходим, а честно сообщаем об ошибке.
fn has_drm(track: &Value) -> bool {
    track
        .get("media")
        .and_then(|media| media.get("transcodings"))
        .and_then(Value::as_array)
        .is_some_and(|transcodings| {
            transcodings.iter().any(|transcoding| {
                transcoding
                    .get("format")
                    .and_then(|format| format.get("protocol"))
                    .and_then(Value::as_str)
                    .is_some_and(|protocol| {
                        protocol.starts_with("ctr-")
                            || protocol.starts_with("cbc-")
                            || protocol.contains("encrypted")
                    })
            })
        })
}

fn preset_score(preset: &str) -> u32 {
    match preset {
        "aac_160k" => 160,
        "abr_sq" => 155,
        "aac_96k" => 96,
        "mp3_160k" => 160,
        "mp3_128k" => 128,
        "aac_64k" => 64,
        "mp3_96k" => 96,
        "mp3_64k" => 64,
        "opus_160k" => 150,
        "opus_96k" => 90,
        _ => 80,
    }
}

// ----- HLS ----------------------------------------------------------------

#[derive(Debug, Default, PartialEq, Eq)]
struct HlsPlaylist {
    map: Option<String>,
    segments: Vec<String>,
    variants: Vec<(u64, String)>,
    encrypted: bool,
}

fn parse_hls(text: &str, base: &Url) -> HlsPlaylist {
    let mut playlist = HlsPlaylist::default();
    let mut pending_bandwidth = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(value) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = attribute(value, "URI") {
                playlist.map = Some(resolve_uri(base, &uri));
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("#EXT-X-KEY:") {
            let method = attribute(value, "METHOD").unwrap_or_default();
            if !method.eq_ignore_ascii_case("NONE") {
                playlist.encrypted = true;
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending_bandwidth = Some(
                attribute(value, "BANDWIDTH")
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or_default(),
            );
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let uri = resolve_uri(base, line);
        if let Some(bandwidth) = pending_bandwidth.take() {
            playlist.variants.push((bandwidth, uri));
        } else {
            playlist.segments.push(uri);
        }
    }
    playlist
}

fn attribute(list: &str, key: &str) -> Option<String> {
    let mut rest = list;
    while let Some(position) = rest.find(key) {
        let before = rest[..position].chars().next_back();
        if before.is_none_or(|ch| ch == ',' || ch.is_whitespace()) {
            let after = rest[position + key.len()..].trim_start();
            if let Some(after) = after.strip_prefix('=') {
                let after = after.trim_start();
                if let Some(after) = after.strip_prefix('"') {
                    let end = after.find('"')?;
                    return Some(after[..end].to_string());
                }
                let end = after.find(',').unwrap_or(after.len());
                return Some(after[..end].trim().to_string());
            }
        }
        rest = &rest[position + key.len()..];
    }
    None
}

fn resolve_uri(base: &Url, uri: &str) -> String {
    base.join(uri)
        .map(|url| url.into())
        .unwrap_or_else(|_| uri.to_string())
}

// ----- Client ID helpers ---------------------------------------------------

/// Общий `client_id` для всех воркеров процесса: скрейпинг JS делается один раз.
fn shared_client_id() -> &'static std::sync::Mutex<Option<String>> {
    static SHARED: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
        std::sync::OnceLock::new();
    SHARED.get_or_init(|| std::sync::Mutex::new(None))
}

fn asset_urls(html: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let needle = "https://a-v2.sndcdn.com/assets/";
    let mut offset = 0;
    while let Some(found) = html[offset..].find(needle) {
        let start = offset + found;
        let rest = &html[start..];
        let end = rest
            .find(|ch: char| ch == '"' || ch == '\'' || ch == ')' || ch.is_whitespace())
            .unwrap_or(rest.len());
        if end > needle.len() {
            urls.push(rest[..end].to_string());
        }
        offset = start + end.max(1);
    }
    urls.sort();
    urls.dedup();
    urls
}

fn find_client_id(text: &str) -> Option<String> {
    let needle = "client_id";
    let bytes = text.as_bytes();
    let mut offset = 0;
    while let Some(found) = text[offset..].find(needle) {
        let mut index = offset + found + needle.len();
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || !matches!(bytes[index], b':' | b'=') {
            offset = index.max(offset + found + 1);
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index < bytes.len() && matches!(bytes[index], b'"' | b'\'') {
            index += 1;
        }
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_alphanumeric() {
            index += 1;
        }
        let candidate = &text[start..index];
        if candidate.len() == 32 && candidate.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Some(candidate.to_string());
        }
        offset = start.max(offset + found + 1);
    }
    None
}

// ----- Кэш -----------------------------------------------------------------

pub fn cache_dir() -> PathBuf {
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

fn cached_file(dir: &Path, stem: &str) -> Option<PathBuf> {
    CACHE_EXTENSIONS.iter().find_map(|extension| {
        let path = dir.join(format!("{stem}.{extension}"));
        (path.is_file() && path.metadata().map(|meta| meta.len() > 0).unwrap_or(false))
            .then_some(path)
    })
}

fn replace_file(temp: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        let _ = std::fs::remove_file(destination);
    }
    std::fs::rename(temp, destination)
        .map_err(|error| format!("Не удалось сохранить кэш SoundCloud: {error}"))
}

/// Предельный размер кэша SoundCloud: 2 ГБ.
pub const CACHE_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

fn cache_entries(dir: &Path) -> Vec<(std::time::SystemTime, u64, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            Some((
                metadata.modified().unwrap_or(std::time::UNIX_EPOCH),
                metadata.len(),
                entry.path(),
            ))
        })
        .collect()
}

/// Сколько байт и файлов лежит в кэше.
pub fn cache_stats(dir: &Path) -> (u64, usize) {
    let entries = cache_entries(dir);
    (
        entries.iter().map(|(_, size, _)| *size).sum(),
        entries.len(),
    )
}

/// Удаляет самые старые треки, пока кэш не влезет в лимит.
pub fn enforce_cache_limit(dir: &Path) {
    enforce_cache_limit_at(dir, CACHE_LIMIT_BYTES);
}

fn enforce_cache_limit_at(dir: &Path, limit: u64) {
    let mut entries = cache_entries(dir);
    let mut total: u64 = entries.iter().map(|(_, size, _)| *size).sum();
    if total <= limit {
        return;
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.2.cmp(&right.2)));
    for (_, size, path) in entries {
        if total <= limit {
            break;
        }
        // Файл может быть занят плеером: тогда пропускаем и берём следующий.
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

/// Полностью очищает кэш и возвращает освобождённое место.
pub fn clear_cache(dir: &Path) -> u64 {
    let mut freed = 0;
    for (_, size, path) in cache_entries(dir) {
        if std::fs::remove_file(&path).is_ok() {
            freed += size;
        }
    }
    freed
}

pub fn format_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = MB * 1024.0;
    let bytes_f = bytes as f64;
    if bytes_f >= GB {
        format!("{:.1} ГБ", bytes_f / GB)
    } else if bytes_f >= MB {
        format!("{:.0} МБ", bytes_f / MB)
    } else {
        format!("{} КБ", bytes / 1024)
    }
}

// ----- Вход через браузер --------------------------------------------------

/// Браузеры, из которых `yt-dlp` умеет забирать cookies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScBrowser {
    Firefox,
    Chrome,
    Edge,
    #[default]
    Opera,
    Vivaldi,
    Brave,
    Chromium,
}

impl ScBrowser {
    pub const ALL: [Self; 7] = [
        Self::Firefox,
        Self::Chrome,
        Self::Edge,
        Self::Opera,
        Self::Vivaldi,
        Self::Brave,
        Self::Chromium,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Firefox => "firefox",
            Self::Chrome => "chrome",
            Self::Edge => "edge",
            Self::Opera => "opera",
            Self::Vivaldi => "vivaldi",
            Self::Brave => "brave",
            Self::Chromium => "chromium",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Chrome => "Chrome",
            Self::Edge => "Edge",
            Self::Opera => "Opera",
            Self::Vivaldi => "Vivaldi",
            Self::Brave => "Brave",
            Self::Chromium => "Chromium",
        }
    }

    pub fn from_key(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "firefox" => Self::Firefox,
            "chrome" => Self::Chrome,
            "edge" => Self::Edge,
            "opera" => Self::Opera,
            "vivaldi" => Self::Vivaldi,
            "brave" => Self::Brave,
            "chromium" => Self::Chromium,
            _ => Self::default(),
        }
    }

    pub fn next(self) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Имя процесса, по которому видно, запущен ли браузер.
    fn process_name(self) -> &'static str {
        match self {
            Self::Firefox => "firefox.exe",
            Self::Chrome | Self::Chromium => "chrome.exe",
            Self::Edge => "msedge.exe",
            Self::Opera => "opera.exe",
            Self::Vivaldi => "vivaldi.exe",
            Self::Brave => "brave.exe",
        }
    }

    fn executable(self) -> Option<PathBuf> {
        #[cfg(windows)]
        {
            let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
            let program_files = std::env::var_os("PROGRAMFILES").map(PathBuf::from);
            let program_files_x86 = std::env::var_os("PROGRAMFILES(X86)").map(PathBuf::from);
            let mut candidates = Vec::new();
            let mut push = |root: &Option<PathBuf>, parts: &[&str]| {
                if let Some(root) = root {
                    let mut path = root.clone();
                    for part in parts {
                        path.push(part);
                    }
                    candidates.push(path);
                }
            };
            match self {
                Self::Firefox => {
                    push(&local, &["Mozilla Firefox", "firefox.exe"]);
                    push(&program_files, &["Mozilla Firefox", "firefox.exe"]);
                    push(&program_files_x86, &["Mozilla Firefox", "firefox.exe"]);
                }
                Self::Chrome => {
                    push(&local, &["Google", "Chrome", "Application", "chrome.exe"]);
                    push(
                        &program_files,
                        &["Google", "Chrome", "Application", "chrome.exe"],
                    );
                    push(
                        &program_files_x86,
                        &["Google", "Chrome", "Application", "chrome.exe"],
                    );
                }
                Self::Edge => {
                    push(
                        &program_files_x86,
                        &["Microsoft", "Edge", "Application", "msedge.exe"],
                    );
                    push(
                        &program_files,
                        &["Microsoft", "Edge", "Application", "msedge.exe"],
                    );
                }
                Self::Opera => {
                    push(&local, &["Programs", "Opera", "opera.exe"]);
                    push(&program_files, &["Opera", "opera.exe"]);
                    push(&program_files_x86, &["Opera", "opera.exe"]);
                }
                Self::Vivaldi => {
                    push(&local, &["Vivaldi", "Application", "vivaldi.exe"]);
                    push(&program_files, &["Vivaldi", "Application", "vivaldi.exe"]);
                }
                Self::Brave => {
                    push(
                        &local,
                        &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
                    );
                    push(
                        &program_files,
                        &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
                    );
                    push(
                        &program_files_x86,
                        &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
                    );
                }
                Self::Chromium => {
                    push(&local, &["Chromium", "Application", "chrome.exe"]);
                    push(&program_files, &["Chromium", "Application", "chrome.exe"]);
                }
            }
            return candidates.into_iter().find(|path| path.is_file());
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// Значение для `yt-dlp --cookies-from-browser`.
    fn yt_dlp_source(self) -> String {
        if self == Self::Opera
            && let Some(profile) = main_opera_profile()
        {
            return format!("opera:{}", profile.display());
        }
        self.key().to_string()
    }

    fn is_running(self) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let Ok(output) = Command::new("tasklist")
                .args([
                    "/FI",
                    &format!("IMAGENAME eq {}", self.process_name()),
                    "/NH",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            else {
                return false;
            };
            String::from_utf8_lossy(&output.stdout)
                .to_ascii_lowercase()
                .contains(&self.process_name().to_ascii_lowercase())
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn open(self, url: &str) -> Result<(), String> {
        let exe = self.executable().ok_or_else(|| {
            format!(
                "{} не найден. Выбери установленный браузер: O → SoundCloud → Браузер",
                self.label()
            )
        })?;
        Command::new(exe)
            .arg(url)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Не удалось открыть {}: {error}", self.label()))
    }

    fn reopen(self) {
        if let Some(exe) = self.executable() {
            let _ = Command::new(exe).spawn();
        }
    }
}

/// Профиль обычного Opera (не временный).
fn main_opera_profile() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let roaming = std::env::var_os("APPDATA")?;
        let profile = PathBuf::from(roaming)
            .join("Opera Software")
            .join("Opera Stable");
        return profile.is_dir().then_some(profile);
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn wait_until(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    loop {
        if check() {
            return true;
        }
        if started.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Вход через выбранный браузер.
///
/// Открывает страницу входа, ждёт, пока пользователь закроет браузер
/// (иначе cookie-база может быть заблокирована), забирает `oauth_token`
/// через `yt-dlp` и снова запускает браузер.
pub fn login_with_browser(
    browser: ScBrowser,
    proxy: Option<&str>,
    mut notify: impl FnMut(&str),
) -> Result<(String, ScUser), String> {
    let was_running = browser.is_running();
    browser.open("https://soundcloud.com/signin")?;
    notify(&format!(
        "Войди в SoundCloud в {}, затем закрой его",
        browser.label()
    ));

    // Если браузер только что запущен, дождёмся, пока он появится в процессах.
    if !was_running {
        let _ = wait_until(Duration::from_secs(30), || browser.is_running());
    }

    notify(&format!("Жду закрытия {}…", browser.label()));
    if !wait_until(Duration::from_secs(600), || !browser.is_running()) {
        return Err(format!(
            "{} всё ещё открыт — закрой его и попробуй снова",
            browser.label()
        ));
    }
    std::thread::sleep(Duration::from_millis(700));
    notify(&format!("{} закрыт — забираю вход…", browser.label()));

    let result = import_from_browser(browser, proxy);

    // Возвращаем браузер пользователю, если он сейчас закрыт.
    if !browser.is_running() {
        notify(&format!("Открываю {} снова…", browser.label()));
        browser.reopen();
    }
    result
}

/// Забрать `oauth_token` из cookie-базы выбранного браузера без его закрытия.
///
/// Это тот же путь, которым YouTube Music импортирует cookies: `yt-dlp`
/// читает профиль браузера и временно выгружает cookie в отдельный файл.
pub fn import_from_browser(
    browser: ScBrowser,
    proxy: Option<&str>,
) -> Result<(String, ScUser), String> {
    let token = export_token(browser, proxy)?;
    let mut api = ScApi::new(proxy, Some(&token))?;
    let user = api.me().map_err(|error| {
        format!(
            "SoundCloud не подтвердил вход из {}: {error}",
            browser.label()
        )
    })?;
    Ok((token, user))
}

/// Вход по токену, который пользователь вставил вручную.
///
/// Принимает сам `oauth_token`, строку `oauth_token=...` или Netscape-cookie,
/// чтобы не приходилось объяснять формат.
pub fn login_with_token(input: &str, proxy: Option<&str>) -> Result<(String, ScUser), String> {
    let token = normalize_oauth_token(input)
        .ok_or("Не похоже на токен SoundCloud. Нужен oauth_token или строка с oauth_token=…")?;
    let mut api = ScApi::new(proxy, Some(&token))?;
    let user = api
        .me()
        .map_err(|error| format!("Токен SoundCloud не подошёл: {error}"))?;
    Ok((token, user))
}

/// Достаёт `oauth_token` из значения, строки `oauth_token=…` или cookie-файла.
pub fn normalize_oauth_token(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let mut candidate = input
        .strip_prefix("OAuth ")
        .or_else(|| input.strip_prefix("oauth "))
        .unwrap_or(input)
        .trim();

    if candidate.contains("oauth_token") {
        for line in candidate.lines() {
            let line = line.trim_start_matches("#HttpOnly_");
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() >= 7 && fields[5].trim() == "oauth_token" {
                let value = fields[6].trim().trim_matches('"');
                if is_token_like(value) {
                    return Some(value.to_string());
                }
            }
            for part in line.split([';', '&', ' ', '\t']) {
                if let Some((name, value)) = part.split_once('=')
                    && name.trim() == "oauth_token"
                {
                    let value = value.trim().trim_matches('"');
                    if is_token_like(value) {
                        return Some(value.to_string());
                    }
                }
            }
        }
        // Пробельный вариант Netscape-строки (например, после вставки в поле,
        // где табы и переводы строк заменились пробелами).
        let fields: Vec<&str> = candidate.split_whitespace().collect();
        if let Some(index) = fields.iter().position(|field| *field == "oauth_token")
            && let Some(value) = fields.get(index + 1)
        {
            let value = value.trim_matches('"');
            if is_token_like(value) {
                return Some(value.to_string());
            }
        }
        return None;
    }

    candidate = candidate.trim_matches('"').trim();
    is_token_like(candidate).then(|| candidate.to_string())
}

fn is_token_like(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_.~+/=".contains(ch))
}

fn export_token(browser: ScBrowser, proxy: Option<&str>) -> Result<String, String> {
    let bin =
        find_yt_dlp().ok_or("yt-dlp не найден. Нажми I, чтобы установить его автоматически")?;
    let cookie_file = std::env::temp_dir().join(format!(
        "music-cli-sc-cookies-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or_default()
    ));
    let source = browser.yt_dlp_source();
    let mut last_error = String::new();
    for attempt in 0..3 {
        let _ = std::fs::remove_file(&cookie_file);
        let mut command = hidden_cmd(&bin);
        command.args([
            "--ignore-config",
            "--no-cache-dir",
            "--no-plugin-dirs",
            "--no-warnings",
            "--socket-timeout",
            "20",
            "--simulate",
            "--skip-download",
            "--no-playlist",
        ]);
        command.arg("--cookies-from-browser").arg(&source);
        command.arg("--cookies").arg(&cookie_file);
        if let Some(proxy) = proxy.map(str::trim).filter(|proxy| !proxy.is_empty()) {
            command.arg("--proxy").arg(proxy);
        }
        command.arg("https://soundcloud.com/");
        let output = command
            .output()
            .map_err(|error| format!("Не удалось запустить yt-dlp для cookie: {error}"))?;
        let cookie_text = std::fs::read_to_string(&cookie_file).ok();
        if let Some(token) = cookie_text.as_deref().and_then(parse_cookie_token) {
            let _ = std::fs::remove_file(&cookie_file);
            return Ok(token);
        }
        // Cookie-база прочиталась, но входа SoundCloud в ней нет — повторять
        // бессмысленно, пользователю нужно войти в аккаунт.
        let has_cookies = cookie_text.as_deref().is_some_and(|text| {
            text.lines().any(|line| {
                let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
                !line.starts_with('#') && !line.trim().is_empty()
            })
        });
        if has_cookies {
            let _ = std::fs::remove_file(&cookie_file);
            return Err(format!(
                "В профиле {} нет входа в SoundCloud — войди в аккаунт и попробуй снова",
                browser.label()
            ));
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lower = stderr.to_ascii_lowercase();
        let locked = [
            "could not copy",
            "permissionerror",
            "locked",
            "app-bound",
            "appbound",
            "dpapi",
            "decrypt",
        ]
        .iter()
        .any(|needle| lower.contains(needle));
        if locked {
            let _ = std::fs::remove_file(&cookie_file);
            return Err(format!(
                "{} заблокировал базу cookies. Закрой браузер и попробуй снова или вставь oauth_token вручную",
                browser.label()
            ));
        }
        last_error = stderr
            .lines()
            .chain(String::from_utf8_lossy(&output.stdout).lines())
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("yt-dlp не смог прочитать cookie")
            .trim()
            .to_string();
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(900));
        }
    }
    let _ = std::fs::remove_file(&cookie_file);
    Err(format!(
        "Не удалось получить вход SoundCloud из {}: {last_error}",
        browser.label()
    ))
}

fn parse_cookie_token(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() >= 7 && fields[0].contains("soundcloud.com") && fields[5] == "oauth_token" {
            let value = fields[6].trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

// ----- Скачивание файла (осталось на yt-dlp) --------------------------------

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

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> ScTrackItem {
        ScTrackItem {
            id: "12/34".into(),
            title: String::new(),
            artist: String::new(),
            webpage_url: "https://soundcloud.com/a/b".into(),
            duration_ms: None,
            thumbnail: None,
        }
    }

    fn cache_test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("music-cli-sc-cache-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_sized(path: &Path, bytes: usize) {
        std::fs::write(path, vec![0u8; bytes]).unwrap();
    }

    fn set_modified(path: &Path, seconds: u64) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)),
        )
        .unwrap();
    }

    #[test]
    fn cache_limit_evicts_oldest_tracks_first() {
        let dir = cache_test_dir("limit");
        let old = dir.join("old.m4a");
        let mid = dir.join("mid.mp3");
        let new = dir.join("new.opus");
        for (path, age) in [(&old, 10), (&mid, 20), (&new, 30)] {
            write_sized(path, 100);
            set_modified(path, 1_700_000_000 + age);
        }
        enforce_cache_limit_at(&dir, 250);
        assert!(!old.exists());
        assert!(mid.exists());
        assert!(new.exists());
        assert_eq!(cache_stats(&dir), (200, 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_limit_keeps_everything_when_under_limit() {
        let dir = cache_test_dir("under");
        write_sized(&dir.join("a.m4a"), 100);
        write_sized(&dir.join("b.m4a"), 100);
        enforce_cache_limit_at(&dir, 250);
        assert_eq!(cache_stats(&dir), (200, 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_cache_removes_partial_downloads_too() {
        let dir = cache_test_dir("clear");
        write_sized(&dir.join("track.m4a"), 120);
        write_sized(&dir.join(".track-1.part"), 80);
        assert_eq!(cache_stats(&dir), (200, 2));
        assert_eq!(clear_cache(&dir), 200);
        assert_eq!(cache_stats(&dir), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_cache_sizes() {
        assert_eq!(format_size(0), "0 КБ");
        assert_eq!(format_size(1536), "1 КБ");
        assert_eq!(format_size(5 * 1024 * 1024), "5 МБ");
        assert_eq!(format_size(CACHE_LIMIT_BYTES), "2.0 ГБ");
    }

    #[test]
    fn cache_stem_keeps_safe_characters() {
        let mut item = track();
        assert_eq!(cache_stem(&item), "1234");
        item.id.clear();
        assert!(!cache_stem(&item).is_empty());
    }

    #[test]
    fn browsers_round_trip_keys_and_cycle() {
        assert_eq!(ScBrowser::default(), ScBrowser::Opera);
        for browser in ScBrowser::ALL {
            assert_eq!(ScBrowser::from_key(browser.key()), browser);
            assert_eq!(browser.next().prev(), browser);
            assert_eq!(browser.prev().next(), browser);
        }
        assert_eq!(ScBrowser::from_key("неизвестный"), ScBrowser::default());
        assert_eq!(ScBrowser::Opera.next(), ScBrowser::Vivaldi);
        assert_eq!(ScBrowser::Opera.prev(), ScBrowser::Edge);
    }

    #[test]
    fn finds_client_id_in_web_source() {
        let source = r#"window.__sc={client_id:"jGxaFqrSFtZuUZeKLvbqTVzrhnLXyWKP"};"#;
        assert_eq!(
            find_client_id(source).as_deref(),
            Some("jGxaFqrSFtZuUZeKLvbqTVzrhnLXyWKP")
        );
        assert_eq!(find_client_id("client_id='too-short'"), None);
        assert_eq!(find_client_id("nothing here"), None);
    }

    #[test]
    fn extracts_asset_urls() {
        let html = r#"<script src="https://a-v2.sndcdn.com/assets/0-abc.js"></script>
            <script src='https://a-v2.sndcdn.com/assets/1-def.js'></script>"#;
        assert_eq!(
            asset_urls(html),
            vec![
                "https://a-v2.sndcdn.com/assets/0-abc.js",
                "https://a-v2.sndcdn.com/assets/1-def.js"
            ]
        );
    }

    #[test]
    fn parses_track_and_likes() {
        let value = serde_json::json!({
            "collection": [
                {
                    "id": 123,
                    "title": "Track",
                    "duration": 61500,
                    "artwork_url": "https://i.example/art.jpg",
                    "permalink_url": "https://soundcloud.com/artist/track",
                    "user": {"username": "Artist"}
                },
                null
            ]
        });
        let tracks = parse_tracks(collection(&value));
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "123");
        assert_eq!(tracks[0].artist, "Artist");
        assert_eq!(tracks[0].duration_ms, Some(61_500));
    }

    #[test]
    fn parses_playlist_and_user() {
        let playlist = parse_playlist(&serde_json::json!({
            "id": 7,
            "title": "My set",
            "track_count": 3,
            "artwork_url": "https://i.example/set.jpg",
            "user": {"username": "Artist"}
        }))
        .unwrap();
        assert_eq!(playlist.id, "7");
        assert_eq!(playlist.track_count, 3);
        assert_eq!(playlist.author, "Artist");

        let user = parse_user(&serde_json::json!({
            "id": 42,
            "username": "me",
            "likes_count": 10,
            "playlist_count": 2
        }))
        .unwrap();
        assert_eq!(user.username, "me");
        assert_eq!(user.likes_count, 10);
    }

    #[test]
    fn parses_hls_media_playlist() {
        let base = Url::parse("https://playback.example/a/playlist.m3u8").unwrap();
        let text = r#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI="init.mp4?token=1"
#EXTINF:10.0,
data000.m4s
#EXTINF:10.0,
https://cdn.example/data001.m4s
"#;
        let playlist = parse_hls(text, &base);
        assert!(!playlist.encrypted);
        assert_eq!(
            playlist.map.as_deref(),
            Some("https://playback.example/a/init.mp4?token=1")
        );
        assert_eq!(
            playlist.segments,
            vec![
                "https://playback.example/a/data000.m4s",
                "https://cdn.example/data001.m4s"
            ]
        );
    }

    #[test]
    fn parses_hls_master_and_detects_encryption() {
        let base = Url::parse("https://playback.example/a/playlist.m3u8").unwrap();
        let master = r#"#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=96000,CODECS="mp4a.40.2"
low.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=160000
high.m3u8
"#;
        let playlist = parse_hls(master, &base);
        assert_eq!(
            playlist.variants,
            vec![
                (96_000, "https://playback.example/a/low.m3u8".to_string()),
                (160_000, "https://playback.example/a/high.m3u8".to_string())
            ]
        );
        let encrypted = parse_hls(
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\nseg.m4s\n",
            &base,
        );
        assert!(encrypted.encrypted);
    }

    #[test]
    fn parses_oauth_token_from_netscape_cookies() {
        let text = "# Netscape HTTP Cookie File\n\
            #HttpOnly_.soundcloud.com\tTRUE\t/\tTRUE\t0\toauth_token\t2-abc_DEF\n\
            .soundcloud.com\tTRUE\t/\tFALSE\t0\tother\tvalue\n";
        assert_eq!(parse_cookie_token(text).as_deref(), Some("2-abc_DEF"));
        assert_eq!(parse_cookie_token(""), None);
    }

    #[test]
    fn prefers_hls_160k() {
        let track = serde_json::json!({
            "media": {"transcodings": [
                {"preset": "aac_96k", "url": "https://api/96", "format": {"protocol": "hls", "mime_type": "audio/mp4"}},
                {"preset": "mp3_128k", "url": "https://api/128", "format": {"protocol": "progressive", "mime_type": "audio/mpeg"}},
                {"preset": "aac_160k", "url": "https://api/160", "format": {"protocol": "hls", "mime_type": "audio/mp4"}}
            ]}
        });
        let candidates = stream_candidates(&track);
        assert_eq!(candidates[0].url, "https://api/160");
        assert_eq!(candidates[0].extension, "m4a");
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.protocol == "progressive")
        );
    }

    #[test]
    fn skips_broken_abr_and_detects_drm() {
        let track = serde_json::json!({
            "media": {"transcodings": [
                {"preset": "abr_sq", "url": "https://api/abr", "format": {"protocol": "hls", "mime_type": "audio/mp4"}},
                {"preset": "aac_96k", "url": "https://api/96", "format": {"protocol": "hls", "mime_type": "audio/mp4"}}
            ]}
        });
        let candidates = stream_candidates(&track);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].url, "https://api/96");
        assert!(!has_drm(&track));

        let drm = serde_json::json!({
            "media": {"transcodings": [
                {"preset": "aac_160k", "url": "https://api/ctr", "format": {"protocol": "ctr-encrypted-hls", "mime_type": "audio/mp4"}}
            ]}
        });
        assert!(has_drm(&drm));
        assert!(stream_candidates(&drm).is_empty());
    }

    #[test]
    fn detects_playlist_track_stubs() {
        let stub = serde_json::json!({
            "id": 1,
            "kind": "track",
            "monetization_model": "NOT_APPLICABLE",
            "policy": "ALLOW"
        });
        assert!(track_is_stub(&stub));
        let full = serde_json::json!({
            "id": 2,
            "title": "track",
            "user": {"username": "artist"}
        });
        assert!(!track_is_stub(&full));
    }

    #[test]
    fn normalizes_pasted_oauth_tokens() {
        assert_eq!(
            normalize_oauth_token("  2-abc_DEF  ").as_deref(),
            Some("2-abc_DEF")
        );
        assert_eq!(
            normalize_oauth_token("oauth_token=2-abc_DEF; Path=/").as_deref(),
            Some("2-abc_DEF")
        );
        assert_eq!(
            normalize_oauth_token("Authorization: OAuth 2-abc_DEF").as_deref(),
            None
        );
        assert_eq!(
            normalize_oauth_token("OAuth 2-abc_DEF").as_deref(),
            Some("2-abc_DEF")
        );
        assert_eq!(
            normalize_oauth_token(
                "# Netscape HTTP Cookie File\n\
                 #HttpOnly_.soundcloud.com\tTRUE\t/\tTRUE\t0\toauth_token\t2-abc_DEF\n"
            )
            .as_deref(),
            Some("2-abc_DEF")
        );
        assert_eq!(
            normalize_oauth_token(".soundcloud.com TRUE / TRUE 0 oauth_token 2-abc_DEF").as_deref(),
            Some("2-abc_DEF")
        );
        assert_eq!(normalize_oauth_token(""), None);
        assert_eq!(normalize_oauth_token("не токен"), None);
    }

    #[test]
    #[ignore = "сетевой тест: реальный токен SoundCloud"]
    fn live_probe_account_endpoints() {
        let proxy = std::env::var("SC_TEST_PROXY").ok();
        let token = std::env::var("SC_TEST_TOKEN").expect("SC_TEST_TOKEN");
        let mut api = ScApi::new(proxy.as_deref(), Some(&token)).expect("клиент");
        let me = api.me().expect("профиль");
        eprintln!(
            "me: id={} username={} likes={} playlists={}",
            me.id, me.username, me.likes_count, me.playlist_count
        );
        match api.playlists() {
            Ok(playlists) => {
                eprintln!("playlists: {}", playlists.len());
                for playlist in &playlists {
                    eprintln!(
                        "   {} — {} ({} треков)",
                        playlist.author, playlist.title, playlist.track_count
                    );
                }
                if let Some(playlist) = playlists.first() {
                    match api.playlist_tracks(&playlist.id) {
                        Ok(tracks) => {
                            let stubs = tracks
                                .iter()
                                .filter(|track| {
                                    track.title == "SoundCloud" && track.artist == "SoundCloud"
                                })
                                .count();
                            eprintln!("playlist_tracks: {} (заглушек: {stubs})", tracks.len());
                            for track in tracks.iter().take(5) {
                                eprintln!("   {} — {}", track.artist, track.title);
                            }
                        }
                        Err(error) => eprintln!("ERR playlist_tracks: {error}"),
                    }
                }
            }
            Err(error) => eprintln!("ERR playlists: {error}"),
        }
        match api.likes() {
            Ok(tracks) => {
                eprintln!("likes: {}", tracks.len());
                for track in &tracks {
                    eprintln!("   {} — {}", track.artist, track.title);
                }
            }
            Err(error) => eprintln!("ERR likes: {error}"),
        }
        match api.feed() {
            Ok((tracks, _)) => eprintln!("feed: {}", tracks.len()),
            Err(error) => eprintln!("ERR feed: {error}"),
        }
    }

    #[test]
    #[ignore = "сетевой тест: нужен реальный прокси SoundCloud"]
    fn live_native_search_and_hls() {
        let proxy = std::env::var("SC_TEST_PROXY").ok();
        let mut api = ScApi::new(proxy.as_deref(), None).expect("клиент");
        let tracks = api.search("flume").expect("поиск");
        assert!(!tracks.is_empty(), "поиск вернул пусто");
        eprintln!("найдено {} треков", tracks.len());
        let mut played = 0;
        for track in tracks.iter().take(3) {
            match api.download_audio(track) {
                Ok(path) => {
                    let size = path.metadata().map(|meta| meta.len()).unwrap_or(0);
                    eprintln!("ok {:?} {} байт", path, size);
                    assert!(size > 0, "пустой файл кэша");
                    played += 1;
                }
                Err(error) => eprintln!("skip {}: {error}", track.id),
            }
        }
        assert!(played > 0, "ни один трек не скачался");
    }
}
