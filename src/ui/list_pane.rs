use crate::app::App;
use crate::app::local::{EntryStatus, LocalLocation, LocalRowKey, LocalView};
use crate::core::types::{SourceTab, format_time_ms};
use crate::core::ym::model::{YmTrackItem, YmView};
use crate::ui::hitboxes::HitAction;
use crate::ui::icons::{self, fit_cells};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

pub fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
    if app.active_tab == SourceTab::YouTube {
        super::ytm_view::draw(frame, app, area);
        return;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Search + Sort
            Constraint::Length(1), // Tab key hints
            Constraint::Length(1), // Thin divider
            Constraint::Min(3),    // Track / YouTube / Radio list
        ])
        .split(area);

    draw_search_and_sort(frame, app, chunks[0]);
    draw_tab_hints(frame, app, chunks[1]);

    let divider = "─".repeat(chunks[2].width as usize);
    frame.render_widget(
        Paragraph::new(divider).style(Style::default().fg(Color::Rgb(42, 46, 56))),
        chunks[2],
    );

    match app.active_tab {
        SourceTab::Local => draw_local(frame, app, chunks[3]),
        SourceTab::YouTube => unreachable!(),
        SourceTab::Yandex => draw_ym_list(frame, app, chunks[3]),
        SourceTab::Radio => draw_radio_list(frame, app, chunks[3]),
        SourceTab::SoundCloud => draw_sc_list(frame, app, chunks[3]),
    }
}

fn draw_search_and_sort(frame: &mut Frame, app: &mut App, area: Rect) {
    // Only the local tab shows persistent sort state here. Per-tab key hints
    // live on their own row below so they never squeeze the search field.
    let sort_hint = (app.active_tab == SourceTab::Local).then(|| {
        format!(
            "сорт: {} {}",
            app.config.sort_field.label().to_lowercase(),
            app.config.sort_dir.arrow()
        )
    });
    let right_w = sort_hint
        .as_ref()
        .map_or(0, |hint| icons::cells(hint) + 1)
        .min(area.width.saturating_sub(10));

    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(right_w)])
        .split(area);

    app.hitboxes.add(chunks[0], HitAction::Search);
    if right_w > 0 {
        app.hitboxes.add(chunks[1], HitAction::Sort);
    }

    let placeholder = match app.active_tab {
        SourceTab::Local => "/ поиск в списке...",
        SourceTab::YouTube => "/ поиск youtube или ссылка + enter...",
        SourceTab::Yandex => "/ поиск в Яндекс Музыке + enter...",
        SourceTab::Radio => "/ поиск радио (жанр / url) + enter...",
        SourceTab::SoundCloud => "/ поиск в SoundCloud + enter...",
    };

    let field = app.search_field();
    let search_line = if app.search_focused {
        let (before, after) = field.visible_parts(chunks[0].width.saturating_sub(2));
        Line::from(vec![
            Span::styled(
                "/ ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(before, Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(Color::Cyan)),
            Span::styled(after, Style::default().fg(Color::White)),
        ])
    } else if field.as_str().is_empty() {
        Line::from(Span::styled(
            placeholder,
            Style::default().fg(Color::Rgb(85, 92, 108)),
        ))
    } else {
        Line::from(vec![
            Span::styled("/ ", Style::default().fg(Color::Cyan)),
            Span::styled(field.as_str(), Style::default().fg(Color::White)),
        ])
    };

    frame.render_widget(Paragraph::new(search_line), chunks[0]);
    if let Some(hint) = sort_hint.filter(|_| right_w > 0) {
        frame.render_widget(
            Paragraph::new(fit_cells(&hint, right_w))
                .style(Style::default().fg(Color::Rgb(130, 142, 162))),
            chunks[1],
        );
    }
}

