//! The card. Started by `earbar popup` or by the daemon, then stays resident so it opens at once.
//! Arguments, also as the "do" action: show|hide|toggle|toast EDGE MILLISECONDS

use earbar::proto::Noise;
use earbar::{Icon, Level, POPUP_ID, Place, Settings, State, config_dir, ctl, data_dir, models, state_file};
use gtk4::glib::{self, ControlFlow, ExitCode, SourceId};
use gtk4::prelude::*;
use gtk4::{self as gtk, Align, Orientation, gdk, gdk_pixbuf, gio};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

const EDGES: [(&str, Edge, gtk::RevealerTransitionType); 4] = [
    ("top", Edge::Top, gtk::RevealerTransitionType::SlideDown),
    ("bottom", Edge::Bottom, gtk::RevealerTransitionType::SlideUp),
    ("left", Edge::Left, gtk::RevealerTransitionType::SlideRight),
    ("right", Edge::Right, gtk::RevealerTransitionType::SlideLeft),
];

fn main() -> ExitCode {
    let app = gtk::Application::builder()
        .application_id(POPUP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let ui: Rc<RefCell<Option<Rc<Popup>>>> = Rc::default();

    let slot = ui.clone();
    app.connect_startup(move |app| {
        let popup = Popup::new(app);
        let action = gio::SimpleAction::new("do", Some(&Vec::<String>::static_variant_type()));
        let p = popup.clone();
        action.connect_activate(move |_, v| {
            if let Some(args) = v.and_then(|v| v.get::<Vec<String>>()) {
                p.run(&args);
            }
        });
        app.add_action(&action);
        slot.replace(Some(popup));
    });
    app.connect_command_line(move |_, cl| {
        let args: Vec<String> = cl.arguments().iter().skip(1).map(|a| a.to_string_lossy().into()).collect();
        if let Some(p) = &*ui.borrow() {
            p.run(&args);
        }
        ExitCode::SUCCESS
    });
    let _resident = app.hold();
    app.run()
}

fn label(class: &str, text: &str) -> gtk::Label {
    gtk::Label::builder().css_classes([class]).label(text).build()
}

fn row(class: &str, spacing: i32) -> gtk::Box {
    gtk::Box::builder().css_classes([class]).spacing(spacing).build()
}

fn column(class: &str) -> gtk::Box {
    gtk::Box::builder().css_classes([class]).orientation(Orientation::Vertical).build()
}

fn set_class(w: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on { w.add_css_class(class) } else { w.remove_css_class(class) }
}

// ── pictures ──
// Nothing's own product images, so they aren't part of earbar: they are fetched from ear (web)
// when the user asks for them. Pinned to a commit, so the names keep matching models.rs.

const SOURCE: &str =
    "https://raw.githubusercontent.com/radiance-project/ear-web/108c85457722f10475873f84425964cc0414bd1f/res/assets";

fn pictures_dir(set: &str) -> PathBuf {
    glib::user_data_dir().join("earbar").join(set)
}

/// The user's own picture, or the downloaded one.
fn picture(key: &str, set: &str) -> Option<PathBuf> {
    let file = format!("{key}.png");
    let own = config_dir().join(&file);
    let downloaded = pictures_dir(set).join(&file);
    if own.exists() {
        Some(own)
    } else {
        Some(downloaded).filter(|p| !set.is_empty() && p.exists())
    }
}

/// The picture behind the bar's photo icon. Waybar's CSS names the file, so it has a fixed place.
fn bar_photo() -> Option<PathBuf> {
    Some(config_dir().join("photo.png")).filter(|p| p.exists())
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

fn download(set: &str) -> Result<(), Failure> {
    let dir = pictures_dir(set);
    let part = dir.with_extension("part");
    let result = fetch(set, &dir, &part);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(part);
    }
    result
}

fn fetch(set: &str, dir: &Path, part: &Path) -> Result<(), Failure> {
    std::fs::create_dir_all(part)?;
    let mut last = PathBuf::new();
    for (key, name) in models::pictures(set) {
        let raw = part.join("download");
        let curl = Command::new("curl")
            .args(["--fail", "--silent", "--show-error", "--proto", "=https"])
            .args(["--max-time", "60", "--max-filesize", "5000000", "--output"])
            .arg(&raw)
            .arg(format!("{SOURCE}/{set}_{name}.webp"))
            .output()?;
        if !curl.status.success() {
            return Err(String::from_utf8_lossy(&curl.stderr).trim().into());
        }
        let file = part.join(format!("{key}.png"));
        trim(&raw)?.savev(&file, "png", &[])?;
        std::fs::remove_file(raw)?;
        if *key != "case" {
            last = dir.join(format!("{key}.png"));
        }
    }
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::rename(part, dir)?;
    std::fs::create_dir_all(config_dir())?;
    if bar_photo().is_none() {
        std::fs::copy(last, config_dir().join("photo.png"))?; // never over the user's own
    }
    Ok(())
}

/// Cut off the transparent border and shrink to what the card needs on a 3x screen.
fn trim(file: &Path) -> Result<gdk_pixbuf::Pixbuf, Failure> {
    let p = gdk_pixbuf::Pixbuf::from_file(file)?.add_alpha(false, 0, 0, 0)?;
    let (w, h, stride) = (p.width() as usize, p.height() as usize, p.rowstride() as usize);
    let bytes = p.read_pixel_bytes();
    let solid = |x: usize, y: usize| bytes[y * stride + x * 4 + 3] > 8;
    let rows: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| solid(x, y))).collect();
    let cols: Vec<usize> = (0..w).filter(|&x| (0..h).any(|y| solid(x, y))).collect();
    let (Some(&x), Some(&y)) = (cols.first(), rows.first()) else { return Ok(p) };
    let (w, h) = (cols[cols.len() - 1] - x + 1, rows[rows.len() - 1] - y + 1);
    let scale = (138.0 / w as f64).min(198.0 / h as f64).min(1.0);
    let to = |n: usize| ((n as f64 * scale) as i32).max(1);
    let cut = p.new_subpixbuf(x as i32, y as i32, w as i32, h as i32);
    Ok(cut.scale_simple(to(w), to(h), gdk_pixbuf::InterpType::Hyper).unwrap_or(cut))
}

