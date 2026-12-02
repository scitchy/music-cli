pub mod art_widget;
mod compact_player;
pub mod cover_pane;
pub mod hitboxes;
pub mod icons;
pub mod input;
pub mod keymap;
pub mod list_pane;
pub mod player_pane;
pub mod settings;
pub mod terminal_graphics;
pub mod text_input;
mod ytm_account;
mod ytm_view;
pub mod zen_view;

use crate::app::App;
use crate::core::types::{PlayerView, SourceTab};
use hitboxes::HitAction;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    app.hitboxes.begin_frame(area, app.has_modal());
    let context = terminal_graphics::FrameContext {
        area,
        tab: app.active_tab,
        view: app.view_mode,
        ytm: app.showing_ytm(),
        palette: app.config.glyph_palette,
    };
    let modal = app.has_modal();
    app.graphics.begin_frame(context, modal);
    let [header, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    if app.view_mode == PlayerView::Split || app.showing_ytm() {
        draw_source_header(frame, app, header);
    }
    if app.view_mode != PlayerView::Split || app.active_tab != SourceTab::YouTube {
        app.ytm.thumbnails.visible(&[], &[], false);
    }
    if app.showing_ytm() {
        let [content, player] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(3)]).areas(body);
        ytm_view::draw(frame, app, content);
        compact_player::draw(frame, app, player);
    } else {
        let root_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(10),   // Main content
                Constraint::Length(1), // Thin divider
                Constraint::Length(1), // Status / key hints
            ])
            .split(body);

        let main_area = root_chunks[0];
        let sep_area = root_chunks[1];
        let footer_area = root_chunks[2];

        if app.view_mode != PlayerView::Split {
            zen_view::draw(frame, app, main_area);
        } else {
            // Clean CLI split: left player (~42%), 3-col divider with subtle vertical line, right list (~58%)
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(2),      // Left margin
                    Constraint::Percentage(40), // Player column
                    Constraint::Length(3),      // Subtle vertical separator
                    Constraint::Min(20),        // Library column
                    Constraint::Length(2),      // Right margin
                ])
                .split(main_area);

            player_pane::draw(frame, app, cols[1]);

            let vlines: Vec<Line> = (0..cols[2].height)
                .map(|_| {
                    Line::from(Span::styled(
                        " │ ",
                        Style::default().fg(Color::Rgb(42, 46, 56)),
                    ))
                })
                .collect();
            frame.render_widget(Paragraph::new(vlines), cols[2]);

            list_pane::draw(frame, app, cols[3]);
        }

        // Subtle horizontal separator above footer
        let hline = "─".repeat(sep_area.width as usize);
        frame.render_widget(
            Paragraph::new(hline).style(Style::default().fg(Color::Rgb(42, 46, 56))),
            sep_area,
        );

        draw_footer(frame, app, footer_area);
    }

    if app.ytm.account.dialog.is_some() {
        ytm_account::draw(frame, app, area);
    } else if app.sc.login_picker {
        draw_sc_login_picker(frame, app, area);
    } else if app.show_sc_token_picker {
        draw_sc_token_picker(frame, app, area);
    } else if app.show_proxy_picker {
        draw_proxy_picker(frame, app, area);
    } else if app.show_folder_picker {
        draw_folder_picker(frame, app, area);
    } else if app.show_settings {
        settings::draw_settings_overlay(frame, app, area);
    } else if app.show_help {
        draw_help_overlay(frame, area, app.active_tab);
    } else if app.show_logs {
        draw_logs_overlay(frame, app, area);
    }
}