/// Подсказки по клавишам текущей вкладки.
///
/// Строка собирается из целых сегментов: если места не хватает, хвостовые
/// подсказки не рисуются, а вёрстка поиска выше не сжимается.
fn draw_tab_hints(frame: &mut Frame, app: &mut App, area: Rect) {
    let hints: &[(&str, &str)] = match app.active_tab {
        SourceTab::YouTube => return,
        SourceTab::Local => &[
            ("enter", "играть"),
            ("F1-F4", "разделы"),
            ("F5", "папка"),
            ("/", "поиск"),
            ("s", "сортировка"),
            ("back", "назад"),
        ],
        SourceTab::Yandex => &[
            ("enter", "играть"),
            ("F1", "поиск"),
            ("F2", "волна"),
            ("F3", "плейлисты"),
            ("F4", "лайки"),
            ("L", "вход"),
            ("back", "назад"),
        ],
        SourceTab::Radio => &[
            ("enter", "играть"),
            ("/", "поиск"),
            ("b", "избранное"),
            ("↑/↓", "выбор"),
        ],
        SourceTab::SoundCloud => &[
            ("enter", "играть"),
            ("F1", "поиск"),
            ("F2", "лента"),
            ("F3", "плейлисты"),
            ("F4", "лайки"),
            ("L", "вход"),
            ("d", "скачать"),
            ("back", "назад"),
        ],
    };

    let actions: &[Option<HitAction>] = match app.active_tab {
        SourceTab::Yandex => &[
            None,
            Some(HitAction::YmView(YmView::Search)),
            Some(HitAction::YmView(YmView::Wave)),
            Some(HitAction::YmView(YmView::Playlists)),
            Some(HitAction::YmView(YmView::Likes)),
            None,
            None,
        ],
        _ => &[],
    };
    draw_hint_row_with_actions(frame, Some(app), area, hints, actions);
}

/// Рисует строку подсказок из целых сегментов «клавиша действие».
///
/// Если места не хватает, хвостовые сегменты пропускаются целиком — так
/// подсказки никогда не обрезаются посередине и не выходят за панель.
pub(crate) fn draw_hint_row(frame: &mut Frame, area: Rect, hints: &[(&str, &str)]) {
    draw_hint_row_with_actions(frame, None, area, hints, &[]);
}

