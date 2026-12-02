mod app;
mod config;
mod core;
mod logging;
mod ui;

use app::App;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use crossterm::{cursor::Show, execute};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use ui::terminal_graphics::{GraphicsProtocol, probe};

#[derive(Default)]
struct TerminalSession {
    protocol: GraphicsProtocol,
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        if std::thread::panicking() {
            let _ = ui::terminal_graphics::erase_all(self.protocol, &mut stdout);
        }
        let _ = execute!(
            stdout,
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen,
            Show
        );
        let _ = disable_raw_mode();
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    logging::init();
    let cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let mut app = match App::new(cli_paths) {
        Ok(app) => app,
        Err(error) => {
            logging::error("startup", &error);
            return Err(io::Error::other(error).into());
        }
    };
    logging::info("интерфейс запущен");

    enable_raw_mode()?;
    let mut session = TerminalSession::default();
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let (caps, replay) = probe(&mut stdout);
    session.protocol = caps.protocol();
    logging::info(format!(
        "графика: {} · ячейка {:?}",
        caps.description(),
        caps.cell_size()
    ));
    app.graphics.set_caps(caps);
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut replay = replay.into_iter();

    // 40 fps while something actually moves; gestures and modal screens stay
    // at their own budgets. Idle playback costs almost nothing.
    const ANIMATED_BUDGET: Duration = Duration::from_millis(25);
    const MODAL_BUDGET: Duration = Duration::from_millis(100);
    const IDLE_BUDGET: Duration = Duration::from_millis(150);
    let mut last_tick = Instant::now();
    let mut last_slow_log = Instant::now() - Duration::from_secs(60);

    let res = (|| -> io::Result<()> {
        while !app.should_quit {
            let now = Instant::now();
            let dt = now.duration_since(last_tick).as_secs_f32().min(0.1);
            last_tick = now;

            app.tick(dt);
            terminal.draw(|f| ui::draw(f, &mut app))?;
            if app.graphics.prepare_output(terminal.backend_mut())? {
                terminal.clear()?;
                terminal.draw(|f| ui::draw(f, &mut app))?;
            }
            app.graphics.present(terminal.backend_mut())?;
            for event in replay.by_ref() {
                ui::input::handle_event(&mut app, event);
                if app.should_quit {
                    return Ok(());
                }
            }

            let frame_time = now.elapsed();
            if frame_time >= Duration::from_millis(120)
                && last_slow_log.elapsed() >= Duration::from_secs(10)
            {
                last_slow_log = Instant::now();
                logging::warn(format!(
                    "медленный кадр: {} мс · {}",
                    frame_time.as_millis(),
                    app.graphics.caps().description()
                ));
            }
            let budget = if app.has_modal() {
                MODAL_BUDGET
            } else if app.wants_animation() {
                ANIMATED_BUDGET
            } else {
                IDLE_BUDGET
            };
            let timeout = budget.saturating_sub(frame_time);
            if event::poll(timeout)? {
                let evt = event::read()?;
                ui::input::handle_event(&mut app, evt);
                // Drain any queued input events in the same frame
                while event::poll(Duration::ZERO)? {
                    let next = event::read()?;
                    ui::input::handle_event(&mut app, next);
                    if app.should_quit {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();

    if let Err(error) = &res {
        logging::error("ui-loop", error.to_string());
    } else {
        logging::info("выход: приложение закрыто");
    }
    let cleanup = app.graphics.cleanup(terminal.backend_mut());
    if res.is_err() || cleanup.is_err() {
        let _ = ui::terminal_graphics::erase_all(session.protocol, terminal.backend_mut());
    }
    drop(session);
    let config_error = app.shutdown();
    if let Some(error) = config_error {
        logging::error("config", error);
        eprintln!("{error}");
    }
    if let Err(error) = &cleanup {
        logging::error("graphics-cleanup", error.to_string());
    }
    logging::info("завершение работы");
    res?;
    cleanup?;
    Ok(())
}