/// One bud, the case, or a headphone: number, ten dots, name.
struct Cell {
    root: gtk::Box,
    key: &'static str,
    image: gtk::Picture,
    frame: gtk::ScrolledWindow,
    shown: RefCell<Option<PathBuf>>,
    number: gtk::Label,
    percent: gtk::Label,
    dots: [gtk::Label; 2],
    charging: gtk::Label,
    place: gtk::Label,
}

impl Cell {
    fn new(parent: &gtk::Box, key: &'static str, name: &str) -> Cell {
        let root = column("bud");
        root.set_hexpand(true);
        let image = gtk::Picture::new();
        image.add_css_class("bud-img");
        image.set_size_request(46, 66);
        // the window takes its natural size, so without this a big image would set it
        let frame = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::External)
            .max_content_height(66)
            .max_content_width(46)
            .min_content_height(66)
            .min_content_width(46)
            .halign(Align::Center)
            .child(&image)
            .visible(false)
            .build();
        root.append(&frame);
        let figure = row("figure", 0);
        figure.set_vexpand(true); // with the same below, centres a card without a picture
        figure.set_valign(Align::End);
        figure.set_halign(Align::Center);
        let number = label("bud-num", "");
        let percent = label("bud-pct", "%");
        percent.set_valign(Align::Start);
        figure.append(&number);
        figure.append(&percent);
        let meter = row("bud-dots", 0);
        meter.set_halign(Align::Center);
        let dots = [label("dot-on", ""), label("dot-off", "")];
        dots.iter().for_each(|d| meter.append(d));
        let foot = row("foot", 5);
        foot.set_halign(Align::Center);
        let charging = label("bud-chg", "●");
        foot.append(&charging);
        foot.append(&label("bud-name", name));
        let place = label("bud-where", "");
        place.set_vexpand(true);
        place.set_valign(Align::Start);
        root.append(&figure);
        root.append(&meter);
        root.append(&foot);
        root.append(&place);
        parent.append(&root);
        Cell { root, key, image, frame, shown: RefCell::default(), number, percent, dots, charging, place }
    }

    fn set_picture(&self, set: &str) {
        let file = picture(self.key, set);
        if *self.shown.borrow() != file {
            self.image.set_filename(file.as_ref());
            self.frame.set_visible(file.is_some());
            self.shown.replace(file);
        }
    }

    fn set(&self, level: Option<Level>, place: Option<Place>) {
        let n = level.map_or(0, |l| l.level);
        self.number.set_label(&level.map_or("--".into(), |l| l.level.to_string()));
        self.percent.set_visible(level.is_some());
        let on = (n as usize + 5) / 10;
        self.dots[0].set_label(&"●".repeat(on));
        self.dots[1].set_label(&"●".repeat(10 - on));
        self.dots[0].set_visible(on > 0);
        self.dots[1].set_visible(on < 10);
        self.charging.set_visible(level.is_some_and(|l| l.charging));
        self.place.set_label(match place {
            Some(Place::Ear) => "in ear",
            Some(Place::Case) => "in case",
            _ => " ",
        });
        set_class(&self.root, "gone", level.is_none());
        set_class(&self.root, "stale", level.is_some_and(|l| !l.fresh));
        set_class(&self.root, "charging", level.is_some_and(|l| l.charging));
        let live = level.is_some_and(|l| l.fresh);
        set_class(&self.root, "critical", live && n <= 10);
        set_class(&self.root, "low", live && n > 10 && n <= 20);
    }
}