fn draw_hint_row_with_actions(
    frame: &mut Frame,
    mut app: Option<&mut App>,
    area: Rect,
    hints: &[(&str, &str)],
    actions: &[Option<HitAction>],
) {
    let key_style = Style::default()
        .fg(Color::Rgb(150, 161, 181))
        .add_modifier(Modifier::BOLD);
    let dim = Style::default().fg(Color::Rgb(85, 92, 108));
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1u16;
    for (index, (key, action)) in hints.iter().enumerate() {
        let width = icons::cells(key) + 1 + icons::cells(action) + if index > 0 { 2 } else { 0 };
        if used + width > area.width {
            break;
        }
        if index > 0 {
            spans.push(Span::styled("  ", dim));
            used += 2;
        }
        let key_start = used;
        spans.push(Span::styled(*key, key_style));
        spans.push(Span::styled(" ", dim));
        spans.push(Span::styled(*action, dim));
        used += icons::cells(key) + 1 + icons::cells(action);
        if let Some(Some(action)) = actions.get(index) {
            let rect = Rect::new(area.x + key_start, area.y, used - key_start, 1);
            if let Some(app) = app.as_deref_mut() {
                app.hitboxes.add(rect, action.clone());
            }
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_local(frame: &mut Frame, app: &mut App, mut area: Rect) {
    const LOCAL_TAB_GAP: u16 = 3;
    let labels = LocalView::ALL.map(|view| format!("F{} {}", view.index() + 1, view.label()));
    let tabs_width = labels.iter().map(|label| label.width()).sum::<usize>()
        + labels.len().saturating_sub(1) * usize::from(LOCAL_TAB_GAP);
    let wrap = usize::from(area.width) < tabs_width && area.height > 2;
    let mut tabs = take_line(&mut area);
    let mut x = tabs.x;
    for (i, (view, label)) in LocalView::ALL.into_iter().zip(&labels).enumerate() {
        if wrap && i == 2 {
            tabs = take_line(&mut area);
            x = tabs.x;
        }
        let style = if view == app.local.view {
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().fg(Color::Rgb(130, 142, 162))
        };
        x = draw_local_link(
            frame,
            app,
            tabs,
            x,
            label,
            style,
            Some(HitAction::LocalTab(view)),
        ) + LOCAL_TAB_GAP;
    }

    if app.local.depth() > 0 && area.height > 1 {
        let bar = take_line(&mut area);
        let crumbs = app.local_breadcrumbs();
        let mut x = bar.x;
        let style = Style::default().fg(Color::Cyan);
        for (i, crumb) in crumbs.iter().enumerate() {
            let remaining = crumbs.len() - i;
            let cells = usize::from(bar.right().saturating_sub(x));
            let separators = (remaining - 1).min(cells.saturating_sub(remaining));
            let width = (cells.saturating_sub(separators) / remaining).max(1);
            let clipped = truncate_width(crumb, width);
            let link = (remaining > 1).then_some(HitAction::LocalBreadcrumb(i));
            x = draw_local_link(frame, app, bar, x, &clipped, style, link);
            if separators > 0 {
                x = draw_local_link(
                    frame,
                    app,
                    bar,
                    x,
                    "›",
                    Style::default().fg(Color::DarkGray),
                    None,
                );
            }
        }
    }

    if area.height > 1 && matches!(app.local.location(), Some(LocalLocation::Folder(_))) {
        let line = take_line(&mut area);
        draw_local_link(
            frame,
            app,
            line,
            line.x,
            "F5 Играть папку",
            Style::default().fg(Color::Cyan),
            Some(HitAction::PlayFolder),
        );
    }

    draw_local_list(frame, app, area);
}

fn take_line(area: &mut Rect) -> Rect {
    let line = Rect {
        height: area.height.min(1),
        ..*area
    };
    area.y += line.height;
    area.height -= line.height;
    line
}

fn draw_local_link(
    frame: &mut Frame,
    app: &mut App,
    bar: Rect,
    x: u16,
    label: &str,
    style: Style,
    action: Option<HitAction>,
) -> u16 {
    let label = truncate_width(label, usize::from(bar.right().saturating_sub(x)));
    let rect = Rect::new(x, bar.y, label.width() as u16, bar.height);
    if !rect.is_empty() {
        frame.render_widget(Paragraph::new(label).style(style), rect);
        if let Some(action) = action {
            app.hitboxes.add(rect, action);
        }
    }
    rect.right()
}

fn draw_local_list(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.is_empty() {
        return;
    }
    if app.local_rows.is_empty() {
        let msg = if app.scanning {
            "сканируем папку с музыкой..."
        } else if !app.search_field().as_str().is_empty() {
            "ничего не найдено"
        } else {
            "треков не найдено · нажми o → c чтобы выбрать папку"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    msg,
                    Style::default().fg(Color::Rgb(100, 108, 122)),
                )),
            ]),
            area,
        );
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if app.selected_idx < app.list_scroll {
            app.list_scroll = app.selected_idx;
        } else if app.selected_idx >= app.list_scroll + visible_h {
            app.list_scroll = app.selected_idx + 1 - visible_h;
        }
    }

    let playing_id = app.snapshot.track_id;
    let total_w = area.width as usize;

    let items: Vec<ListItem> = app
        .local_rows
        .iter()
        .skip(app.list_scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(offset, row)| {
            let abs_idx = app.list_scroll + offset;
            let is_selected = abs_idx == app.selected_idx;

            if let Some(t) = row.track.and_then(|id| app.local_track(id)) {
                let is_playing = playing_id == Some(t.id);
                let prefix = if is_playing {
                    "► "
                } else if is_selected {
                    "> "
                } else {
                    "  "
                };
                let dur = t
                    .duration_ms
                    .map(format_time_ms)
                    .unwrap_or_else(|| "--:--".to_string());
                let badge = t.quality_badge();
                let right = format!("  {badge}  {dur}");
                let right_w = right.width();
                let left_budget = total_w.saturating_sub(right_w + 2);
                let label = if row.label.is_empty() {
                    format!("{} — {}", t.artist, t.title)
                } else {
                    row.label.clone()
                };
                let truncated = truncate_width(&label, left_budget);
                let pad = left_budget.saturating_sub(truncated.width());

                let row_style = if is_selected {
                    Style::default()
                        .bg(Color::Rgb(28, 34, 46))
                        .fg(if is_playing {
                            Color::Cyan
                        } else {
                            Color::White
                        })
                        .add_modifier(Modifier::BOLD)
                } else if is_playing {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Rgb(190, 198, 212))
                };

                let badge_style = if is_selected {
                    Style::default()
                        .bg(Color::Rgb(28, 34, 46))
                        .fg(Color::Rgb(125, 140, 165))
                } else {
                    Style::default().fg(Color::Rgb(90, 98, 114))
                };

                ListItem::new(Line::from(vec![
                    Span::styled(prefix, row_style),
                    Span::styled(truncated, row_style),
                    Span::styled(" ".repeat(pad), row_style),
                    Span::styled(right, badge_style),
                ]))
            } else {
                let marker = match (&row.key, row.status) {
                    (_, Some(EntryStatus::Missing)) => "Нет файла · ",
                    (_, Some(EntryStatus::Unsupported)) => "Не поддерживается · ",
                    (LocalRowKey::Back, _) => "← ",
                    (LocalRowKey::Open(LocalLocation::Folder(_)), _) => "▸ ",
                    (LocalRowKey::Open(LocalLocation::Imported(_)), _) => "≡ ",
                    _ => "› ",
                };
                let color = if row.status.is_some() {
                    Color::Yellow
                } else {
                    Color::Cyan
                };
                let mut style = Style::default().fg(color);
                if is_selected {
                    style = style
                        .bg(Color::Rgb(28, 34, 46))
                        .add_modifier(Modifier::BOLD);
                }
                let prefix = if is_selected { "> " } else { "  " };
                let label = truncate_width(&format!("{prefix}{marker}{}", row.label), total_w);
                ListItem::new(Line::from(Span::styled(label, style)))
            }
        })
        .collect();

    let hit_area = Rect {
        height: area.height.min(items.len() as u16),
        ..area
    };
    app.hitboxes.add(hit_area, HitAction::TrackList);
    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn draw_radio_list(frame: &mut Frame, app: &mut App, area: Rect) {
    if app.radio_stations.is_empty() {
        let msg = if app.radio_busy {
            "загружаю станции с radio-browser.info..."
        } else {
            "нажми / чтобы найти радио (lofi, rock, synthwave) или вставить прямой url"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    msg,
                    Style::default().fg(Color::Rgb(110, 118, 134)),
                )),
            ]),
            area,
        );
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if app.radio_selected < app.radio_scroll {
            app.radio_scroll = app.radio_selected;
        } else if app.radio_selected >= app.radio_scroll + visible_h {
            app.radio_scroll = app.radio_selected + 1 - visible_h;
        }
    }

    let total_w = area.width as usize;
    let items: Vec<ListItem> = app
        .radio_stations
        .iter()
        .skip(app.radio_scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(off, st)| {
            let abs = app.radio_scroll + off;
            let is_sel = abs == app.radio_selected;
            let is_fav = app
                .config
                .favorite_stations
                .iter()
                .any(|f| f.uuid == st.uuid);
            let prefix = if is_fav {
                "★ "
            } else if is_sel {
                "> "
            } else {
                "  "
            };
            let right = if st.bitrate > 0 {
                format!("  {} {}k  {}", st.codec, st.bitrate, st.country)
            } else {
                format!("  {}  {}", st.codec, st.country)
            };
            let left_budget = total_w.saturating_sub(right.width() + 2);
            let truncated = truncate_width(&st.name, left_budget);
            let pad = left_budget.saturating_sub(truncated.width());

            let row_style = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else if is_fav {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default().fg(Color::Rgb(190, 198, 212))
            };
            let right_style = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::Rgb(130, 145, 170))
            } else {
                Style::default().fg(Color::Rgb(90, 98, 114))
            };

            ListItem::new(Line::from(vec![
                Span::styled(prefix, row_style),
                Span::styled(truncated, row_style),
                Span::styled(" ".repeat(pad), row_style),
                Span::styled(right, right_style),
            ]))
        })
        .collect();

    let hit_area = Rect {
        height: area.height.min(items.len() as u16),
        ..area
    };
    app.hitboxes.add(hit_area, HitAction::TrackList);
    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn draw_sc_list(frame: &mut Frame, app: &mut App, area: Rect) {
    // Баннер входа: пока идёт импорт или ожидание закрытия браузера,
    // показываем подсказку.
    let area = if app.sc.login_pending {
        let [banner, rest] =
            Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    format!("Вход в SoundCloud — {}", app.sc_browser_label()),
                    Style::default()
                        .fg(Color::Rgb(255, 125, 139))
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    app.sc.login_status.clone().unwrap_or_else(|| {
                        "Заверши вход в браузере; если нужно — закрой его".to_string()
                    }),
                    Style::default().fg(Color::Rgb(190, 198, 212)),
                )),
            ]),
            banner,
        );
        rest
    } else {
        area
    };

    use crate::core::sc::model::ScView;
    match app.sc.view {
        ScView::Search => draw_sc_search_view(frame, app, area),
        ScView::Feed => draw_sc_feed_view(frame, app, area),
        ScView::Playlists | ScView::PlaylistTracks => draw_sc_playlists_view(frame, app, area),
        ScView::Likes => draw_sc_likes_view(frame, app, area),
    }
}

