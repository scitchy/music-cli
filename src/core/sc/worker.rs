use super::api::{self, ScApi};
use super::model::{ScPlaylist, ScTrackItem, ScUser};
use crate::core::queue::ResolveKey;
use crate::core::stream::youtube::ResolvedSource;
use crate::core::types::{TrackSource, YtTrackItem};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::path::PathBuf;

/// Клиент переиспользуется между запросами, пока совпадают прокси и токен.
fn api_slot<'a>(
    slot: &'a mut Option<ScApi>,
    proxy: Option<&str>,
    token: Option<&str>,
) -> Result<&'a mut ScApi, String> {
    let same = slot.as_ref().is_some_and(|api| api.matches(proxy, token));
    if !same {
        *slot = Some(ScApi::new(proxy, token)?);
    }
    Ok(slot.as_mut().expect("ScApi создан выше"))
}

// ----- Поиск ----------------------------------------------------------------

pub struct ScSearchRequest {
    pub generation: u64,
    pub query: String,
    pub proxy: Option<String>,
    pub token: Option<String>,
}

pub struct ScSearchResponse {
    pub generation: u64,
    pub result: Result<Vec<ScTrackItem>, String>,
}

pub fn spawn_search() -> (Sender<ScSearchRequest>, Receiver<ScSearchResponse>) {
    let (tx, requests) = bounded::<ScSearchRequest>(8);
    let (responses, rx) = bounded::<ScSearchResponse>(8);
    std::thread::Builder::new()
        .name("sc-search".into())
        .spawn(move || {
            let mut api: Option<ScApi> = None;
            while let Ok(request) = requests.recv() {
                let result =
                    match api_slot(&mut api, request.proxy.as_deref(), request.token.as_deref()) {
                        Ok(api) => api.search(&request.query),
                        Err(error) => Err(error),
                    };
                if responses
                    .send(ScSearchResponse {
                        generation: request.generation,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .expect("не удалось запустить sc-search");
    (tx, rx)
}

// ----- Резолв / скачивание в кэш --------------------------------------------

pub struct ScResolveRequest {
    pub key: ResolveKey,
    pub item: ScTrackItem,
    pub proxy: Option<String>,
    pub token: Option<String>,
}

pub struct ScResolveResponse {
    pub key: ResolveKey,
    pub result: Result<ResolvedSource, String>,
}

fn to_resolved_source(item: &ScTrackItem, proxy: Option<&str>, path: PathBuf) -> ResolvedSource {
    ResolvedSource {
        item: YtTrackItem {
            id: item.id.clone(),
            webpage_url: item.webpage_url.clone(),
            title: item.title.clone(),
            artist: item.artist.clone(),
            duration_ms: item.duration_ms,
            thumbnail: item.thumbnail.clone(),
        },
        source: TrackSource::Cached {
            path,
            cover_url: item.thumbnail.clone(),
            proxy: proxy.map(str::to_string),
        },
        duration_ms: item.duration_ms,
        album: "SoundCloud".to_string(),
    }
}

pub fn spawn_resolver(name: &str) -> (Sender<ScResolveRequest>, Receiver<ScResolveResponse>) {
    let (tx, requests) = bounded::<ScResolveRequest>(32);
    let (responses, rx) = bounded::<ScResolveResponse>(32);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let mut api: Option<ScApi> = None;
            while let Ok(request) = requests.recv() {
                let result =
                    match api_slot(&mut api, request.proxy.as_deref(), request.token.as_deref()) {
                        Ok(api) => api.download_audio(&request.item).map(|path| {
                            to_resolved_source(&request.item, request.proxy.as_deref(), path)
                        }),
                        Err(error) => Err(error),
                    };
                if responses
                    .send(ScResolveResponse {
                        key: request.key,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .expect("не удалось запустить sc-resolver");
    (tx, rx)
}

// ----- Бэкенд: профиль, плейлисты, лайки, лента ------------------------------

#[derive(Debug)]
pub enum ScBackendRequest {
    Me {
        token: String,
        proxy: Option<String>,
    },
    Playlists {
        token: String,
        proxy: Option<String>,
    },
    PlaylistTracks {
        id: String,
        token: String,
        proxy: Option<String>,
    },
    Likes {
        token: String,
        proxy: Option<String>,
    },
    Feed {
        token: String,
        proxy: Option<String>,
    },
}

#[derive(Debug)]
pub enum ScBackendResponse {
    Me(Result<ScUser, String>),
    Playlists(Result<Vec<ScPlaylist>, String>),
    PlaylistTracks(Result<Vec<ScTrackItem>, String>),
    Likes(Result<Vec<ScTrackItem>, String>),
    Feed(Result<Vec<ScTrackItem>, String>),
}

pub fn spawn_backend() -> (Sender<ScBackendRequest>, Receiver<ScBackendResponse>) {
    let (tx, requests) = bounded::<ScBackendRequest>(8);
    let (responses, rx) = bounded::<ScBackendResponse>(8);
    std::thread::Builder::new()
        .name("sc-backend".into())
        .spawn(move || {
            let mut api: Option<ScApi> = None;
            while let Ok(request) = requests.recv() {
                use ScBackendRequest::*;
                use ScBackendResponse as Resp;

                let response = match request {
                    Me { token, proxy } => Resp::Me(
                        api_slot(&mut api, proxy.as_deref(), Some(token.as_str()))
                            .and_then(|api| api.me()),
                    ),
                    Playlists { token, proxy } => Resp::Playlists(
                        api_slot(&mut api, proxy.as_deref(), Some(token.as_str()))
                            .and_then(|api| api.playlists()),
                    ),
                    PlaylistTracks { id, token, proxy } => Resp::PlaylistTracks(
                        api_slot(&mut api, proxy.as_deref(), Some(token.as_str()))
                            .and_then(|api| api.playlist_tracks(&id)),
                    ),
                    Likes { token, proxy } => Resp::Likes(
                        api_slot(&mut api, proxy.as_deref(), Some(token.as_str()))
                            .and_then(|api| api.likes()),
                    ),
                    Feed { token, proxy } => Resp::Feed(
                        api_slot(&mut api, proxy.as_deref(), Some(token.as_str()))
                            .and_then(|api| api.feed().map(|(tracks, _)| tracks)),
                    ),
                };
                if responses.send(response).is_err() {
                    break;
                }
            }
        })
        .expect("не удалось запустить sc-backend");
    (tx, rx)
}

// ----- Вход ---------------------------------------------------------------

#[derive(Debug)]
pub enum ScLoginRequest {
    /// Открыть вкладку входа в выбранном браузере и забрать cookie после закрытия.
    Browser {
        browser: super::api::ScBrowser,
        proxy: Option<String>,
    },
    /// Забрать cookie из выбранного браузера, не закрывая его.
    Import {
        browser: super::api::ScBrowser,
        proxy: Option<String>,
    },
    /// Проверить токен, который пользователь вставил вручную.
    Token {
        token: String,
        proxy: Option<String>,
    },
}

#[derive(Debug)]
pub enum ScLoginEvent {
    Status(String),
    Done { token: String, user: ScUser },
    Failed(String),
}

pub fn spawn_login() -> (Sender<ScLoginRequest>, Receiver<ScLoginEvent>) {
    let (tx, requests) = bounded::<ScLoginRequest>(4);
    let (events, rx) = bounded::<ScLoginEvent>(8);
    std::thread::Builder::new()
        .name("sc-login".into())
        .spawn(move || {
            while let Ok(request) = requests.recv() {
                let result = match request {
                    ScLoginRequest::Browser { browser, proxy } => {
                        api::login_with_browser(browser, proxy.as_deref(), |message| {
                            let _ = events.send(ScLoginEvent::Status(message.to_string()));
                        })
                    }
                    ScLoginRequest::Import { browser, proxy } => {
                        api::import_from_browser(browser, proxy.as_deref())
                    }
                    ScLoginRequest::Token { token, proxy } => {
                        api::login_with_token(&token, proxy.as_deref())
                    }
                };
                let event = match result {
                    Ok((token, user)) => ScLoginEvent::Done { token, user },
                    Err(error) => ScLoginEvent::Failed(error),
                };
                if events.send(event).is_err() {
                    break;
                }
            }
        })
        .expect("не удалось запустить sc-login");
    (tx, rx)
}