fn draw_source_header(frame: &mut Frame, app: &mut App, area: Rect) {
    let dim = Style::new().fg(Color::Rgb(150, 161, 181));
    let tabs = [
        (SourceTab::Local, "1 локальные", 0),
        (SourceTab::YouTube, "2 youtube", 14),
        (SourceTab::Radio, "3 радио", 26),
        (SourceTab::Yandex, "4 яндекс", 36),
        (SourceTab::SoundCloud, "5 soundcloud", 47),
    ];
    for (tab, label, offset) in tabs {
        let rect = Rect::new(
            area.x.saturating_add(offset),
            area.y,
            icons::cells(label),
            1,
        )
        .intersection(area);
        let style = if app.active_tab == tab {
            Style::new()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            dim
        };
        frame.render_widget(Paragraph::new(label).style(style), rect);
        app.hitboxes.add(rect, HitAction::Tab(tab));
    }

    let count = match app.active_tab {
        SourceTab::Local if app.scanning => format!("Скан: {}…", app.scanned_count),
        SourceTab::Local => app.visible_ids.len().to_string(),
        SourceTab::YouTube
            if app.ytm.current.status == crate::core::ytm::model::YtmShelfStatus::Loading =>
        {
            "Загрузка…".into()
        }
        SourceTab::YouTube => app.ytm.current.grid_len().to_string(),
        SourceTab::Yandex if app.ym.busy => "Загрузка…".into(),
        SourceTab::Yandex => app.ym.results.len().to_string(),
        SourceTab::Radio if app.radio_busy => "Загрузка…".into(),
        SourceTab::Radio => app.radio_stations.len().to_string(),
        SourceTab::SoundCloud if app.sc.busy || app.sc.pending_backend => "Загрузка…".into(),
        SourceTab::SoundCloud => {
            use crate::core::sc::model::ScView;
            match app.sc.view {
                ScView::Search => app.sc.results.len(),
                ScView::Feed => app.sc.feed_tracks.len(),
                ScView::Playlists => app.sc.playlists.len(),
                ScView::PlaylistTracks => app.sc.playlist_tracks.len(),
                ScView::Likes => app.sc.likes_tracks.len(),
            }
            .to_string()
        }
    };
    let width = icons::cells(&count);
    if area.width >= 35_u16.saturating_add(width) {
        let rect = Rect::new(area.right() - width, area.y, width, area.height);
        frame.render_widget(Paragraph::new(count).style(dim), rect);
    }
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let status = app
        .config_save_error
        .as_deref()
        .or_else(|| app.status_msg.as_ref().map(|(message, _)| message.as_str()));
    let text = if let Some(msg) = status {
        Line::from(vec![
            Span::styled(
                "  ! ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(msg, Style::default().fg(Color::Yellow)),
        ])
    } else {
        let out_info = app
            .snapshot
            .output_format
            .as_ref()
            .map(|o| {
                format!(
                    "{} · {:.1}kHz",
                    o.device_name,
                    o.sample_rate as f32 / 1000.0
                )
            })
            .unwrap_or_else(|| {
                #[cfg(windows)]
                {
                    "WASAPI".to_string()
                }
                #[cfg(not(windows))]
                {
                    "ALSA".to_string()
                }
            });
        let key = Style::default().fg(Color::Rgb(190, 198, 212));
        let dim = Style::default().fg(Color::Rgb(100, 108, 122));
        Line::from(vec![
            Span::styled("  space", key),
            Span::styled(" пауза  ", dim),
            Span::styled("←/→", key),
            Span::styled(" ±10с  ", dim),
            Span::styled("n/p", key),
            Span::styled(" трек  ", dim),
            Span::styled("tab", key),
            Span::styled(" вид  ", dim),
            Span::styled("v/g/e", key),
            Span::styled(" арт  ", dim),
            Span::styled("/ .", key),
            Span::styled(" поиск  ", dim),
            Span::styled("o", key),
            Span::styled(" цап/настр  ", dim),
            Span::styled("? ,", key),
            Span::styled(" справка  ", dim),
            Span::styled("q", key),
            Span::styled(" выход   ", dim),
            Span::styled(out_info, dim),
        ])
    };
    frame.render_widget(Paragraph::new(text), area);
}

fn draw_logs_overlay(frame: &mut Frame, app: &mut App, area: Rect) {
    use unicode_width::UnicodeWidthStr;

    let popup = centered_rect(96, 88, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Rgb(90, 100, 120)))
        .title(" Логи · F12/Esc закрыть · ↑/↓ PgUp/PgDn прокрутка · R обновить ")
        .title_style(
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let width = usize::from(inner.width);
    let wrapped: usize = app
        .log_lines
        .iter()
        .map(|line| line.width().div_ceil(width).max(1))
        .sum();
    let max_scroll = wrapped.saturating_sub(usize::from(inner.height));
    let scroll = app.log_scroll.min(max_scroll);
    app.log_scroll = scroll;

    let lines: Vec<Line> = app
        .log_lines
        .iter()
        .map(|line| Line::from(line.clone()))
        .collect();
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

fn draw_help_overlay(frame: &mut Frame, area: Rect, tab: SourceTab) {
    let popup = centered_rect(64, 68, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);

    let lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  term-player — управление", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        if tab == SourceTab::YouTube {
            Line::from("  F1–F4  Главная / Навигатор / Библиотека / Лайки")
        } else if tab == SourceTab::SoundCloud {
            Line::from("  F1–F4  Поиск / Лента / Плейлисты / Лайки")
        } else {
            Line::from("  1 / 2 / 3 / 4 / 5  локальные / youtube / радио / яндекс / soundcloud")
        },
        Line::from("  enter / 2×клик    воспроизвести выбранный трек"),
        Line::from("  space             пауза / продолжить"),
        Line::from("  ← / →             перемотка −10с / +10с (или клик по полосе)"),
        Line::from("  n / p             следующий / предыдущий трек"),
        Line::from("  - / +  ([ / ])    громкость −5% / +5%"),
        Line::from("  ↑ / ↓  (j / k)    навигация по списку (и колесо мыши)"),
        Line::from("  / или .           поиск (esc — выход)"),
        Line::from("  s / shift+s       сменить сортировку / направление"),
        Line::from("  z / r             перемешивание / повтор"),
        Line::from("  tab / f           сменить вид плеера (esc — Split)"),
        Line::from("  клик по «вид»     сменить вид плеера"),
        Line::from("  v / g / e         обложка · ASCII/Pixel/HD · визуализатор"),
        Line::from("  h / р              руки в Zen с обложкой по центру"),
        Line::from("  d / b / i         скачать (youtube / soundcloud) · ★ радио · yt-dlp"),
        if tab == SourceTab::Yandex {
            Line::from("  L                 вход в Яндекс Музыку (полные треки)")
        } else if tab == SourceTab::SoundCloud {
            Line::from("  L                 вход в SoundCloud по токену · O → SoundCloud — прокси")
        } else {
            Line::from("")
        },
        #[cfg(windows)]
        Line::from("  o                 настройки (выбор ЦАП / WASAPI Shared & Exclusive)"),
        #[cfg(not(windows))]
        Line::from("  o                 настройки (выбор ЦАП / ALSA & PipeWire)"),
        Line::from("  F12               логи: паники и ошибки (почему приложение закрылось)"),
        Line::from("  ? / , / esc       закрыть справку"),
        Line::from("  q                 выход"),
        Line::from(""),
        Line::from(Span::styled(&rule, dim)),
    ];
    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    frame.render_widget(p, popup);
}