fn sc_empty(frame: &mut Frame, area: Rect, msg: &str) {
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                msg.to_string(),
                Style::default().fg(Color::Rgb(110, 118, 134)),
            )),
        ])
        .wrap(Wrap { trim: false }),
        area,
    );
}

fn sc_hitbox(app: &mut App, area: Rect, len: usize, scroll: usize) {
    let visible = area.height.min(len.saturating_sub(scroll) as u16);
    if visible > 0 {
        app.hitboxes.add(
            Rect {
                height: visible,
                ..area
            },
            HitAction::TrackList,
        );
    }
}

fn ym_hitbox(app: &mut App, area: Rect, len: usize, scroll: usize) {
    let visible = area.height.min(len.saturating_sub(scroll) as u16);
    if visible > 0 {
        app.hitboxes.add(
            Rect {
                height: visible,
                ..area
            },
            HitAction::TrackList,
        );
    }
}

fn draw_sc_search_view(frame: &mut Frame, app: &mut App, area: Rect) {
    let (tracks, mut scroll) = (app.sc.results.as_slice(), app.sc.scroll);
    if tracks.is_empty() {
        let msg = if app.sc.busy {
            "Ищу в SoundCloud…".to_string()
        } else if let Some(error) = &app.sc.error {
            error.clone()
        } else if app.config.soundcloud_proxy().is_none() {
            "SoundCloud обычно недоступен напрямую. Укажи HTTP/SOCKS5-прокси: O → SoundCloud → Прокси"
                .to_string()
        } else {
            "Введи запрос и нажми enter · F2 лента · F3 плейлисты · F4 лайки".to_string()
        };
        sc_empty(frame, area, &msg);
        return;
    }
    draw_sc_track_list(frame, area, tracks, app.sc.selected, &mut scroll);
    let len = tracks.len();
    app.sc.scroll = scroll;
    sc_hitbox(app, area, len, scroll);
}

