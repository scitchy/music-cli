use super::App;
use crate::core::queue::{QueueSource, sc_track_id};
use crate::core::sc::api::ScBrowser;
use crate::core::sc::model::{ScPlaylist, ScTrackItem, ScUser, ScView};
use crate::core::sc::worker::{
    ScBackendRequest, ScBackendResponse, ScLoginEvent, ScResolveRequest, ScResolveResponse,
    ScSearchRequest, ScSearchResponse,
};
use crate::ui::text_input::TextField;

/// Состояние вкладки SoundCloud.
#[derive(Default)]
pub struct ScState {
    // ---- поиск ----
    pub search: TextField,
    pub results: Vec<ScTrackItem>,
    pub selected: usize,
    pub scroll: usize,
    pub busy: bool,
    pub error: Option<String>,
    pub generation: u64,

    // ---- аккаунт ----
    pub user: Option<ScUser>,
    pub login_pending: bool,
    pub login_status: Option<String>,
    pub login_picker: bool,
    pub login_choice: usize,

    // ---- навигация ----
    pub view: ScView,
    pub previous_view: ScView,

    // ---- лента ----
    pub feed_tracks: Vec<ScTrackItem>,
    pub feed_selected: usize,
    pub feed_scroll: usize,

    // ---- плейлисты ----
    pub playlists: Vec<ScPlaylist>,
    pub playlist_selected: usize,
    pub playlist_scroll: usize,

    // ---- треки открытого плейлиста ----
    pub playlist_tracks: Vec<ScTrackItem>,
    pub playlist_tracks_selected: usize,
    pub playlist_tracks_scroll: usize,
    pub open_playlist: Option<String>,

    // ---- лайки ----
    pub likes_tracks: Vec<ScTrackItem>,
    pub likes_selected: usize,
    pub likes_scroll: usize,

    // ---- ожидание бэкенда ----
    pub pending_backend: bool,
}

impl App {
    // =========================== ПОИСК ========================================

    pub(super) fn submit_sc_search(&mut self) {
        let query = self.sc.search.as_str().trim().to_string();
        if query.is_empty() {
            self.sc.results.clear();
            self.sc.selected = 0;
            self.sc.scroll = 0;
            self.sc.error = None;
            self.hitboxes.invalidate();
            return;
        }
        self.sc.generation = self.sc.generation.wrapping_add(1);
        self.sc.busy = true;
        self.sc.error = None;
        self.sc.selected = 0;
        self.sc.scroll = 0;
        self.sc.view = ScView::Search;
        self.sc.previous_view = ScView::Search;
        let proxy = self.config.soundcloud_proxy();
        if proxy.is_none() {
            self.set_status(
                "SoundCloud: прокси не задан — открой настройки (O) и укажи HTTP/SOCKS5-прокси",
            );
        }
        if self
            .sc_search_tx
            .try_send(ScSearchRequest {
                generation: self.sc.generation,
                query: query.clone(),
                proxy,
                token: self.config.sc_token.clone(),
            })
            .is_err()
        {
            self.sc.busy = false;
            self.sc.error = Some("Поиск SoundCloud занят. Попробуй ещё раз".into());
        } else {
            self.set_status(format!("Ищу в SoundCloud: {query}"));
        }
        self.hitboxes.invalidate();
    }

    pub(super) fn handle_sc_search(&mut self, response: ScSearchResponse) {
        if response.generation != self.sc.generation {
            return;
        }
        self.sc.busy = false;
        match response.result {
            Ok(results) => {
                let count = results.len();
                self.sc.results = results;
                self.sc.selected = 0;
                self.sc.scroll = 0;
                self.sc.error = None;
                self.set_status(format!("SoundCloud: найдено треков — {count}"));
            }
            Err(message) => {
                self.sc.error = Some(message.clone());
                self.set_status(message);
            }
        }
        self.hitboxes.invalidate();
    }

    // =========================== НАВИГАЦИЯ ====================================