fn draw_proxy_picker(frame: &mut Frame, app: &App, area: Rect) {
    let popup = centered_rect(74, 46, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let (before, after) = app.proxy_input.visible_parts(popup.width.saturating_sub(4));

    let lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  SoundCloud — прокси", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        Line::from(Span::styled(
            "  HTTP:    http://host:port  или  http://user:pass@host:port",
            dim,
        )),
        Line::from(Span::styled(
            "  SOCKS5:  socks5://host:port  или  socks5://user:pass@host:port",
            dim,
        )),
        Line::from(Span::styled("  пустое поле — работать без прокси", dim)),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  > ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(before, Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(Color::Cyan)),
            Span::styled(after, Style::default().fg(Color::White)),
        ]),
        Line::from(""),
        Line::from(Span::styled("  enter — сохранить · esc — отмена", dim)),
    ];
    frame.render_widget(Paragraph::new(lines), popup);
}

fn draw_sc_login_picker(frame: &mut Frame, app: &App, area: Rect) {
    let popup = centered_rect(76, 54, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let choice_style = |index: usize| {
        if app.sc.login_choice == index {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        }
    };
    let marker = |index: usize| {
        if app.sc.login_choice == index {
            "  > "
        } else {
            "    "
        }
    };

    let mut lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  SoundCloud — вход", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Браузер: ", dim),
            Span::styled(
                format!("‹ {} ›", app.sc_browser_label()),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("   ←/→ сменить", dim),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            format!("{}Импорт cookies из браузера (не закрывая его)", marker(0)),
            choice_style(0),
        )),
        Line::from(Span::styled(
            format!("{}Войти через браузер (закрыть после входа)", marker(1)),
            choice_style(1),
        )),
        Line::from(Span::styled(
            format!("{}Вставить oauth_token вручную", marker(2)),
            choice_style(2),
        )),
        Line::from(""),
    ];
    if app.sc.login_pending {
        lines.push(Line::from(Span::styled(
            format!(
                "  {}",
                app.sc
                    .login_status
                    .clone()
                    .unwrap_or_else(|| "Вход уже идёт…".to_string())
            ),
            Style::default().fg(Color::Yellow),
        )));
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled(
        "  Импорт берёт cookies через yt-dlp — как в YouTube Music.",
        dim,
    )));
    lines.push(Line::from(Span::styled(
        "  Если браузер блокирует базу, закрой его или вставь токен.",
        dim,
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  ↑/↓ — выбор · ←/→ — браузер · enter — продолжить · esc — отмена",
        dim,
    )));
    frame.render_widget(Paragraph::new(lines), popup);
}