fn draw_sc_feed_view(frame: &mut Frame, app: &mut App, area: Rect) {
    let (tracks, mut scroll) = (app.sc.feed_tracks.as_slice(), app.sc.feed_scroll);
    if tracks.is_empty() {
        let msg = if app.sc.pending_backend {
            "Загружаю ленту…".to_string()
        } else if let Some(error) = &app.sc.error {
            error.clone()
        } else if app.config.sc_token.is_none() {
            "Для ленты нужен вход в SoundCloud, нажми L".to_string()
        } else {
            "Лента пуста — нет подписок".to_string()
        };
        sc_empty(frame, area, &msg);
        return;
    }
    draw_sc_track_list(frame, area, tracks, app.sc.feed_selected, &mut scroll);
    let len = tracks.len();
    app.sc.feed_scroll = scroll;
    sc_hitbox(app, area, len, scroll);
}

fn draw_sc_likes_view(frame: &mut Frame, app: &mut App, area: Rect) {
    let (tracks, mut scroll) = (app.sc.likes_tracks.as_slice(), app.sc.likes_scroll);
    if tracks.is_empty() {
        let msg = if app.sc.pending_backend {
            "Загружаю лайки…".to_string()
        } else if let Some(error) = &app.sc.error {
            error.clone()
        } else if app.config.sc_token.is_none() {
            "Для лайков нужен вход в SoundCloud, нажми L".to_string()
        } else {
            "Лайков нет".to_string()
        };
        sc_empty(frame, area, &msg);
        return;
    }
    draw_sc_track_list(frame, area, tracks, app.sc.likes_selected, &mut scroll);
    let len = tracks.len();
    app.sc.likes_scroll = scroll;
    sc_hitbox(app, area, len, scroll);
}

