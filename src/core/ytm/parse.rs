use super::model::*;
use serde_json::Value;

pub fn page(endpoint: &str, root: &Value) -> Result<YtmPage, YtmShelfStatus> {
    let code = root.pointer("/error/code").and_then(Value::as_u64);
    let status = root
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str);
    if matches!(code, Some(401 | 403 | 404 | 451))
        || matches!(status, Some("LOGIN_REQUIRED" | "UNPLAYABLE" | "ERROR"))
        || root
            .pointer("/alerts/0/alertRenderer/type")
            .and_then(Value::as_str)
            == Some("ERROR")
    {
        return Err(YtmShelfStatus::AccessDenied);
    }
    if let Some(code) = code {
        return Err(YtmShelfStatus::Failed(format!(
            "Каталог YouTube Music: ошибка {code}"
        )));
    }
    let mut output = YtmPage::default();
    let mut recognized = false;
    for key in [
        "contents",
        "header",
        "continuationContents",
        "onResponseReceivedActions",
        "onResponseReceivedEndpoints",
    ] {
        if let Some(node) = root.get(key) {
            walk(node, &mut output, &mut recognized);
        }
    }
    if output.title.is_empty() {
        output.title = match endpoint {
            "search" => "Результаты поиска",
            "next" => "Моя волна",
            _ => "",
        }
        .into();
    }
    if !output.shelves.is_empty() || !output.moods.is_empty() {
        Ok(output)
    } else if recognized && output.skipped_cards == 0 {
        Err(YtmShelfStatus::Empty)
    } else {
        Err(YtmShelfStatus::ChangedSchema)
    }
}

