mod daemon;

use earbar::{POPUP_ID, Settings, State, ctl};
use gio::glib::{Variant, prelude::*};
use gio::prelude::*;
use std::error::Error;
use std::fs::{self, File, TryLockError};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode, Stdio};
use std::thread;

const USAGE: &str = "\
Battery and noise control for Nothing and CMF earbuds

  earbar waybar [--anchor EDGE]   the Waybar module; prints a line per change
  earbar popup show|hide|toggle [--anchor EDGE]
  earbar anc MODE      off, transparency, high, mid, low, adaptive,
                       anc (last used strength) or toggle
  earbar json          current state
  earbar refresh       ask the buds for their levels
  earbar disconnect

EDGE is the screen edge the bar is on: top (default), bottom, left or right.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["waybar", ref opts @ ..] => match options(opts) {
            Some(edge) => waybar(edge),
            None => return usage(),
        },
        ["popup", verb @ ("show" | "hide" | "toggle"), ref opts @ ..] => match options(opts) {
            Some(edge) => {
                if verb != "hide" && !State::read().connected {
                    Err("not connected".into())
                } else {
                    popup(&[verb, edge, "0"])
                }
            }
            None => return usage(),
        },
        ["anc", mode] => ctl(&format!("anc {mode}")).map_err(Into::into),
        ["refresh"] | ["disconnect"] => ctl(args[0]).map_err(Into::into),
        ["json"] => {
            println!("{}", serde_json::to_string(&State::read()).expect("plain data"));
            Ok(())
        }
        _ => return usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("earbar: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// The screen edge to open on.
fn options<'a>(opts: &[&'a str]) -> Option<&'a str> {
    match opts {
        [] => Some("top"),
        ["--anchor", edge @ ("top" | "bottom" | "left" | "right")] => Some(edge),
        _ => None,
    }
}

/// Waybar runs the module once per monitor. The first copy is the daemon, the others repeat it.
fn waybar(edge: &str) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(earbar::run_dir())?;
    let lock = File::create(earbar::run_dir().join("lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(daemon::run(edge.into())?),
        Err(TryLockError::WouldBlock) => follow(lock),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn follow(lock: File) -> Result<(), Box<dyn Error>> {
    // the daemon is gone: leave, and Waybar's restart-interval brings back a new one
    thread::spawn(move || {
        let _ = lock.lock();
        std::process::exit(0);
    });
    let last = std::cell::RefCell::new(String::new());
    let show = move || {
        let line = daemon::waybar_line(&State::read(), &Settings::read());
        if *last.borrow() != line {
            daemon::print_line(&line);
            *last.borrow_mut() = line;
        }
    };
    let file = gio::File::for_path(earbar::state_file());
    let monitor = file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)?;
    show();
    monitor.connect_changed(move |_, _, _, _| show());
    gio::glib::MainLoop::new(None, false).run();
    Ok(())
}

/// Tell the popup process what to do, starting it if this is the first time.
/// This goes over D-Bus, because loading GTK just to pass it on would lag behind the pointer.
fn popup(args: &[&str]) -> Result<(), Box<dyn Error>> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let params = ("do", vec![args.to_variant()], std::collections::HashMap::<String, Variant>::new());
    let sent = bus.call_sync(
        Some(POPUP_ID),
        &format!("/{}", POPUP_ID.replace('.', "/")),
        "org.freedesktop.Application",
        "ActivateAction",
        Some(&params.to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2000,
        gio::Cancellable::NONE,
    );
    match sent {
        Ok(_) => return Ok(()),
        Err(e) if e.matches(gio::DBusError::ServiceUnknown) || e.matches(gio::DBusError::NameHasNoOwner) => {}
        Err(e) => return Err(e.into()),
    }
    if args[0] == "hide" {
        return Ok(());
    }
    let mut child = Command::new(std::env::current_exe()?.with_file_name("earbar-popup"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0) // Waybar kills the module's whole group
        .spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}