fn draw_sc_playlists_view(frame: &mut Frame, app: &mut App, area: Rect) {
    use crate::core::sc::model::ScView;
    if app.sc.view == ScView::PlaylistTracks {
        let area = if let Some(title) = &app.sc.open_playlist {
            let [head, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!("  ► {title}"),
                    Style::default()
                        .fg(Color::Rgb(190, 198, 212))
                        .add_modifier(Modifier::BOLD),
                ))),
                head,
            );
            rest
        } else {
            area
        };
        let (tracks, mut scroll) = (
            app.sc.playlist_tracks.as_slice(),
            app.sc.playlist_tracks_scroll,
        );
        if tracks.is_empty() {
            let msg = if app.sc.pending_backend {
                "Загружаю плейлист…".to_string()
            } else if let Some(error) = &app.sc.error {
                error.clone()
            } else {
                "Плейлист пуст".to_string()
            };
            sc_empty(frame, area, &msg);
            return;
        }
        draw_sc_track_list(
            frame,
            area,
            tracks,
            app.sc.playlist_tracks_selected,
            &mut scroll,
        );
        let len = tracks.len();
        app.sc.playlist_tracks_scroll = scroll;
        sc_hitbox(app, area, len, scroll);
        return;
    }

    if app.sc.playlists.is_empty() {
        let msg = if app.sc.pending_backend {
            "Загружаю плейлисты…".to_string()
        } else if let Some(error) = &app.sc.error {
            error.clone()
        } else if app.config.sc_token.is_none() {
            "Для плейлистов нужен вход в SoundCloud, нажми L".to_string()
        } else {
            "Плейлистов нет — своих и лайкнутых".to_string()
        };
        sc_empty(frame, area, &msg);
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if app.sc.playlist_selected < app.sc.playlist_scroll {
            app.sc.playlist_scroll = app.sc.playlist_selected;
        } else if app.sc.playlist_selected >= app.sc.playlist_scroll + visible_h {
            app.sc.playlist_scroll = app.sc.playlist_selected + 1 - visible_h;
        }
    }

    let total_w = area.width as usize;
    let items: Vec<ListItem> = app
        .sc
        .playlists
        .iter()
        .skip(app.sc.playlist_scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(off, playlist)| {
            let abs = app.sc.playlist_scroll + off;
            let is_sel = abs == app.sc.playlist_selected;
            let prefix = if is_sel { "> " } else { "  " };
            let right = format!("  {} треков ", playlist.track_count);
            let label = format!("{} — {}", playlist.title, playlist.author);
            let left_budget = total_w.saturating_sub(right.width() + 2);
            let clipped = fit_cells(&label, left_budget as u16).to_string();
            let row = format!("{clipped}{right}");
            let style = if is_sel {
                Style::default().fg(Color::Rgb(255, 125, 139))
            } else {
                Style::default()
            };
            ListItem::new(Line::from(vec![
                Span::styled(prefix, style),
                Span::styled(row, style),
            ]))
        })
        .collect();
    let hit_area = Rect {
        height: area.height.min(items.len() as u16),
        ..area
    };
    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
    app.hitboxes.add(hit_area, HitAction::TrackList);
}