fn noise_button(parent: &gtk::Box, class: &str, mode: &'static str, child: &impl IsA<gtk::Widget>) -> gtk::Button {
    let b = gtk::Button::builder().css_classes([class]).child(child).hexpand(true).build();
    b.set_cursor_from_name(Some("pointer"));
    b.connect_clicked(move |_| command_in_background(format!("anc {mode}")));
    parent.append(&b);
    b
}

fn command(msg: &str) {
    if let Err(e) = ctl(msg) {
        eprintln!("earbar: {e}");
    }
}

/// For commands that wait on the buds, which would freeze the card.
fn command_in_background(msg: String) {
    gio::spawn_blocking(move || command(&msg));
}

/// The page behind the cog.
struct SettingsPage {
    root: gtk::Box,
    icons: Vec<(Icon, gtk::Button)>,
    photo: gtk::Image,
    pictures: gtk::Box,
    get: gtk::Button,
    number: gtk::Switch,
    toast: gtk::Switch,
    warn: gtk::Switch,
    case_middle: gtk::Switch,
}

impl SettingsPage {
    fn new() -> SettingsPage {
        let root = column("settings");
        let section = |text| {
            let l = label("section", text);
            l.set_xalign(0.0);
            root.append(&l);
        };
        section("BAR ICON");
        let grid = row("icons", 4);
        grid.set_homogeneous(true);
        let photo = gtk::Image::builder().pixel_size(22).build();
        let icons = Icon::ALL
            .into_iter()
            .map(|i| {
                let child: gtk::Widget = match i {
                    Icon::None => label("none", "none").upcast(),
                    Icon::Photo => photo.clone().upcast(),
                    _ => {
                        let image = gtk::Image::from_file(format!("{}/icons/{}.svg", data_dir(), i.name()));
                        image.set_pixel_size(22);
                        image.upcast()
                    }
                };
                let b = gtk::Button::builder().css_classes(["lvl"]).child(&child).tooltip_text(i.name()).build();
                b.update_property(&[gtk::accessible::Property::Label(i.name())]);
                b.set_cursor_from_name(Some("pointer"));
                grid.append(&b);
                (i, b)
            })
            .collect::<Vec<_>>();
        root.append(&grid);
        section("OPTIONS");
        let switch = |text: &str, key: &'static str, now: fn(&Settings) -> bool| {
            let line = row("option", 8);
            let l = gtk::Label::builder().label(text).xalign(0.0).hexpand(true).build();
            let s = gtk::Switch::builder().valign(Align::Center).build();
            s.set_cursor_from_name(Some("pointer"));
            s.update_property(&[gtk::accessible::Property::Label(text)]);
            s.connect_active_notify(move |s| {
                // refresh() moves the switch too
                if s.is_active() != now(&Settings::read()) {
                    command(&format!("set {key} {}", s.is_active()));
                }
            });
            line.append(&l);
            line.append(&s);
            root.append(&line);
            s
        };
        let number = switch("Battery number in the bar", "number", |s| s.number);
        let toast = switch("Open this card on connect", "toast", |s| s.toast);
        let warn = switch("Warn at 20% battery", "warn", |s| s.warn);
        let case_middle = switch("Case between the buds", "case_middle", |s| s.case_middle);