fn walk(node: &Value, page: &mut YtmPage, recognized: &mut bool) {
    if let Some(array) = node.as_array() {
        for child in array {
            walk(child, page, recognized);
        }
        return;
    }
    let Some(fields) = node.as_object() else {
        return;
    };
    for (name, value) in fields {
        match name.as_str() {
            "musicShelfRenderer"
            | "musicPlaylistShelfRenderer"
            | "musicCarouselShelfRenderer"
            | "musicShelfContinuation"
            | "musicPlaylistShelfContinuation"
            | "playlistPanelRenderer"
            | "playlistPanelContinuation"
            | "appendContinuationItemsAction"
            | "reloadContinuationItemsCommand"
            | "gridRenderer"
            | "gridContinuation" => {
                let title = text(&value["title"])
                    .or_else(|| {
                        text(value.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title")?)
                    })
                    .or_else(|| text(&value["headline"]))
                    .unwrap_or_else(|| {
                        if name.starts_with("playlistPanel")
                            || name.starts_with("musicPlaylist")
                            || name == "musicShelfRenderer"
                        {
                            "Треки".into()
                        } else {
                            page.title.clone()
                        }
                    });
                let entries = value
                    .get("contents")
                    .or_else(|| value.get("continuationItems"))
                    .or_else(|| value.get("items"));
                let mut items = Vec::new();
                let mut token = continuation(value);
                if let Some(entries) = entries.and_then(Value::as_array) {
                    *recognized = true;
                    for entry in entries {
                        if let Some(item) = card(entry) {
                            items.push(item);
                        } else if let Some(next) = continuation_item(entry) {
                            token = Some(next);
                        } else if name != "gridRenderer" || !is_grid_placeholder(entry) {
                            page.skipped_cards += 1;
                        }
                    }
                }
                if !items.is_empty() || token.is_some() {
                    page.shelves.push(YtmShelf {
                        title,
                        items,
                        continuation: token,
                    });
                }
            }
            "musicCardShelfRenderer" => {
                *recognized = true;
                let mut items = Vec::new();
                let mut token = continuation(value);
                if let Some(item) = card_renderer(name, value) {
                    items.push(item);
                } else if text(&value["title"]).is_some() {
                    page.skipped_cards += 1;
                }
                if let Some(contents) = value["contents"].as_array() {
                    for entry in contents {
                        if let Some(item) = card(entry) {
                            items.push(item);
                        } else if let Some(next) = continuation_item(entry) {
                            token = Some(next);
                        } else if entry.get("messageRenderer").is_none()
                            && entry.get("musicMessageRenderer").is_none()
                        {
                            page.skipped_cards += 1;
                        }
                    }
                }
                if !items.is_empty() || token.is_some() {
                    page.shelves.push(YtmShelf {
                        title: value
                            .pointer("/header/musicCardShelfHeaderBasicRenderer/title")
                            .and_then(text)
                            .unwrap_or_else(|| "Лучший результат".into()),
                        items,
                        continuation: token,
                    });
                }
            }
            "chipCloudRenderer" => {
                if let Some(chips) = value["chips"].as_array() {
                    page.moods.extend(chips.iter().filter_map(|chip| {
                        let chip = chip.get("chipCloudChipRenderer")?;
                        Some(MoodChip {
                            label: text(&chip["text"])?,
                            target: browse(&chip["navigationEndpoint"])?,
                        })
                    }));
                }
            }
            "musicDetailHeaderRenderer"
            | "musicResponsiveHeaderRenderer"
            | "musicEditablePlaylistDetailHeaderRenderer"
            | "musicImmersiveHeaderRenderer"
            | "musicHeaderRenderer"
            | "musicVisualHeaderRenderer" => {
                if let Some(title) = text(&value["title"]) {
                    page.title = title;
                }
            }
            "sectionListRenderer" | "sectionListContinuation" => {
                if let Some(header) = value.get("header") {
                    walk(header, page, recognized);
                }
                if let Some(sections) = value["contents"].as_array() {
                    if sections.is_empty() {
                        *recognized = true;
                    }
                    let mut rows = Vec::new();
                    for section in sections {
                        if let Some(contents) = section
                            .pointer("/itemSectionRenderer/contents")
                            .and_then(Value::as_array)
                        {
                            *recognized = true;
                            for entry in contents {
                                if entry.get("musicCardShelfRenderer").is_some()
                                    || entry.get("musicShelfRenderer").is_some()
                                {
                                    walk(entry, page, recognized);
                                } else if let Some(item) = card(entry) {
                                    rows.push(item);
                                } else if entry.get("messageRenderer").is_none() {
                                    page.skipped_cards += 1;
                                }
                            }
                        } else {
                            walk(section, page, recognized);
                        }
                    }
                    if !rows.is_empty() {
                        page.shelves.push(YtmShelf {
                            title: "Результаты".into(),
                            items: rows,
                            continuation: continuation(value),
                        });
                    }
                }
            }
            "musicShelfHeaderRenderer"
            | "musicSideAlignedItemRenderer"
            | "singleColumnBrowseResultsRenderer"
            | "tabbedSearchResultsRenderer"
            | "tabRenderer"
            | "singleColumnMusicWatchNextResultsRenderer"
            | "tabbedRenderer"
            | "watchNextTabbedResultsRenderer"
            | "musicQueueRenderer"
            | "musicPageHeaderRenderer"
            | "musicHeaderChipCloudRenderer"
            | "twoColumnBrowseResultsRenderer"
            | "musicSideAlignedItemHeaderRenderer"
            | "tabs"
            | "tabbed"
            | "results"
            | "content"
            | "contents"
            | "header"
            | "secondaryContents"
            | "chipCloud" => walk(value, page, recognized),
            "messageRenderer" | "musicMessageRenderer" | "musicEmptyStateRenderer" => {
                *recognized = true
            }
            _ => {}
        }
    }
}

fn continuation(renderer: &Value) -> Option<Continuation> {
    let values = renderer["continuations"].as_array()?;
    values.iter().find_map(|value| {
        value
            .pointer("/nextContinuationData/continuation")
            .or_else(|| value.pointer("/nextRadioContinuationData/continuation"))
            .and_then(Value::as_str)
            .map(|token| Continuation(token.into()))
    })
}

fn continuation_item(entry: &Value) -> Option<Continuation> {
    entry
        .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
        .and_then(Value::as_str)
        .map(|token| Continuation(token.into()))
}

fn is_grid_placeholder(entry: &Value) -> bool {
    entry.get("musicCreatePlaylistButtonRenderer").is_some()
        || entry.get("musicItemRendererDisplayPolicy").is_some()
        || [
            "/musicTwoRowItemRenderer/navigationEndpoint/createPlaylistEndpoint",
            "/musicTwoRowItemRenderer/onTap/openPopupAction",
            "/musicTwoRowItemRenderer/onTap/createPlaylistEndpoint",
            "/musicTwoRowItemRenderer/navigationEndpoint/openPopupAction",
        ]
        .iter()
        .any(|path| entry.pointer(path).is_some())
}

fn card(value: &Value) -> Option<YtmItem> {
    if let Some(wrapped) = value.pointer("/playlistPanelVideoWrapperRenderer/primaryRenderer") {
        return card(wrapped);
    }
    value
        .as_object()?
        .iter()
        .find_map(|(name, renderer)| card_renderer(name, renderer))
}

fn card_renderer(name: &str, r: &Value) -> Option<YtmItem> {
    let title_column = r.pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text");
    let subtitle_column =
        r.pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text");
    let (title, subtitle) = match name {
        "musicResponsiveListItemRenderer" => (title_column?, subtitle_column),
        "musicTwoRowItemRenderer"
        | "musicCardShelfRenderer"
        | "musicNavigationButtonRenderer"
        | "musicMultiRowListItemRenderer" => (
            r.get("title").or_else(|| r.get("buttonText"))?,
            r.get("subtitle").or_else(|| r.get("description")),
        ),
        "playlistPanelVideoRenderer" => (
            &r["title"],
            r.get("shortBylineText").or_else(|| r.get("longBylineText")),
        ),
        _ => return None,
    };
    let endpoints = [
        r.get("navigationEndpoint"),
        title.pointer("/runs/0/navigationEndpoint"),
        r.get("onTap"),
        r.get("clickCommand"),
    ];
    let title = text(title)?;
    let subtitle_text = subtitle.and_then(text).unwrap_or_default();
    let thumbnail = [
        "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnail/thumbnails",
    ]
    .iter()
    .find_map(|path| r.pointer(path)?.as_array()?.last()?.get("url")?.as_str())
    .map(str::to_owned);
    let top_result = name == "musicCardShelfRenderer";
    let target = endpoints
        .iter()
        .flatten()
        .find_map(|endpoint| browse(endpoint))
        .or_else(|| {
            if !top_result {
                return None;
            }
            browse(r).or_else(|| {
                let kind = subtitle_text.split('•').next().unwrap_or_default().trim();
                if matches!(
                    kind,
                    "Album" | "Single" | "EP" | "Playlist" | "Альбом" | "Сингл" | "Плейлист"
                ) {
                    top_result_playlist(r, &endpoints)
                } else {
                    None
                }
            })
        });
    if let Some(target) = target {
        let editable = matches!(&target, BrowseTarget::Playlist(id)
            if r.pointer("/menu/menuRenderer/items").and_then(Value::as_array).is_some_and(|items|
                items.iter().any(|item| item.pointer("/menuNavigationItemRenderer/navigationEndpoint/playlistEditorEndpoint/playlistId")
                    .and_then(Value::as_str) == Some(id))));
        return Some(YtmItem::Collection {
            title,
            subtitle: subtitle_text,
            thumbnail,
            target,
            editable,
        });
    }

    let video = [
        r.pointer("/playlistItemData/videoId"),
        r.get("videoId"),
        r.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"),
        r.pointer("/thumbnailOverlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"),
    ]
    .into_iter()
    .flatten()
    .chain(endpoints.into_iter().flatten().filter_map(|endpoint| endpoint.pointer("/watchEndpoint/videoId")))
    .chain(top_result_buttons(r).filter_map(|command| command.pointer("/watchEndpoint/videoId")))
    .filter_map(Value::as_str)
    .find(|id| valid_video_id(id))?;
    let duration = text(&r["lengthText"])
        .and_then(|s| duration_ms(&s))
        .or_else(|| {
            text(r.pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text")?)
                .and_then(|s| duration_ms(&s))
        })
        .or_else(|| subtitle_text.rsplit('•').find_map(duration_ms));
    let artist = subtitle_text
        .split('•')
        .map(str::trim)
        .find(|value| {
            !value.is_empty()
                && !matches!(*value, "Song" | "Video" | "Песня" | "Видео")
                && duration_ms(value).is_none()
        })
        .unwrap_or("YouTube Music");
    let radio = r
        .pointer("/menu/menuRenderer/items")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find_map(|item| {
                let item = &item["menuNavigationItemRenderer"];
                if item.pointer("/icon/iconType").and_then(Value::as_str) != Some("MIX") {
                    return None;
                }
                watch(&item["navigationEndpoint"], video)
            })
        });
    let mut result = track(video, title, artist.into(), duration, thumbnail, radio);
    let set_id = r
        .pointer("/playlistItemData/playlistSetVideoId")
        .or_else(|| r.pointer("/playlistItemData/setVideoId"))
        .or_else(|| r.get("playlistSetVideoId"))
        .or_else(|| r.get("setVideoId"))
        .or_else(|| {
            r.pointer("/menu/menuRenderer/items")?
                .as_array()?
                .iter()
                .find_map(|action| {
                    let actions = action
                        .pointer(
                            "/menuServiceItemRenderer/serviceEndpoint/playlistEditEndpoint/actions",
                        )?
                        .as_array()?;
                    actions
                        .iter()
                        .find(|action| {
                            action["action"] == "ACTION_REMOVE_VIDEO"
                                && action["removedVideoId"] == video
                        })?
                        .get("setVideoId")
                })
        })
        .and_then(Value::as_str);
    if let (YtmItem::Track { occurrence, .. }, Some(id)) = (&mut result, set_id) {
        *occurrence = Some(Occurrence::Music(id.into()));
    }
    Some(result)
}