fn draw_sc_track_list(
    frame: &mut Frame,
    area: Rect,
    tracks: &[crate::core::sc::model::ScTrackItem],
    selected: usize,
    scroll: &mut usize,
) {
    let visible_h = area.height as usize;
    if visible_h > 0 {
        if selected < *scroll {
            *scroll = selected;
        } else if selected >= *scroll + visible_h {
            *scroll = selected + 1 - visible_h;
        }
    }

    let total_w = area.width as usize;
    let items: Vec<ListItem> = tracks
        .iter()
        .skip(*scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(off, track)| {
            let abs = *scroll + off;
            let is_sel = abs == selected;
            let prefix = if is_sel { "> " } else { "  " };
            let label = format!("{} · {}", track.title, track.artist);
            let right = track
                .duration_ms
                .map(format_time_ms)
                .map(|time| format!("  {time} "))
                .unwrap_or_default();
            let left_budget = total_w.saturating_sub(right.width() + 2);
            let clipped = fit_cells(&label, left_budget as u16).to_string();
            let row = format!("{clipped}{right}");
            let style = if is_sel {
                Style::default().fg(Color::Rgb(255, 125, 139))
            } else {
                Style::default()
            };
            ListItem::new(Line::from(vec![
                Span::styled(prefix, style),
                Span::styled(row, style),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn draw_ym_list(frame: &mut Frame, app: &mut App, area: Rect) {
    // Фиксированный баннер со входом, если ждём.
    let area = if let Some(login) = &app.ym.login {
        let [banner, rest] =
            Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    format!("Вход в Яндекс Музыку: код {}", login.user_code),
                    Style::default()
                        .fg(Color::Rgb(255, 125, 139))
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    format!("Открой в браузере: {}", login.verification_url),
                    Style::default().fg(Color::Rgb(190, 198, 212)),
                )),
            ]),
            banner,
        );
        rest
    } else {
        area
    };

    let view = app.ym.view;
    match view {
        YmView::Search => draw_ym_search_view(frame, app, area),
        YmView::Wave => draw_ym_wave_view(frame, app, area),
        YmView::Playlists | YmView::PlaylistTracks => draw_ym_playlists_view(frame, app, area),
        YmView::Likes => draw_ym_likes_view(frame, app, area),
    }
}

fn draw_ym_search_view(frame: &mut Frame, app: &mut App, area: Rect) {
    let (tracks, mut scroll) = (app.ym.results.as_slice(), app.ym.scroll);
    if tracks.is_empty() {
        let signed_in = app.config.ym_token.is_some();
        let mut lines = vec![Line::from("")];
        let msg = if app.ym.busy {
            "ищу в Яндекс Музыке...".to_string()
        } else if let Some(error) = &app.ym.error {
            error.clone()
        } else if !signed_in {
            "нажми / чтобы искать; L — вход в аккаунт; F2 — волна; F3 — плейлисты; F4 — лайки"
                .to_string()
        } else {
            "нажми / и введи название трека или исполнителя; F2 — волна; F3 — плейлисты; F4 — лайки"
                .to_string()
        };
        lines.push(Line::from(Span::styled(
            msg,
            Style::default().fg(Color::Rgb(110, 118, 134)),
        )));
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }
    let len = tracks.len();
    draw_ym_track_list(frame, area, tracks, app.ym.selected, &mut scroll);
    app.ym.scroll = scroll;
    ym_hitbox(app, area, len, scroll);
}

fn draw_ym_wave_view(frame: &mut Frame, app: &mut App, area: Rect) {
    let (tracks, mut scroll) = (app.ym.wave_tracks.as_slice(), app.ym.wave_scroll);
    if tracks.is_empty() {
        let msg = if app.ym.pending_backend {
            "загружаю Мою волну..."
        } else if app.config.ym_token.is_none() {
            "для Моей волны нужен вход, нажми L"
        } else {
            "Моя волна пуста — нажми Enter, чтобы начать"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    msg,
                    Style::default().fg(Color::Rgb(110, 118, 134)),
                )),
            ]),
            area,
        );
        return;
    }
    let len = tracks.len();
    draw_ym_track_list(frame, area, tracks, app.ym.wave_selected, &mut scroll);
    app.ym.wave_scroll = scroll;
    ym_hitbox(app, area, len, scroll);
}

fn draw_ym_playlists_view(frame: &mut Frame, app: &mut App, area: Rect) {
    if app.ym.view == YmView::PlaylistTracks {
        // Показываем треки открытого плейлиста.
        let (tracks, mut scroll) = (
            app.ym.playlist_tracks.as_slice(),
            app.ym.playlist_tracks_scroll,
        );
        if tracks.is_empty() {
            let msg = if app.ym.pending_backend {
                "загружаю плейлист..."
            } else {
                "плейлист пуст"
            };
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        msg,
                        Style::default().fg(Color::Rgb(110, 118, 134)),
                    )),
                ]),
                area,
            );
            return;
        }
        let len = tracks.len();
        draw_ym_track_list(
            frame,
            area,
            tracks,
            app.ym.playlist_tracks_selected,
            &mut scroll,
        );
        app.ym.playlist_tracks_scroll = scroll;
        ym_hitbox(app, area, len, scroll);
        return;
    }

    // Список плейлистов.
    if app.ym.playlists.is_empty() {
        let msg = if app.ym.pending_backend {
            "загружаю плейлисты..."
        } else {
            "плейлистов нет"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    msg,
                    Style::default().fg(Color::Rgb(110, 118, 134)),
                )),
            ]),
            area,
        );
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if app.ym.playlist_selected < app.ym.playlist_scroll {
            app.ym.playlist_scroll = app.ym.playlist_selected;
        } else if app.ym.playlist_selected >= app.ym.playlist_scroll + visible_h {
            app.ym.playlist_scroll = app.ym.playlist_selected + 1 - visible_h;
        }
    }

    let items: Vec<ListItem> = app
        .ym
        .playlists
        .iter()
        .skip(app.ym.playlist_scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(off, pl)| {
            let abs = app.ym.playlist_scroll + off;
            let is_sel = abs == app.ym.playlist_selected;
            let prefix = if is_sel { "> " } else { "  " };
            let label = format!("{}{}  ({} треков)", prefix, pl.title, pl.track_count);
            let style = if is_sel {
                Style::default().fg(Color::Rgb(255, 125, 139))
            } else {
                Style::default()
            };
            ListItem::new(label).style(style)
        })
        .collect();
    let hit_area = Rect {
        height: area.height.min(items.len() as u16),
        ..area
    };
    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
    app.hitboxes.add(hit_area, HitAction::TrackList);
}