    pub fn sc_move_selection(&mut self, delta: isize) {
        let count = match self.sc.view {
            ScView::Search => self.sc.results.len(),
            ScView::Feed => self.sc.feed_tracks.len(),
            ScView::Playlists => self.sc.playlists.len(),
            ScView::PlaylistTracks => self.sc.playlist_tracks.len(),
            ScView::Likes => self.sc.likes_tracks.len(),
        };
        if count == 0 {
            return;
        }
        self.search_focused = false;
        self.hitboxes.invalidate();
        let max = count - 1;
        match self.sc.view {
            ScView::Search => {
                self.sc.selected =
                    (self.sc.selected as isize + delta).clamp(0, max as isize) as usize;
            }
            ScView::Feed => {
                self.sc.feed_selected =
                    (self.sc.feed_selected as isize + delta).clamp(0, max as isize) as usize;
            }
            ScView::Playlists => {
                self.sc.playlist_selected =
                    (self.sc.playlist_selected as isize + delta).clamp(0, max as isize) as usize;
            }
            ScView::PlaylistTracks => {
                self.sc.playlist_tracks_selected =
                    (self.sc.playlist_tracks_selected as isize + delta).clamp(0, max as isize)
                        as usize;
            }
            ScView::Likes => {
                self.sc.likes_selected =
                    (self.sc.likes_selected as isize + delta).clamp(0, max as isize) as usize;
            }
        }
    }

    /// Запустить текущий выбранный трек на текущей вьюхе.
    pub fn play_sc_current_view(&mut self) {
        let (tracks, selected) = match self.sc.view {
            ScView::Search => (&self.sc.results, self.sc.selected),
            ScView::Feed => (&self.sc.feed_tracks, self.sc.feed_selected),
            ScView::PlaylistTracks => (&self.sc.playlist_tracks, self.sc.playlist_tracks_selected),
            ScView::Likes => (&self.sc.likes_tracks, self.sc.likes_selected),
            ScView::Playlists => return, // плейлист не трек — Enter открывает его
        };
        if tracks.is_empty() {
            return;
        }
        let start = selected.min(tracks.len() - 1);
        let entries: Vec<_> = tracks
            .iter()
            .cloned()
            .map(|item| (sc_track_id(&item.id), QueueSource::Sc(item)))
            .collect();
        if let Some(item) = tracks.get(start) {
            self.set_status(format!("SoundCloud: {}", item.title));
        }
        self.start_queue(entries, start, false, None, false);
    }

    /// Трек, выбранный в текущей вьюхе SoundCloud.
    pub fn sc_current_item(&self) -> Option<&ScTrackItem> {
        match self.sc.view {
            ScView::Search => self.sc.results.get(self.sc.selected),
            ScView::Feed => self.sc.feed_tracks.get(self.sc.feed_selected),
            ScView::PlaylistTracks => self
                .sc
                .playlist_tracks
                .get(self.sc.playlist_tracks_selected),
            ScView::Likes => self.sc.likes_tracks.get(self.sc.likes_selected),
            ScView::Playlists => None,
        }
    }

    /// Переключить вьюху, запросив данные, если их ещё нет.
    pub fn sc_switch_view(&mut self, target: ScView) {
        if target == self.sc.view {
            return;
        }
        self.sc.previous_view = self.sc.view;
        self.sc.view = target;
        self.sc.error = None;
        self.search_focused = false;
        self.load_sc_view(target);
        self.hitboxes.invalidate();
    }

    /// Вернуться к предыдущей вьюхе (Backspace).
    pub fn sc_back(&mut self) {
        let prev = self.sc.previous_view;
        self.sc.view = prev;
        self.sc.previous_view = ScView::Search;
        self.search_focused = false;
        self.sc.error = None;
        self.load_sc_view(prev);
        self.hitboxes.invalidate();
    }

