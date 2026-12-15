//! The card. Started by `earbar popup` or by the daemon, then stays resident so it opens at once.
//! Arguments, also as the "do" action: show|hide|toggle|toast EDGE MILLISECONDS

use earbar::proto::Noise;
use earbar::{Icon, Level, POPUP_ID, Place, Settings, State, config_dir, ctl, data_dir, state_file};
use gtk4::glib::{self, ControlFlow, ExitCode, SourceId};
use gtk4::prelude::*;
use gtk4::{self as gtk, Align, Orientation, gdk, gio};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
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

/// One bud, the case, or a headphone: number, ten dots, name.
struct Cell {
    root: gtk::Box,
    number: gtk::Label,
    percent: gtk::Label,
    dots: [gtk::Label; 2],
    charging: gtk::Label,
    place: gtk::Label,
}

impl Cell {
    fn new(parent: &gtk::Box, key: &str, name: &str) -> Cell {
        let root = column("bud");
        root.set_hexpand(true);
        let picture = config_dir().join(format!("{key}.png"));
        if picture.exists() {
            let p = gtk::Picture::for_filename(picture);
            p.add_css_class("bud-img");
            p.set_size_request(46, 66);
            p.set_halign(Align::Center);
            // the window takes its natural size, so without this a big image would set it
            p.set_can_shrink(true);
            let clamp = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::External)
                .vscrollbar_policy(gtk::PolicyType::External)
                .max_content_height(66)
                .max_content_width(46)
                .min_content_height(66)
                .min_content_width(46)
                .halign(Align::Center)
                .child(&p)
                .build();
            root.append(&clamp);
        }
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
        Cell { root, number, percent, dots, charging, place }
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
    b.connect_clicked(move |_| command(&format!("anc {mode}")));
    parent.append(&b);
    b
}

fn command(msg: &str) {
    if let Err(e) = ctl(msg) {
        eprintln!("earbar: {e}");
    }
}

/// The page behind the cog.
struct SettingsPage {
    root: gtk::Box,
    icons: Vec<(Icon, gtk::Button)>,
    number: gtk::Switch,
    toast: gtk::Switch,
    warn: gtk::Switch,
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
        let photo = config_dir().join("right.png");
        let icons = Icon::ALL
            .into_iter()
            .filter(|i| *i != Icon::Photo || photo.exists())
            .map(|i| {
                let child: gtk::Widget = match i {
                    Icon::None => label("none", "none").upcast(),
                    _ => {
                        let file = match i {
                            Icon::Photo => photo.clone(),
                            _ => format!("{}/icons/{}.svg", data_dir(), i.name()).into(),
                        };
                        let image = gtk::Image::from_file(file);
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
        SettingsPage { root, icons, number, toast, warn }
    }

    fn refresh(&self) {
        let s = Settings::read();
        for (icon, button) in &self.icons {
            set_class(button, "on", *icon == s.icon);
        }
        self.number.set_active(s.number);
        self.number.set_sensitive(s.icon != Icon::None); // the number is all there is then
        self.toast.set_active(s.toast);
        self.warn.set_active(s.warn);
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
        off.connect_clicked(|_| command("disconnect"));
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
            window, revealer, panel, main, settings, cog, corners, title, status, spinner, left, right, case, single, noise, modes,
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
