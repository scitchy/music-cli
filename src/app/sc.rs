use super::App;
use crate::core::queue::{QueueSource, sc_track_id};
use crate::core::sc::model::ScTrackItem;
use crate::core::sc::worker::{
    ScResolveRequest, ScResolveResponse, ScSearchRequest, ScSearchResponse,
};
use crate::ui::text_input::TextField;

#[derive(Default)]
pub struct ScState {
    pub search: TextField,
    pub results: Vec<ScTrackItem>,
    pub selected: usize,
    pub scroll: usize,
    pub busy: bool,
    pub error: Option<String>,
    pub generation: u64,
}

impl App {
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

    pub fn sc_move_selection(&mut self, delta: isize) {
        if self.sc.results.is_empty() {
            return;
        }
        self.search_focused = false;
        self.hitboxes.invalidate();
        let max = self.sc.results.len() - 1;
        self.sc.selected = (self.sc.selected as isize + delta).clamp(0, max as isize) as usize;
    }

    pub fn play_sc_selection(&mut self) {
        if self.sc.results.is_empty() {
            return;
        }
        let start = self.sc.selected.min(self.sc.results.len() - 1);
        let entries: Vec<_> = self
            .sc
            .results
            .iter()
            .cloned()
            .map(|item| (sc_track_id(&item.id), QueueSource::Sc(item)))
            .collect();
        if let Some(item) = self.sc.results.get(start) {
            self.set_status(format!("Воспроизвожу SoundCloud: {}", item.title));
        }
        self.start_queue(entries, start, false, None, false);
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
    }
}