    /// Догрузить данные для вьюхи, если они ещё не загружены.
    fn load_sc_view(&mut self, view: ScView) {
        let Some(token) = self.config.sc_token.clone() else {
            if matches!(view, ScView::Feed | ScView::Playlists | ScView::Likes) {
                self.set_status("Для этого раздела SoundCloud нужен вход. Нажми L");
            }
            return;
        };
        if self.sc.pending_backend {
            return;
        }
        let proxy = self.config.soundcloud_proxy();
        let request = match view {
            ScView::Search => return,
            ScView::Feed if self.sc.feed_tracks.is_empty() => {
                ScBackendRequest::Feed { token, proxy }
            }
            ScView::Playlists if self.sc.playlists.is_empty() => {
                ScBackendRequest::Playlists { token, proxy }
            }
            ScView::Likes if self.sc.likes_tracks.is_empty() => {
                ScBackendRequest::Likes { token, proxy }
            }
            ScView::PlaylistTracks => return,
            _ => return,
        };
        self.sc.pending_backend = true;
        let what = match view {
            ScView::Feed => "ленту",
            ScView::Playlists => "плейлисты",
            ScView::Likes => "лайки",
            _ => "данные",
        };
        if self.sc_backend_tx.try_send(request).is_ok() {
            self.set_status(format!("SoundCloud: загружаю {what}…"));
        } else {
            self.sc.pending_backend = false;
            self.set_status("SoundCloud занят — попробуй ещё раз");
        }
    }

    /// Открыть плейлист по индексу в списке.
    pub fn sc_open_playlist(&mut self, index: usize) {
        let Some(playlist) = self.sc.playlists.get(index).cloned() else {
            return;
        };
        let Some(token) = self.config.sc_token.clone() else {
            self.set_status("Для плейлистов SoundCloud нужен вход. Нажми L");
            return;
        };
        if self.sc.pending_backend {
            return;
        }
        self.sc.pending_backend = true;
        let request = ScBackendRequest::PlaylistTracks {
            id: playlist.id.clone(),
            token,
            proxy: self.config.soundcloud_proxy(),
        };
        if self.sc_backend_tx.try_send(request).is_ok() {
            self.sc.previous_view = self.sc.view;
            self.sc.view = ScView::PlaylistTracks;
            self.sc.playlist_tracks.clear();
            self.sc.playlist_tracks_selected = 0;
            self.sc.playlist_tracks_scroll = 0;
            self.sc.error = None;
            self.sc.open_playlist = Some(playlist.title.clone());
            self.set_status(format!("Загружаю плейлист: {}…", playlist.title));
        } else {
            self.sc.pending_backend = false;
            self.set_status("SoundCloud занят — попробуй ещё раз");
        }
        self.hitboxes.invalidate();
    }

    // =========================== ВХОД =========================================

    /// Догрузить профиль по сохранённому токену (имя и счётчики для настроек).
    pub fn sc_refresh_profile(&mut self) {
        let Some(token) = self.config.sc_token.clone() else {
            return;
        };
        if self.sc.user.is_some() || self.sc.pending_backend {
            return;
        }
        let request = ScBackendRequest::Me {
            token,
            proxy: self.config.soundcloud_proxy(),
        };
        if self.sc_backend_tx.try_send(request).is_ok() {
            self.sc.pending_backend = true;
        }
    }

    pub fn sc_browser(&self) -> ScBrowser {
        ScBrowser::from_key(self.config.sc_browser.as_deref().unwrap_or("opera"))
    }