        let pictures = column("pictures");
        let line = row("option", 8);
        let text = gtk::Label::builder().label("Pictures of your device").xalign(0.0).hexpand(true).build();
        let get = gtk::Button::builder().css_classes(["lvl"]).label("GET").valign(Align::Center).build();
        get.set_cursor_from_name(Some("pointer"));
        line.append(&text);
        line.append(&get);
        pictures.append(&line);
        let note = label("note", "Nothing's images, from the ear (web) project");
        note.set_xalign(0.0);
        pictures.append(&note);
        root.append(&pictures);
        SettingsPage { root, icons, photo, pictures, get, number, toast, warn, case_middle }
    }

    fn refresh(&self) {
        let s = Settings::read();
        for (icon, button) in &self.icons {
            set_class(button, "on", *icon == s.icon);
            if *icon == Icon::Photo {
                let file = bar_photo();
                button.set_visible(file.is_some());
                self.photo.set_from_file(file);
            }
        }
        let set = State::read().pictures;
        let done = !set.is_empty() && pictures_dir(&set).exists();
        self.pictures.set_visible(!set.is_empty());
        self.get.set_label(if done { "DONE" } else { "GET" });
        self.get.set_sensitive(!done);
        self.number.set_active(s.number);
        self.number.set_sensitive(s.icon != Icon::None); // the number is all there is then
        self.toast.set_active(s.toast);
        self.warn.set_active(s.warn);
        self.case_middle.set_active(s.case_middle);
    }
}

struct Popup {
    window: gtk::ApplicationWindow,
    revealer: gtk::Revealer,
    panel: gtk::Box,
    main: gtk::Box,
    settings: SettingsPage,
    cog: gtk::Button,
    corners: [gtk::Box; 2],
    title: gtk::Label,
    status: gtk::Label,
    spinner: gtk::Spinner,
    buds: gtk::Box,
    left: Cell,
    right: Cell,
    case: Cell,
    single: Cell,
    noise: gtk::Box,
    modes: [gtk::Button; 3],
    strength_row: gtk::Revealer,
    strengths: Vec<(Noise, gtk::Button)>,
    firmware: gtk::Label,
    /// Closes a toast. Unset once the popup is opened on purpose.
    timer: RefCell<Option<SourceId>>,
    _monitor: gio::FileMonitor,
}

impl Popup {
    fn new(app: &gtk::Application) -> Rc<Popup> {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("../../style.css"));
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().expect("a display, GTK started"),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        let panel = column("panel");
        let head = row("head", 6);
        let title = label("title", "");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let status = label("status", "");
        let spinner = gtk::Spinner::new();
        let off = gtk::Button::builder()
            .css_classes(["icon-btn"])
            .label("\u{f00b2}")
            .tooltip_text("Disconnect")
            .build();
        off.set_cursor_from_name(Some("pointer"));
        off.connect_clicked(|_| command_in_background("disconnect".into()));
        head.append(&title);
        head.append(&status);
        head.append(&spinner);
        head.append(&off);
        panel.append(&head);
        let main = column("main");
        panel.append(&main);

        let buds = row("buds", 8);
        buds.set_homogeneous(true);
        let left = Cell::new(&buds, "left", "LEFT");
        let right = Cell::new(&buds, "right", "RIGHT");
        let case = Cell::new(&buds, "case", "CASE");
        let single = Cell::new(&buds, "single", "BATTERY");
        main.append(&buds);

        let noise = column("noise");
        let section = label("section", "NOISE CONTROL");
        section.set_xalign(0.0);
        noise.append(&section);
        let mode_row = row("seg", 6);
        mode_row.set_homogeneous(true);
        let modes = [("anc", "\u{f02cb}", "anc"), ("transparency", "\u{f07c5}", "transparent"), ("off", "\u{f00ad}", "off")]
            .map(|(mode, icon, text)| {
                let c = gtk::Box::new(Orientation::Vertical, 3);
                c.append(&label("seg-ico", icon));
                c.append(&gtk::Label::new(Some(text)));
                noise_button(&mode_row, "segb", mode, &c)
            });
        noise.append(&mode_row);
        let levels = row("levels", 4);
        levels.set_homogeneous(true);
        let strengths = Noise::ALL
            .into_iter()
            .filter(|m| m.cancels())
            .map(|m| (m, noise_button(&levels, "lvl", m.name(), &gtk::Label::new(Some(&m.name().to_uppercase())))))
            .collect();
        let strength_row = gtk::Revealer::builder().transition_duration(160).child(&levels).build();
        noise.append(&strength_row);
        main.append(&noise);
        let settings = SettingsPage::new();
        settings.root.set_visible(false);
        panel.append(&settings.root);