fn draw_ym_likes_view(frame: &mut Frame, app: &mut App, area: Rect) {
    let (tracks, mut scroll) = (app.ym.likes_tracks.as_slice(), app.ym.likes_scroll);
    if tracks.is_empty() {
        let msg = if app.ym.pending_backend {
            "загружаю лайки..."
        } else if app.config.ym_token.is_none() {
            "для лайков нужен вход, нажми L"
        } else {
            "лайков нет"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    msg,
                    Style::default().fg(Color::Rgb(110, 118, 134)),
                )),
            ]),
            area,
        );
        return;
    }
    let len = tracks.len();
    draw_ym_track_list(frame, area, tracks, app.ym.likes_selected, &mut scroll);
    app.ym.likes_scroll = scroll;
    ym_hitbox(app, area, len, scroll);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::config::AppConfig;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = usize::from(width);
        buffer
            .content()
            .chunks(row)
            .map(|cells| cells.iter().map(|cell| cell.symbol()).collect())
            .collect()
    }

    #[test]
    fn every_source_tab_shows_fitting_key_hints_on_their_own_row() {
        for tab in [
            SourceTab::Local,
            SourceTab::YouTube,
            SourceTab::Yandex,
            SourceTab::Radio,
            SourceTab::SoundCloud,
        ] {
            let (mut app, _commands, _events) = App::for_test(AppConfig::default());
            app.switch_tab(tab);
            let lines = render(&mut app, 180, 30);
            let hint = lines
                .iter()
                .find(|line| line.contains("enter") && line.contains("играть"))
                .unwrap_or_else(|| panic!("{tab:?}: нет строки подсказок\n{lines:#?}"));
            let expected = match tab {
                SourceTab::Local | SourceTab::YouTube => "  F1-F4 разделы",
                SourceTab::Radio => "  / поиск",
                SourceTab::Yandex | SourceTab::SoundCloud => "  F1 поиск",
            };
            assert!(hint.contains(expected), "{tab:?}: {hint:?}");
        }
    }

    #[test]
    fn hints_never_overlap_the_search_placeholder_on_a_narrow_pane() {
        let (mut app, _commands, _events) = App::for_test(AppConfig::default());
        app.switch_tab(SourceTab::Yandex);
        let lines = render(&mut app, 60, 30);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("enter") && line.contains("играть"))
        );
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("Яндекс Музыке") && line.contains("F1 поиск")),
            "подсказки наложились на поиск:\n{lines:#?}"
        );
    }
}

/// Общий рендер списка треков (поиск, волна, плейлист, лайки).
fn draw_ym_track_list(
    frame: &mut Frame,
    area: Rect,
    tracks: &[YmTrackItem],
    selected: usize,
    scroll: &mut usize,
) {
    let visible_h = area.height as usize;
    if visible_h > 0 {
        if selected < *scroll {
            *scroll = selected;
        } else if selected >= *scroll + visible_h {
            *scroll = selected + 1 - visible_h;
        }
    }

    let total_w = area.width as usize;
    let items: Vec<ListItem> = tracks
        .iter()
        .skip(*scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(off, track)| {
            let abs = *scroll + off;
            let is_sel = abs == selected;
            let prefix = if is_sel { "> " } else { "  " };
            let label = format!("{} — {}", track.title, track.artist);
            let right = track
                .duration_ms
                .map(format_time_ms)
                .map(|time| format!("  {time} "))
                .unwrap_or_default();
            let left_budget = total_w.saturating_sub(right.width() + 2);
            let clipped = fit_cells(&label, left_budget as u16).to_string();
            let row = format!("{clipped}{right}");
            let style = if is_sel {
                Style::default().fg(Color::Rgb(255, 125, 139))
            } else {
                Style::default()
            };
            ListItem::new(format!("{prefix}{row}")).style(style)
        })
        .collect();
    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn truncate_width(s: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if s.width() <= max_w {
        return s.to_string();
    }
    let budget = u16::try_from(max_w - 1).unwrap_or(u16::MAX);
    format!("{}…", fit_cells(s, budget))
}