    pub fn sc_browser_label(&self) -> &'static str {
        self.sc_browser().label()
    }

    pub fn sc_cycle_browser(&mut self, delta: isize) {
        let browser = if delta >= 0 {
            self.sc_browser().next()
        } else {
            self.sc_browser().prev()
        };
        self.config.sc_browser = Some(browser.key().to_string());
        self.persist_config();
        self.set_status(format!("Браузер SoundCloud: {}", browser.label()));
        self.hitboxes.invalidate();
    }

    /// Меню входа: импорт cookies, вход через браузер или ручной токен.
    pub fn sc_open_login(&mut self) {
        self.sc.login_picker = true;
        self.sc.login_choice = self.sc.login_choice.min(2);
        self.hitboxes.invalidate();
    }

    pub fn sc_close_login(&mut self) {
        self.sc.login_picker = false;
        self.hitboxes.invalidate();
    }

    pub fn sc_move_login_choice(&mut self, delta: isize) {
        self.sc.login_choice = (self.sc.login_choice as isize + delta).clamp(0, 2) as usize;
        self.hitboxes.invalidate();
    }

    pub fn sc_activate_login(&mut self) {
        let choice = self.sc.login_choice;
        self.sc_close_login();
        match choice {
            0 => self.sc_import_cookies(),
            1 => self.sc_start_login(),
            _ => self.sc_open_token_login(),
        }
    }

    /// Забрать `oauth_token` из cookie-базы выбранного браузера.
    pub fn sc_import_cookies(&mut self) {
        if self.sc.login_pending {
            self.set_status("SoundCloud: вход уже идёт");
            return;
        }
        self.sc.error = None;
        let browser = self.sc_browser();
        let proxy = self.config.soundcloud_proxy();
        if proxy.is_none() {
            self.set_status("SoundCloud: для входа тоже нужен прокси — O → SoundCloud → Прокси");
        }
        if self
            .sc_login_tx
            .try_send(crate::core::sc::worker::ScLoginRequest::Import { browser, proxy })
            .is_ok()
        {
            self.sc.login_pending = true;
            self.sc.login_status = Some(format!("Забираю cookies из {}…", browser.label()));
            self.set_status(format!(
                "SoundCloud: импорт cookies из {} — войди в аккаунт в браузере",
                browser.label()
            ));
        } else {
            self.set_status("SoundCloud: вход уже запрошен");
        }
        self.hitboxes.invalidate();
    }

    pub fn sc_start_login(&mut self) {
        if self.sc.login_pending {
            self.set_status("SoundCloud: вход уже идёт");
            return;
        }
        self.sc.error = None;
        let browser = self.sc_browser();
        let proxy = self.config.soundcloud_proxy();
        if proxy.is_none() {
            self.set_status("SoundCloud: для входа тоже нужен прокси — O → SoundCloud → Прокси");
        }
        if self
            .sc_login_tx
            .try_send(crate::core::sc::worker::ScLoginRequest::Browser { browser, proxy })
            .is_ok()
        {
            self.sc.login_pending = true;
            self.sc.login_status = Some(format!("Открываю вкладку входа в {}…", browser.label()));
            self.set_status(format!(
                "SoundCloud: открою вкладку входа в {} — после входа закрой браузер",
                browser.label()
            ));
        } else {
            self.set_status("SoundCloud: вход уже запрошен");
        }
        self.hitboxes.invalidate();
    }

    /// Открыть окно ручного ввода `oauth_token`.
    pub fn sc_open_token_login(&mut self) {
        if self.sc.login_pending {
            self.set_status("SoundCloud: вход уже идёт");
            return;
        }
        self.open_sc_token_picker();
    }

    pub fn sc_logout(&mut self) {
        self.config.sc_token = None;
        self.config.sc_username = None;
        self.persist_config();
        self.sc.user = None;
        self.sc.login_pending = false;
        self.sc.login_status = None;
        self.sc.feed_tracks.clear();
        self.sc.playlists.clear();
        self.sc.playlist_tracks.clear();
        self.sc.likes_tracks.clear();
        self.sc.open_playlist = None;
        self.sc.view = ScView::Search;
        self.sc.previous_view = ScView::Search;
        self.set_status("SoundCloud: выход выполнен");
        self.hitboxes.invalidate();
    }

    pub(super) fn handle_sc_login(&mut self, event: ScLoginEvent) {
        match event {
            ScLoginEvent::Status(message) => {
                self.sc.login_status = Some(message.clone());
                self.set_status(message);
            }
            ScLoginEvent::Done { token, user } => {
                let username = user.username.clone();
                self.config.sc_token = Some(token);
                self.config.sc_username = Some(username.clone());
                self.persist_config();
                self.sc.login_pending = false;
                self.sc.login_status = None;
                self.sc.user = Some(user);
                self.sc.error = None;
                // Данные предыдущего аккаунта больше не актуальны.
                self.sc.feed_tracks.clear();
                self.sc.playlists.clear();
                self.sc.playlist_tracks.clear();
                self.sc.likes_tracks.clear();
                self.sc.open_playlist = None;
                self.set_status(format!("Вход в SoundCloud выполнен: {username}"));
                self.load_sc_view(self.sc.view);
            }
            ScLoginEvent::Failed(message) => {
                self.sc.login_pending = false;
                self.sc.login_status = None;
                self.sc.error = Some(message.clone());
                self.set_status(message);
            }
        }
        self.hitboxes.invalidate();
    }

    // =========================== БЭКЕНД ======================================

    pub(super) fn handle_sc_backend(&mut self, response: ScBackendResponse) {
        self.sc.pending_backend = false;
        match response {
            ScBackendResponse::Me(result) => match result {
                Ok(user) => {
                    self.sc.user = Some(user);
                    self.sc.error = None;
                    // Профиль пришёл — можно догрузить текущую вьюху.
                    self.load_sc_view(self.sc.view);
                }
                Err(error) => {
                    self.sc.user = None;
                    self.sc.error = Some(error.clone());
                }
            },
            ScBackendResponse::Playlists(result) => match result {
                Ok(list) => {
                    self.sc.playlists = list;
                    self.sc.playlist_selected = 0;
                    self.sc.playlist_scroll = 0;
                    self.sc.error = None;
                    self.set_status(format!(
                        "SoundCloud: плейлистов — {}",
                        self.sc.playlists.len()
                    ));
                }
                Err(error) => {
                    self.sc.error = Some(error.clone());
                    self.set_status(error);
                }
            },
            ScBackendResponse::PlaylistTracks(result) => match result {
                Ok(tracks) => {
                    self.sc.playlist_tracks = tracks;
                    self.sc.playlist_tracks_selected = 0;
                    self.sc.playlist_tracks_scroll = 0;
                    self.sc.error = None;
                    self.set_status(format!(
                        "SoundCloud: в плейлисте {} треков",
                        self.sc.playlist_tracks.len()
                    ));
                }
                Err(error) => {
                    self.sc.error = Some(error.clone());
                    self.set_status(error);
                }
            },
            ScBackendResponse::Likes(result) => match result {
                Ok(tracks) => {
                    self.sc.likes_tracks = tracks;
                    self.sc.likes_selected = 0;
                    self.sc.likes_scroll = 0;
                    self.sc.error = None;
                    self.set_status(format!(
                        "SoundCloud: лайков — {}",
                        self.sc.likes_tracks.len()
                    ));
                }
                Err(error) => {
                    self.sc.error = Some(error.clone());
                    self.set_status(error);
                }
            },
            ScBackendResponse::Feed(result) => match result {
                Ok(tracks) => {
                    self.sc.feed_tracks = tracks;
                    self.sc.feed_selected = 0;
                    self.sc.feed_scroll = 0;
                    self.sc.error = None;
                    self.set_status(format!(
                        "SoundCloud: лента — {} треков",
                        self.sc.feed_tracks.len()
                    ));
                }
                Err(error) => {
                    self.sc.error = Some(error.clone());
                    self.set_status(error);
                }
            },
        }
        self.hitboxes.invalidate();
    }

    pub(super) fn handle_sc_resolve(&mut self, response: ScResolveResponse) {
        self.accept_resolved(response.key, response.result);
    }
}

/// Запрос на докачку следующего трека SoundCloud.
pub(super) fn resolve_request(
    app: &App,
    key: crate::core::queue::ResolveKey,
    item: ScTrackItem,
) -> ScResolveRequest {
    ScResolveRequest {
        key,
        item,
        proxy: app.config.soundcloud_proxy(),
        token: app.config.sc_token.clone(),
    }
}