fn draw_sc_token_picker(frame: &mut Frame, app: &App, area: Rect) {
    let popup = centered_rect(78, 52, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let (before, after) = app
        .sc_token_input
        .visible_parts(popup.width.saturating_sub(4));
    let masked = |value: &str| "•".repeat(value.chars().count());

    let lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  SoundCloud — вход по токену", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        Line::from(Span::styled(
            "  1. Открой soundcloud.com и войди в аккаунт.",
            dim,
        )),
        Line::from(Span::styled(
            "  2. F12 → Application → Cookies → soundcloud.com → oauth_token.",
            dim,
        )),
        Line::from(Span::styled(
            "  3. Скопируй значение и вставь сюда (ctrl+v).",
            dim,
        )),
        Line::from(Span::styled(
            "  Подойдёт и строка oauth_token=… или cookie-файл.",
            dim,
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  > ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(masked(before), Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(Color::Cyan)),
            Span::styled(masked(after), Style::default().fg(Color::White)),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  enter — проверить и войти · esc — отмена",
            dim,
        )),
        Line::from(Span::styled(
            format!(
                "  вход через браузер: L или O → SoundCloud → Импорт cookies / Войти через {}",
                app.sc_browser_label()
            ),
            dim,
        )),
    ];
    frame.render_widget(Paragraph::new(lines), popup);
}

fn draw_folder_picker(frame: &mut Frame, app: &App, area: Rect) {
    let popup = centered_rect(72, 62, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let (before, after) = app
        .folder_input
        .visible_parts(popup.width.saturating_sub(4));

    let mut lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  выбор папки с музыкой", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        Line::from(Span::styled(
            "  введи или вставь путь (ctrl+v) и нажми enter — или выбери ниже (↑/↓):",
            dim,
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  > ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(before, Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(Color::Cyan)),
            Span::styled(after, Style::default().fg(Color::White)),
        ]),
        Line::from(""),
    ];

    if !app.folder_presets.is_empty() {
        lines.push(Line::from(Span::styled("  быстрый выбор:", dim)));
        for (i, (label, _)) in app.folder_presets.iter().enumerate() {
            let is_sel = i == app.folder_preset_idx;
            let prefix = if is_sel { "  ▸ " } else { "    " };
            let st = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(175, 185, 200))
            };
            lines.push(Line::from(Span::styled(format!("{prefix}{label}"), st)));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  enter: открыть папку · ↑/↓: выбрать из списка · esc: закрыть (можно слушать youtube/радио)",
        dim,
    )));
    lines.push(Line::from(Span::styled(&rule, dim)));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), popup);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}