        let foot = row("foot", 0);
        let firmware = label("fw", "");
        firmware.set_xalign(0.0);
        firmware.set_hexpand(true);
        let cog = gtk::Button::builder()
            .css_classes(["icon-btn"])
            .label("\u{f0493}")
            .tooltip_text("Settings")
            .build();
        cog.set_cursor_from_name(Some("pointer"));
        foot.append(&firmware);
        foot.append(&cog);
        panel.append(&foot);

        // on a left or right bar the panel grows out of it, with concave corners
        let corners = [row("fillet", 0), row("fillet", 0)];
        corners[0].add_css_class("upper");
        corners[1].add_css_class("lower");
        let outer = gtk::Box::new(Orientation::Vertical, 0);
        outer.append(&corners[0]);
        outer.append(&panel);
        outer.append(&corners[1]);
        let revealer = gtk::Revealer::builder().transition_duration(160).child(&outer).build();

        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .css_classes(["earbar"])
            .resizable(false)
            .child(&revealer)
            .build();
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some("earbar"));

        let monitor = gio::File::for_path(state_file())
            .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .expect("inotify");
        let p = Rc::new(Popup {
            window, revealer, panel, main, settings, cog, corners, title, status, spinner, buds, left, right, case, single, noise, modes,
            strength_row, strengths, firmware,
            timer: RefCell::default(),
            _monitor: monitor.clone(),
        });

        let weak = Rc::downgrade(&p);
        p.cog.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.open_settings(p.main.is_visible());
            }
        });
        for (icon, button) in &p.settings.icons {
            let (icon, weak) = (*icon, Rc::downgrade(&p));
            button.connect_clicked(move |_| {
                command(&format!("set icon {}", icon.name()));
                if let Some(p) = weak.upgrade() {
                    p.settings.refresh();
                }
            });
        }
        let weak = Rc::downgrade(&p);
        p.settings.get.connect_clicked(move |b| {
            b.set_sensitive(false);
            b.set_label("LOADING");
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                let set = State::read().pictures;
                let result = gio::spawn_blocking(move || download(&set)).await;
                let Some(p) = weak.upgrade() else { return };
                p.settings.refresh();
                p.update();
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        eprintln!("earbar: pictures: {e}");
                        p.settings.get.set_label("RETRY");
                    }
                    Err(_) => p.settings.get.set_label("RETRY"),
                }
            });
        });
        let weak = Rc::downgrade(&p);
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(p) = weak.upgrade() {
                p.update();
            }
        });
        let window = p.window.downgrade();
        p.revealer.connect_child_revealed_notify(move |r| {
            if let (false, Some(w)) = (r.reveals_child() || r.is_child_revealed(), window.upgrade()) {
                w.set_visible(false);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&p);
        keys.connect_key_pressed(move |_, key, _, _| {
            if let (gdk::Key::Escape, Some(p)) = (key, weak.upgrade()) {
                p.hide();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        p.window.add_controller(keys);
        // pointing at a toast keeps it up until the pointer leaves
        let pointer = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&p);
        pointer.connect_contains_pointer_notify(move |c| {
            if let Some(p) = weak.upgrade()
                && p.timer.borrow().is_some()
            {
                p.close_after(if c.contains_pointer() { 3_600_000 } else { 800 });
            }
        });
        p.window.add_controller(pointer);
        p
    }

    fn run(self: &Rc<Self>, args: &[String]) {
        let [verb, edge, ms] = args else { return };
        let open = self.revealer.reveals_child();
        match (verb.as_str(), open) {
            ("hide", _) | ("toggle", true) => self.hide(),
            ("toast", true) => {}
            ("toast", false) => {
                self.show(edge, KeyboardMode::None);
                self.close_after(ms.parse().unwrap_or(3500));
            }
            // only a click may take the keyboard, not the pointer passing by
            ("toggle", false) => self.show(edge, KeyboardMode::OnDemand),
            ("show", true) => self.cancel_timer(),
            ("show", false) => self.show(edge, KeyboardMode::None),
            _ => {}
        }
    }

    fn show(&self, edge: &str, keyboard: KeyboardMode) {
        self.cancel_timer();
        for (name, e, slide) in EDGES {
            self.window.set_anchor(e, name == edge);
            set_class(&self.window, name, name == edge);
            if name == edge {
                self.revealer.set_transition_type(slide);
            }
        }
        for c in &self.corners {
            c.set_visible(matches!(edge, "left" | "right"));
            c.set_halign(if edge == "right" { Align::End } else { Align::Start });
        }
        self.window.set_keyboard_mode(keyboard);
        self.open_settings(false);
        self.update();
        if !State::read().connected {
            return;
        }
        self.window.present();
        self.revealer.set_reveal_child(true);
        // fresh levels, without holding up the animation
        gio::spawn_blocking(|| ctl("refresh"));
    }

    fn open_settings(&self, open: bool) {
        // never smaller than the other page: the pointer would end up outside the card
        self.settings.root.set_size_request(-1, if open { self.main.height() } else { -1 });
        self.settings.refresh();
        self.main.set_visible(!open);
        self.settings.root.set_visible(open);
        set_class(&self.cog, "on", open);
    }

    fn hide(&self) {
        self.cancel_timer();
        self.revealer.set_reveal_child(false);
    }

    fn cancel_timer(&self) {
        if let Some(t) = self.timer.take() {
            t.remove();
        }
    }

    fn close_after(self: &Rc<Self>, ms: u64) {
        self.cancel_timer();
        let p = self.clone();
        let id = glib::timeout_add_local(Duration::from_millis(ms), move || {
            p.timer.take();
            p.hide();
            ControlFlow::Break
        });
        self.timer.replace(Some(id));
    }

    fn update(&self) {
        let s = State::read();
        if !s.connected {
            return self.hide();
        }
        self.title.set_label(&s.name.to_uppercase());
        self.title.set_tooltip_text(Some(&s.name));
        // a long name needs the room; the spinner still tells the two apart
        self.status.set_visible(s.name.chars().count() <= 18);
        self.status.set_label(if s.linking { "CONNECTING" } else { "CONNECTED" });
        self.spinner.set_visible(s.linking);
        self.spinner.set_spinning(s.linking);

        // without the buds' own channel there is only BlueZ's single figure
        let single = if s.proto {
            s.single
        } else {
            s.level.map(|level| Level { level, charging: false, fresh: true })
        };
        let one = single.is_some();
        self.left.set(s.left, s.left_place);
        self.right.set(s.right, s.right_place);
        self.case.set(s.case, None);
        self.single.set(single, None);
        self.left.root.set_visible(!one);
        self.right.root.set_visible(!one);
        self.case.root.set_visible(!one && s.case.is_some()); // some buds rarely report it
        self.single.root.set_visible(one);
        let before_case = if Settings::read().case_middle { &self.left } else { &self.right };
        self.buds.reorder_child_after(&self.case.root, Some(&before_case.root));

        for cell in [&self.left, &self.right, &self.case, &self.single] {
            cell.set_picture(&s.pictures);
        }

        let cancelling = s.noise.is_some_and(Noise::cancels);
        let strengths = s.modes.iter().filter(|m| m.cancels()).count();
        self.noise.set_visible(s.proto && !s.modes.is_empty());
        let [anc, transparent, off] = &self.modes;
        transparent.set_visible(s.modes.contains(&Noise::Transparency));
        set_class(anc, "on", cancelling);
        set_class(transparent, "on", s.noise == Some(Noise::Transparency));
        set_class(off, "on", s.noise == Some(Noise::Off));
        self.strength_row.set_reveal_child(cancelling && strengths > 1);
        for (mode, button) in &self.strengths {
            button.set_visible(s.modes.contains(mode));
            set_class(button, "on", s.noise == Some(*mode));
        }
        self.firmware.set_label(&if s.firmware.is_empty() { String::new() } else { format!("FW {}", s.firmware) });
        self.panel.queue_resize();
    }
}