fn top_result_buttons(renderer: &Value) -> impl Iterator<Item = &Value> {
    renderer["buttons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|button| {
            let button = button.get("buttonRenderer")?;
            button
                .get("command")
                .or_else(|| button.get("navigationEndpoint"))
        })
}

fn top_result_playlist(renderer: &Value, endpoints: &[Option<&Value>]) -> Option<BrowseTarget> {
    let menu = renderer
        .pointer("/menu/menuRenderer/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.pointer("/menuNavigationItemRenderer/navigationEndpoint"));
    endpoints
        .iter()
        .flatten()
        .copied()
        .chain(top_result_buttons(renderer))
        .chain(menu)
        .find_map(|endpoint| {
            browse(endpoint).or_else(|| {
                let id = endpoint.pointer("/watchEndpoint/playlistId")?.as_str()?;
                (valid_id(id) && !id.starts_with("RD")).then(|| BrowseTarget::Playlist(id.into()))
            })
        })
}

fn browse(endpoint: &Value) -> Option<BrowseTarget> {
    if let Some(id) = endpoint
        .pointer("/watchPlaylistEndpoint/playlistId")
        .or_else(|| endpoint.get("playlistId"))
        .and_then(Value::as_str)
        .filter(|id| valid_id(id))
    {
        return Some(BrowseTarget::Playlist(id.into()));
    }
    let endpoint = endpoint.get("browseEndpoint").unwrap_or(endpoint);
    let id = endpoint["browseId"].as_str().filter(|id| valid_id(id))?;
    if let Some(list) = id.strip_prefix("VL").filter(|list| valid_id(list)) {
        return Some(BrowseTarget::Playlist(list.into()));
    }
    Some(BrowseTarget::Browse {
        id: id.into(),
        params: endpoint["params"].as_str().map(str::to_owned),
    })
}

fn watch(endpoint: &Value, fallback: &str) -> Option<BrowseTarget> {
    let endpoint = endpoint
        .get("watchEndpoint")
        .or_else(|| endpoint.get("watchPlaylistEndpoint"))?;
    Some(BrowseTarget::Watch {
        video_id: endpoint["videoId"]
            .as_str()
            .filter(|id| valid_video_id(id))
            .unwrap_or(fallback)
            .into(),
        playlist_id: endpoint["playlistId"]
            .as_str()
            .filter(|id| valid_id(id))
            .map(str::to_owned),
        params: endpoint["params"].as_str().map(str::to_owned),
    })
}

fn text(value: &Value) -> Option<String> {
    let text = if let Some(text) = value.as_str().or_else(|| value["simpleText"].as_str()) {
        text.to_owned()
    } else {
        value["runs"]
            .as_array()?
            .iter()
            .filter_map(|run| run["text"].as_str())
            .collect()
    };
    (!text.trim().is_empty()).then_some(text)
}

fn duration_ms(text: &str) -> Option<u64> {
    let parts: Vec<_> = text.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let seconds = parts.iter().try_fold(0_u64, |total, part| {
        total.checked_mul(60)?.checked_add(part.parse().ok()?)
    })?;
    seconds.checked_mul(1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SEARCH: &str = include_str!("../../../tests/fixtures/ytm/search.json");
    const ALBUM: &str = include_str!("../../../tests/fixtures/ytm/album.json");
    const PLAYLIST: &str = include_str!("../../../tests/fixtures/ytm/playlist.json");
    const EXPLORE: &str = include_str!("../../../tests/fixtures/ytm/explore.json");
    const CHARTS: &str = include_str!("../../../tests/fixtures/ytm/charts.json");
    const NEXT: &str = include_str!("../../../tests/fixtures/ytm/next.json");

    fn parse(endpoint: &str, data: &str) -> YtmPage {
        page(endpoint, &serde_json::from_str(data).unwrap()).unwrap()
    }

    #[test]
    fn search_keeps_valid_cards_and_skips_unknown_renderers() {
        let search = parse("search", SEARCH);
        assert_eq!(search.title, "Результаты поиска");
        assert_eq!(search.skipped_cards, 1);
        assert_eq!(search.shelves[0].title, "Songs");
        assert_eq!(
            search.shelves[0].continuation,
            Some(Continuation("anon_search_token".into()))
        );
        let YtmItem::Track {
            video_id,
            item,
            radio,
            ..
        } = &search.shelves[0].items[0]
        else {
            panic!("track expected")
        };
        assert_eq!(video_id, "SampleID001");
        assert_eq!(item.artist, "Artist A");
        assert_eq!(item.duration_ms, Some(207_000));
        assert!(
            matches!(radio, Some(BrowseTarget::Watch { playlist_id: Some(id), .. }) if id == "RDAMVMSampleID001")
        );
        assert!(
            matches!(&search.shelves[1].items[0], YtmItem::Collection { target: BrowseTarget::Browse { id, .. }, .. } if id == "MPREanon")
        );
    }

    #[test]
    fn top_track_uses_play_button_and_keeps_nested_playlist() {
        let search = parse(
            "search",
            include_str!("../../../tests/fixtures/ytm/search_top_result.json"),
        );
        let top = &search.shelves[0];
        assert_eq!(search.skipped_cards, 0);
        assert_eq!(top.title, "Top result");
        assert_eq!(top.items[0].title(), "Night Drive");
        assert_eq!(
            top.items[0].thumbnail_url(),
            Some("https://example.test/cover")
        );
        assert!(matches!(
            &top.items[0],
            YtmItem::Track { video_id, item, .. } if video_id == "SampleID001"
                && item.artist == "Artist A" && item.duration_ms == Some(207_000)
        ));
        assert!(matches!(
            &top.items[1],
            YtmItem::Collection { target: BrowseTarget::Playlist(id), .. } if id == "PLnight"
        ));
        assert_eq!(search.shelves[1].items[0].title(), "Night Album");
    }

    #[test]
    fn top_album_prefers_title_browse_id_and_can_fall_back_to_playlist_id() {
        let mut album = json!({
            "title": { "runs": [{
                "text": "Night Album",
                "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREnight", "params": "album" } }
            }] },
            "subtitle": { "simpleText": "Album • Artist A" },
            "onTap": { "watchEndpoint": { "videoId": "SampleID001", "playlistId": "OLAK5uy_night" } },
            "thumbnail": { "thumbnails": [{ "url": "https://example.test/album" }] }
        });
        for target in [
            BrowseTarget::Browse {
                id: "MPREnight".into(),
                params: Some("album".into()),
            },
            BrowseTarget::Playlist("OLAK5uy_night".into()),
        ] {
            let result = page(
                "search",
                &json!({"contents": {"sectionListRenderer": {"contents": [
                    {"musicCardShelfRenderer": album}
                ]}}}),
            )
            .unwrap();
            let top = &result.shelves[0];
            assert_eq!(top.title, "Лучший результат");
            assert_eq!(top.items[0].title(), "Night Album");
            assert_eq!(
                top.items[0].thumbnail_url(),
                Some("https://example.test/album")
            );
            assert!(
                matches!(&top.items[0], YtmItem::Collection { target: actual, .. } if actual == &target)
            );
            album["title"]["runs"][0]
                .as_object_mut()
                .unwrap()
                .remove("navigationEndpoint");
        }
    }

    #[test]
    fn collections_explore_and_charts_preserve_navigation_and_occurrences() {
        let album = parse("browse", ALBUM);
        assert_eq!(album.title, "Album A");
        assert!(
            matches!(&album.shelves[0].items[0], YtmItem::Track { item, .. } if item.duration_ms == Some(123_000))
        );
        let playlist = parse("browse", PLAYLIST);
        assert_eq!(playlist.title, "Playlist A");
        assert_eq!(playlist.shelves[0].items.len(), 2);
        for item in &playlist.shelves[0].items {
            assert!(matches!(item, YtmItem::Track { video_id, .. } if video_id == "SampleID001"));
        }
        assert_eq!(
            playlist.shelves[0].continuation,
            Some(Continuation("anon_playlist_token".into()))
        );

        let explore = parse("browse", EXPLORE);
        assert_eq!(
            explore.moods[0].target,
            BrowseTarget::Browse {
                id: "FEmusic_home".into(),
                params: Some("anon_focus".into())
            }
        );
        assert!(
            matches!(&explore.shelves[0].items[0], YtmItem::Collection { target: BrowseTarget::Browse { id, params: Some(params) }, .. }
            if id == "FEmusic_charts" && params == "anon_charts")
        );
        assert!(
            matches!(&explore.shelves[1].items[0], YtmItem::Collection { target: BrowseTarget::Playlist(id), .. } if id == "PLanon")
        );
        let charts = parse("browse", CHARTS);
        assert_eq!(charts.title, "Charts");
        assert_eq!(charts.shelves[0].title, "Top songs");
        assert_eq!(charts.shelves[0].items[0].title(), "Chart track");
    }

    #[test]
    fn extracts_cover_urls_from_track_and_playlist_cards() {
        let thumb = serde_json::json!({"musicThumbnailRenderer": {"thumbnail": {
            "thumbnails": [
                {"url": "https://example.com/small"},
                {"url": "https://example.com/cover"}
            ]
        }}});
        let mut renderer = serde_json::json!({
            "title": {"runs": [{"text": "Title"}]},
            "subtitle": {"runs": [{"text": "Artist"}]},
            "thumbnailRenderer": thumb,
            "navigationEndpoint": {"watchEndpoint": {"videoId": "SampleID001"}}
        });
        let item = card_renderer("musicTwoRowItemRenderer", &renderer).unwrap();
        assert_eq!(item.thumbnail_url(), Some("https://example.com/cover"));

        renderer["navigationEndpoint"] =
            serde_json::json!({"browseEndpoint": {"browseId": "VLPLanon"}});
        let item = card_renderer("musicTwoRowItemRenderer", &renderer).unwrap();
        assert!(matches!(item, YtmItem::Collection { .. }));
        assert_eq!(item.thumbnail_url(), Some("https://example.com/cover"));
    }

    #[test]
    fn watch_queue_and_continuation_use_playlist_panel_renderers() {
        let next = parse("next", NEXT);
        assert_eq!(
            next.shelves[0]
                .items
                .iter()
                .map(YtmItem::title)
                .collect::<Vec<_>>(),
            ["Track A", "Track B"]
        );
        assert_eq!(
            next.shelves[0].continuation,
            Some(Continuation("anon_radio_token".into()))
        );
        let more = page("next", &json!({
            "continuationContents": { "playlistPanelContinuation": {
                "contents": [{ "playlistPanelVideoRenderer": { "title": { "simpleText": "Track C" }, "videoId": "SampleID003" } }],
                "continuations": [{ "nextRadioContinuationData": { "continuation": "anon_more" } }]
            }}
        })).unwrap();
        assert_eq!(more.shelves[0].items[0].title(), "Track C");
        assert_eq!(
            more.shelves[0].continuation,
            Some(Continuation("anon_more".into()))
        );
    }

    #[test]
    fn empty_denied_and_changed_schema_are_distinct() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/ytm/status.json")).unwrap();
        for (name, status) in [
            ("empty", YtmShelfStatus::Empty),
            ("denied", YtmShelfStatus::AccessDenied),
            ("changed", YtmShelfStatus::ChangedSchema),
        ] {
            assert_eq!(page("search", &fixture[name]).unwrap_err(), status);
        }
    }

    #[test]
    fn direct_url_validation_keeps_user_text_in_the_catalog() {
        assert_eq!(
            BrowseTarget::from_input("песня"),
            Ok(BrowseTarget::Search("песня".into()))
        );
        for url in [
            "https://music.youtube.com/watch?v=SampleID001&list=PLanon",
            "https://youtu.be/SampleID001?si=anon",
            "https://www.youtube.com/shorts/SampleID001",
        ] {
            assert_eq!(
                BrowseTarget::from_input(url),
                Ok(BrowseTarget::Video("SampleID001".into()))
            );
        }
        for url in [
            "https://www.youtube.com/playlist?list=PLanon",
            "https://music.youtube.com/browse/VLPLanon",
        ] {
            assert_eq!(
                BrowseTarget::from_input(url),
                Ok(BrowseTarget::Playlist("PLanon".into()))
            );
        }
        assert!(
            matches!(BrowseTarget::from_input("https://music.youtube.com/browse/MPREanon"), Ok(BrowseTarget::Browse { id, .. }) if id == "MPREanon")
        );
        for url in [
            "https://music.youtube.com.evil.invalid/watch?v=SampleID001",
            "https://music.youtube.com@evil.invalid/watch?v=SampleID001",
            "https://a@music.youtube.com/watch?v=SampleID001",
            "ftp://youtu.be/SampleID001",
            "https://youtu.be/short",
            "https://music.youtube.com/playlist?list=PL%2Fanon",
            "https://www.youtube.com/results?search_query=anything",
        ] {
            assert!(BrowseTarget::from_input(url).is_err(), "{url}");
        }
    }
}
