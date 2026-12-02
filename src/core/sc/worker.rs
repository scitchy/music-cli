use super::api;
use super::model::ScTrackItem;
use crate::core::queue::ResolveKey;
use crate::core::stream::youtube::ResolvedSource;
use crate::core::types::{TrackSource, YtTrackItem};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::path::PathBuf;

pub struct ScSearchRequest {
    pub generation: u64,
    pub query: String,
    pub proxy: Option<String>,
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
            while let Ok(request) = requests.recv() {
                let result = api::search(request.proxy.as_deref(), &request.query);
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

pub struct ScResolveRequest {
    pub key: ResolveKey,
    pub item: ScTrackItem,
    pub proxy: Option<String>,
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
            while let Ok(request) = requests.recv() {
                let result = api::fetch_audio(request.proxy.as_deref(), &request.item)
                    .map(|path| to_resolved_source(&request.item, request.proxy.as_deref(), path));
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
