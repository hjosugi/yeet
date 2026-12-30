// Release builds use the Windows GUI subsystem so launching Yeet (Explorer,
// installer shortcut, tray) does not open an empty console window.
// `attach_parent_console` restores terminal output; debug builds keep a console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod diagnostics;
mod platform;
mod services;
mod ui;

use gio::ApplicationFlags;
use gio::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use ui::Ui;

const APP_ID: &str = "io.github.hjosugi.Yeet";
const HELP: &str = "Usage: yeet [OPTIONS] [FILE...]\n\n\
Native drag-and-drop shelf for Wayland and Windows.\n\n\
Options:\n  --toggle   Show or hide the shelf\n  --clear    Remove unpinned items from the shelf\n  --hidden   Start without showing the shelf\n  --help     Show this help\n  --version  Show the version\n\n\
Environment:\n  YEET_BACKEND  Force the shelf backend: layer-shell, x11, extension, plain\n  YEET_DEBUG    Trace desktop-portal integration on stderr\n";

fn main() -> glib::ExitCode {
    // Before anything else, so a failure on the way to the first window has
    // somewhere to be recorded.
    let log = diagnostics::install();
    platform::attach_parent_console();
    // Must precede every GTK call: the shelf backend decides which GDK backend
    // the process talks to, and `GDK_BACKEND` is only read when the display is
    // opened.
    platform::prepare_backend();
    let local_arguments: Vec<_> = std::env::args_os().collect();
    if local_arguments.iter().any(|argument| argument == "--help") {
        print!("{HELP}");
        // Named here because a start-up failure is exactly the case where the
        // message on stderr never reaches anyone.
        if let Some(log) = log.as_ref() {
            println!("Start-up failures are recorded in\n  {}", log.display());
        }
        return glib::ExitCode::SUCCESS;
    }
    if local_arguments
        .iter()
        .any(|argument| argument == "--version")
    {
        println!("Yeet {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }

    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let ui: Rc<RefCell<Option<Rc<Ui>>>> = Rc::new(RefCell::new(None));

    {
        let ui = ui.clone();
        app.connect_activate(move |app| {
            if ui.borrow().is_none() {
                *ui.borrow_mut() = Some(Ui::new(app));
            }
        });
    }
    {
        let ui = ui.clone();
        app.connect_command_line(move |app, command| {
            let arguments = command.arguments();
            app.activate();
            let cwd = command.cwd().unwrap_or_else(|| PathBuf::from("."));
            let mut toggle = false;
            let mut clear = false;
            let mut hidden = false;
            let mut paths = Vec::new();
            for argument in arguments.iter().skip(1) {
                if argument == "--toggle" {
                    toggle = true;
                } else if argument == "--clear" {
                    clear = true;
                } else if argument == "--hidden" {
                    hidden = true;
                } else if !argument.to_string_lossy().starts_with('-') {
                    let path = PathBuf::from(argument);
                    paths.push(if path.is_absolute() {
                        path
                    } else {
                        cwd.join(path)
                    });
                }
            }
            if let Some(ui) = ui.borrow().as_ref() {
                ui.handle_arguments(&paths, toggle, clear, hidden);
            }
            glib::ExitCode::SUCCESS
        });
    }

    let code = app.run();
    if code != glib::ExitCode::SUCCESS {
        diagnostics::record_startup_failure(log.as_deref(), code.get());
    }
    code
}
