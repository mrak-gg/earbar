//! Follows the buds and publishes their state for Waybar and the popup.
//!
//! Connect/disconnect comes from BlueZ over D-Bus, without polling. Levels and the noise mode
//! come from Nothing's own channel, which also pushes changes as they happen.

use earbar::proto::{self, Noise};
use earbar::{Icon, Level, Place, Settings, State, bt, models};
use gio::glib::{self, Variant, prelude::*};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const NOTHING_VENDOR: &str = "v02B0"; // Nothing's Bluetooth company id
const BATTERY_POLL: Duration = Duration::from_secs(60); // safety net, the buds push changes
const TOAST_MS: &str = "3500";

type Props = HashMap<String, Variant>;

#[derive(Default)]
struct Inner {
    state: State,
    path: Option<String>,
    mac: String,
    sock: Option<Arc<File>>,
    /// Bumped on every (dis)connect, so threads of an earlier connection stop.
    session: u64,
    last_line: String,
    /// The low battery warning was shown for this connection.
    warned: bool,
    /// Fast Pair reports the case, so its absence from a battery message means nothing.
    case_by_fast_pair: bool,
}

pub struct Daemon {
    inner: Mutex<Inner>,
    bus: gio::DBusConnection,
    /// Popup edge for the card shown on connect.
    edge: String,
}

pub fn run(edge: String) -> Result<(), glib::Error> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)?;
    let d = Arc::new(Daemon { inner: Mutex::default(), bus: bus.clone(), edge });
    d.publish(&mut d.lock());

    let me = d.clone();
    let _signals = bus.subscribe_to_signal(
        Some("org.bluez"),
        Some("org.freedesktop.DBus.Properties"),
        Some("PropertiesChanged"),
        None,
        None,
        gio::DBusSignalFlags::NONE,
        move |s| me.on_signal(s.object_path, s.parameters),
    );
    // bluetoothd restarting: forget everything, then look again
    let (up, down) = (d.clone(), d.clone());
    gio::bus_watch_name_on_connection(
        &bus,
        "org.bluez",
        gio::BusNameWatcherFlags::NONE,
        move |_, _, _| up.scan(),
        move |_, _| down.disconnected(),
    );
    thread::spawn(move || {
        if let Err(e) = d.serve() {
            eprintln!("earbar: control socket: {e}");
        }
    });
    glib::MainLoop::new(None, false).run();
    Ok(())
}

/// What Waybar's custom module reads. Empty text hides it.
pub fn waybar_line(s: &State, set: &Settings) -> String {
    if !s.connected {
        return r#"{"text":"","class":"off"}"#.into();
    }
    let icon = format!("icon-{}", set.icon.name());
    let mut class = vec!["on", &icon];
    match s.level {
        Some(..=10) => class.push("critical"),
        Some(..=20) => class.push("low"),
        _ => {}
    }
    if s.charging {
        class.push("charging");
    }
    match s.noise {
        Some(Noise::Transparency) => class.push("transparency"),
        Some(n) if n.cancels() => class.push("anc"),
        _ => {}
    }
    // a space, because empty text hides the module; and something has to be left to show
    let number = set.number || set.icon == Icon::None;
    if !number {
        class.push("no-number");
    }
    let tip: Vec<String> = [("L", s.left), ("R", s.right), ("Case", s.case), ("Battery", s.single)]
        .into_iter()
        .filter_map(|(k, l)| Some(format!("{k} {}%", l?.level)))
        .chain(s.noise.map(|n| n.name().to_string()))
        .collect();
    serde_json::json!({
        "text": if number { s.level.map_or("··".into(), |l| l.to_string()) } else { " ".into() },
        "percentage": s.level.unwrap_or(0),
        "alt": s.noise.map_or("", Noise::name),
        "class": class,
        "tooltip": tip.join("  "),
    })
    .to_string()
}

pub fn print_line(line: &str) {
    // Waybar is gone
    if writeln!(io::stdout(), "{line}").is_err() {
        std::process::exit(0);
    }
}

fn is_ours(p: &Props) -> bool {
    let text = |k: &str| p.get(k).and_then(|v| v.get::<String>()).unwrap_or_default();
    let uuids = p.get("UUIDs").and_then(|v| v.get::<Vec<String>>()).unwrap_or_default();
    let nothing = text("Modalias").contains(NOTHING_VENDOR)
        || ["Ear (", "Nothing ", "CMF "].iter().any(|n| text("Name").starts_with(n));
    // Nothing makes phones and watches too
    uuids.iter().any(|u| u.eq_ignore_ascii_case(bt::SERVICE_UUID)) || (nothing && text("Icon").starts_with("audio-"))
}

impl Daemon {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn publish(&self, i: &mut Inner) {
        let file = earbar::state_file();
        let tmp = file.with_extension("tmp");
        let json = serde_json::to_vec(&i.state).expect("plain data");
        if let Err(e) = fs::write(&tmp, json).and_then(|_| fs::rename(&tmp, &file)) {
            eprintln!("earbar: {}: {e}", file.display());
        }
        let line = waybar_line(&i.state, &Settings::read());
        if line != i.last_line {
            print_line(&line);
            i.last_line = line;
        }
    }

    /// Change the state, unless `session` has ended. Says whether it is still going.
    fn update(&self, session: u64, f: impl FnOnce(&mut State)) -> bool {
        let mut i = self.lock();
        if i.session != session {
            return false;
        }
        let before = i.state.clone();
        f(&mut i.state);
        i.state.summarise();
        if i.state != before {
            self.publish(&mut i);
        }
        let low = i.state.level.filter(|l| *l <= 20 && !i.state.charging && !i.warned);
        if let Some(level) = low.filter(|_| Settings::read().warn) {
            i.warned = true;
            let name = i.state.name.clone();
            thread::spawn(move || notify(&name, level));
        }
        true
    }

    // ── BlueZ ──

    fn bluez(&self, path: &str, iface: &str, method: &str, args: Option<&Variant>) -> Option<Variant> {
        self.bus
            .call_sync(
                Some("org.bluez"),
                path,
                iface,
                method,
                args,
                None,
                gio::DBusCallFlags::NONE,
                3000,
                gio::Cancellable::NONE,
            )
            .ok()
    }

    fn props(&self, path: &str, iface: &str) -> Option<Props> {
        let args = (iface,).to_variant();
        self.bluez(path, "org.freedesktop.DBus.Properties", "GetAll", Some(&args))?.child_value(0).get()
    }

    fn scan(self: &Arc<Self>) {
        let objects = self.bluez("/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", None);
        for object in objects.iter().flat_map(|o| o.child_value(0).iter().collect::<Vec<_>>()) {
            let Some(mut ifaces) = object.child_value(1).get::<HashMap<String, Props>>() else { continue };
            let Some(p) = ifaces.remove(DEVICE) else { continue };
            let connected = p.get("Connected").and_then(|v| v.get()).unwrap_or(false);
            if let (true, true, Some(path)) = (connected, is_ours(&p), object.child_value(0).str()) {
                return self.connected(path, &p, false);
            }
        }
    }

    fn on_signal(self: &Arc<Self>, path: &str, params: &Variant) {
        let Some((iface, changed, _)) = params.get::<(String, Props, Vec<String>)>() else { return };
        let current = self.lock().path.as_deref() == Some(path);
        if iface == DEVICE {
            match changed.get("Connected").and_then(|v| v.get::<bool>()) {
                Some(true) => {
                    if let Some(p) = self.props(path, DEVICE).filter(is_ours) {
                        self.connected(path, &p, true);
                    }
                }
                Some(false) if current => {
                    self.disconnected();
                    self.scan(); // another pair may still be on
                }
                _ => {}
            }
        } else if iface == BATTERY && current {
            let Some(level) = changed.get("Percentage").and_then(|v| v.get::<u8>()) else { return };
            let session = self.lock().session;
            self.update(session, |s| {
                if !s.proto {
                    s.level = Some(level);
                }
            });
        }
    }

    fn connected(self: &Arc<Self>, path: &str, p: &Props, fresh: bool) {
        let text = |k: &str| p.get(k).and_then(|v| v.get::<String>());
        let Some(mac) = text("Address") else { return };
        let session = {
            let mut i = self.lock();
            if i.path.as_deref() == Some(path) {
                return;
            }
            if let Some(s) = i.sock.take() {
                bt::shutdown(&s);
            }
            i.session += 1;
            i.warned = false;
            i.case_by_fast_pair = false;
            i.path = Some(path.into());
            // the alias is the user's own name for it, so only Name says which model it is
            let name = text("Name").unwrap_or_default();
            i.state = State {
                connected: true,
                linking: true, // still trying the vendor channel
                modes: proto::noise_modes(&name),
                name: text("Alias").unwrap_or(name),
                ..load_levels(&mac)
            };
            i.mac = mac.clone();
            self.publish(&mut i);
            i.session
        };
        let me = self.clone();
        let path = path.to_string();
        thread::spawn(move || me.session(session, &path, &mac, fresh));
    }

    fn disconnected(&self) {
        let mut i = self.lock();
        i.session += 1;
        i.path = None;
        if let Some(s) = i.sock.take() {
            bt::shutdown(&s);
        }
        i.state = State::default();
        self.publish(&mut i);
    }

    // ── the buds' own channel ──

    fn send(&self, cmd: u16, payload: &[u8]) -> bool {
        let sock = self.lock().sock.clone();
        sock.is_some_and(|s| (&*s).write_all(&proto::packet(cmd, payload)).is_ok())
    }

    fn session(self: Arc<Self>, session: u64, path: &str, mac: &str, fresh: bool) {
        // let A2DP/HFP settle first; the buds drop early RFCOMM opens
        thread::sleep(Duration::from_millis(1500));
        let bluez = self.props(path, BATTERY).and_then(|p| p.get("Percentage")?.get::<u8>());
        if !self.update(session, |s| s.level = bluez.or(s.level)) {
            return;
        }
        let mut toast = Some(self.edge.clone()).filter(|_| fresh);
        let mut fails = 0;
        let mut fast_pair = false;
        while fails < 6 {
            let Ok(sock) = bt::open(mac, BATTERY_POLL) else {
                thread::sleep(Duration::from_secs(2 + fails * 3));
                fails += 1;
                if self.lock().session != session {
                    return;
                }
                continue;
            };
            let sock = Arc::new(sock);
            {
                let mut i = self.lock();
                if i.session != session {
                    return;
                }
                i.sock = Some(sock.clone());
            }
            let up = Instant::now();
            self.update(session, |s| (s.proto, s.linking) = (true, false));
            if !fast_pair {
                fast_pair = true;
                let (me, mac) = (self.clone(), mac.to_string());
                thread::spawn(move || me.fast_pair(session, &mac));
            }
            self.listen(session, &sock, &mut toast);
            {
                let mut i = self.lock();
                if i.session != session {
                    return;
                }
                i.sock = None;
            }
            // a link that held was fine: only count ones that drop right away
            fails = if up.elapsed() > Duration::from_secs(30) { 0 } else { fails + 1 };
            self.update(session, link_lost);
            thread::sleep(Duration::from_secs(3));
        }
        // no vendor channel: BlueZ's single figure it is
        if self.update(session, |s| s.linking = false) {
            show_toast(&mut toast);
        }
    }

    /// The model and colour, and the case, which Ear (2) leaves out of its own battery messages.
    fn fast_pair(&self, session: u64, mac: &str) {
        for _ in 0..5 {
            match bt::open_fast_pair(mac, BATTERY_POLL) {
                Ok(Some(sock)) => {
                    self.listen_fast_pair(session, &sock);
                    // nobody reports the case now, so its level is only the last known one
                    let mut i = self.lock();
                    if i.session != session {
                        return;
                    }
                    i.case_by_fast_pair = false;
                    drop(i);
                    self.update(session, |s| s.case = s.case.map(Level::stale));
                }
                Ok(None) => return,
                Err(_) => {}
            }
            thread::sleep(Duration::from_secs(20));
            if self.lock().session != session {
                return;
            }
        }
    }

    fn listen_fast_pair(&self, session: u64, mut sock: &File) {
        let mut buf = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            match sock.read(&mut chunk) {
                Ok(0) => return,
                Ok(n) => buf.extend(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => return,
            }
            for msg in bt::fast_pair_messages(&mut buf) {
                if let bt::FastPair::Case(v) = msg
                    && v & 0x7F <= 100
                {
                    let mut i = self.lock();
                    if i.session != session {
                        return;
                    }
                    i.case_by_fast_pair = true;
                }
                self.update(session, |s| apply_fast_pair(s, msg));
            }
            let i = self.lock();
            if i.session != session {
                return;
            }
            save_levels(&i.mac, &i.state);
        }
    }

    /// Handle frames until the link drops.
    fn listen(self: &Arc<Self>, session: u64, mut sock: &File, toast: &mut Option<String>) {
        for cmd in [proto::GET_BATTERY, proto::GET_NOISE, proto::GET_STATUS, proto::GET_FIRMWARE] {
            self.send(cmd, &[]);
        }
        let mut buf = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            match sock.read(&mut chunk) {
                Ok(0) => return,
                Ok(n) => buf.extend(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    if !self.send(proto::GET_BATTERY, &[]) {
                        return;
                    }
                }
                Err(_) => return,
            }
            for (cmd, payload) in proto::frames(&mut buf) {
                let mut levels = None;
                let keep_case = self.lock().case_by_fast_pair;
                let alive = self.update(session, |s| {
                    apply(s, cmd, &payload, keep_case);
                    if matches!(cmd, proto::GET_BATTERY | proto::PUSH_BATTERY) {
                        levels = Some(s.clone());
                    }
                });
                if !alive {
                    return;
                }
                if let Some(s) = levels {
                    save_levels(&self.lock().mac, &s);
                    show_toast(toast);
                }
                if cmd == proto::PUSH_STATUS {
                    self.send(proto::GET_BATTERY, &[]); // a bud moved: get fresh levels now
                }
            }
        }
    }

    // ── commands ──

    fn set_noise(self: &Arc<Self>, mode: &str) -> Result<(), &'static str> {
        let (session, mode) = {
            let i = self.lock();
            if i.sock.is_none() {
                return Err("not connected");
            }
            (i.session, i.state.resolve(mode).ok_or("this device doesn't have that mode")?)
        };
        if !self.send(proto::SET_NOISE, &[1, mode.code(), 0]) {
            return Err("not connected");
        }
        self.update(session, |s| set_noise(s, mode));
        let me = self.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(600));
            me.send(proto::GET_NOISE, &[]); // read back what the buds settled on
        });
        Ok(())
    }

    fn command(self: &Arc<Self>, msg: &str) -> Result<(), &'static str> {
        match msg.split_whitespace().collect::<Vec<_>>()[..] {
            ["anc", mode] => self.set_noise(mode),
            ["refresh"]
                if [proto::GET_BATTERY, proto::GET_NOISE, proto::GET_STATUS].iter().all(|c| self.send(*c, &[])) =>
            {
                Ok(())
            }
            ["refresh"] => Err("not connected"),
            ["set", key, value] => {
                let new = Settings::read().with(key, value).ok_or("no such setting")?;
                new.write().map_err(|_| "could not save the settings")?;
                self.publish(&mut self.lock()); // also tells the copies on other monitors
                Ok(())
            }
            ["disconnect"] => {
                let path = self.lock().path.clone().ok_or("not connected")?;
                self.bluez(&path, DEVICE, "Disconnect", None).map(drop).ok_or("BlueZ refused")
            }
            _ => Err("unknown command"),
        }
    }

    fn serve(self: Arc<Self>) -> io::Result<()> {
        let path = earbar::ctl_socket();
        let _ = fs::remove_file(&path); // left by an earlier run; the lock says it isn't in use
        for client in UnixListener::bind(path)?.incoming() {
            let answer = |mut c: UnixStream| -> io::Result<()> {
                c.set_read_timeout(Some(Duration::from_secs(1)))?;
                let mut msg = String::new();
                (&c).take(256).read_to_string(&mut msg)?;
                c.write_all(self.command(&msg).err().unwrap_or("ok").as_bytes())
            };
            let _ = client.and_then(answer); // the client went away
        }
        Ok(())
    }
}

fn show_toast(edge: &mut Option<String>) {
    if let Some(edge) = edge.take()
        && Settings::read().toast
        && let Err(e) = crate::popup(&["toast", &edge, TOAST_MS])
    {
        eprintln!("earbar: popup: {e}");
    }
}

fn notify(name: &str, level: u8) {
    let hints = HashMap::<String, Variant>::new();
    let body = format!("{level}% battery left");
    let args = ("earbar", 0u32, "battery-caution", name, body, Vec::<String>::new(), hints, -1i32);
    let sent = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).and_then(|bus| {
        bus.call_sync(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&args.to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            3000,
            gio::Cancellable::NONE,
        )
    });
    if let Err(e) = sent {
        eprintln!("earbar: notification: {e}");
    }
}

/// The buds' own channel dropped: its levels are old now, and must not outrank BlueZ's figure.
fn link_lost(s: &mut State) {
    (s.proto, s.linking, s.charging) = (false, true, false);
    for l in [&mut s.left, &mut s.right, &mut s.single] {
        *l = l.map(Level::stale);
    }
}

fn set_noise(s: &mut State, mode: Noise) {
    s.noise = Some(mode);
    if mode.cancels() {
        s.strength = Some(mode);
    }
}

fn apply_fast_pair(s: &mut State, msg: bt::FastPair) {
    match msg {
        bt::FastPair::ModelId(id) => s.pictures = models::picture_set(id).unwrap_or_default().into(),
        bt::FastPair::Case(v) => {
            let level = v & 0x7F;
            s.case = if level <= 100 {
                Some(Level { level, charging: v & 0x80 != 0, fresh: true })
            } else {
                s.case.map(Level::stale)
            };
        }
    }
}

fn apply(s: &mut State, cmd: u16, payload: &[u8], keep_case: bool) {
    match cmd {
        proto::GET_BATTERY | proto::PUSH_BATTERY => {
            let mut seen = [None; 4];
            for (id, v) in proto::pairs(payload) {
                let slot = match id {
                    2 => 0,
                    3 => 1,
                    4 => 2,
                    1 | 6 => 3, // one-piece devices
                    _ => continue,
                };
                let level = v & 0x7F;
                if level <= 100 {
                    seen[slot] = Some(Level { level, charging: v & 0x80 != 0, fresh: true });
                }
            }
            for (slot, (old, new)) in
                [&mut s.left, &mut s.right, &mut s.case, &mut s.single].into_iter().zip(seen).enumerate()
            {
                if new.is_some() {
                    *old = new;
                } else if !(slot == 2 && (keep_case || cmd == proto::PUSH_BATTERY)) {
                    // not reporting now: keep the last level as stale. Pushes don't always
                    // include the case, so those say nothing about it.
                    *old = old.map(Level::stale);
                }
            }
        }
        proto::GET_NOISE | proto::PUSH_NOISE => {
            if let Some(mode) = proto::parse_noise(payload) {
                set_noise(s, mode);
            }
        }
        proto::GET_FIRMWARE => {
            s.firmware = String::from_utf8_lossy(payload).trim_matches(['\0', ' ']).into();
        }
        // ear (web) ignores this one. Seen on Ear (2): 0x04 = in an ear, 0x03 = in the case.
        proto::GET_STATUS | proto::PUSH_STATUS => {
            for (id, v) in proto::pairs(payload) {
                let place = match v {
                    v if v & 0x04 != 0 => Place::Ear,
                    v if v & 0x03 != 0 => Place::Case,
                    _ => Place::Out,
                };
                match id {
                    2 => s.left_place = Some(place),
                    3 => s.right_place = Some(place),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

// ── last known levels, so the card isn't empty before the buds report ──

fn levels_file(mac: &str) -> PathBuf {
    glib::user_cache_dir().join("earbar").join(mac.replace(':', "") + ".json")
}

fn load_levels(mac: &str) -> State {
    let known: BTreeMap<String, u8> =
        fs::read(levels_file(mac)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let level = |k| known.get(k).map(|&level| Level { level, charging: false, fresh: false });
    State { left: level("left"), right: level("right"), case: level("case"), single: level("single"), ..State::default() }
}

fn save_levels(mac: &str, s: &State) {
    let known: BTreeMap<&str, u8> =
        [("left", s.left), ("right", s.right), ("case", s.case), ("single", s.single)]
            .into_iter()
            .filter_map(|(k, l)| Some((k, l?.level)))
            .collect();
    let file = levels_file(mac);
    let write = || -> io::Result<()> {
        fs::create_dir_all(file.parent().expect("has a parent"))?;
        fs::write(&file, serde_json::to_vec(&known)?)
    };
    let _ = write(); // only a convenience
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: fn(u8, bool) -> Option<Level> = |level, fresh| Some(Level { level, charging: false, fresh });

    #[test]
    fn only_audio_devices_are_ours() {
        let is = |name: &str, icon: &str, uuids: &[&str]| {
            is_ours(&Props::from([
                ("Name".into(), name.to_variant()),
                ("Icon".into(), icon.to_variant()),
                ("Modalias".into(), "bluetooth:v02B0p0000d001F".to_variant()),
                ("UUIDs".into(), uuids.to_variant()),
            ]))
        };
        assert!(is("Ear (2)", "audio-headset", &[]));
        assert!(is("renamed", "", &[bt::SERVICE_UUID]));
        assert!(!is("Nothing Phone (2)", "phone", &[]));
        assert!(!is("CMF Watch Pro", "", &[]));
    }

    #[test]
    fn bluez_takes_over_when_the_link_is_lost() {
        let mut s = State { proto: true, ..Default::default() };
        apply(&mut s, proto::GET_BATTERY, &[2, 2, 0x80 | 80, 3, 0x80 | 85], false);
        s.summarise();
        assert_eq!((s.level, s.charging), (Some(80), true));
        link_lost(&mut s);
        s.summarise();
        assert_eq!((s.level, s.charging), (Some(80), false));
        s.level = Some(40); // BlueZ's Percentage
        s.summarise();
        assert_eq!(s.level, Some(40));
    }

    #[test]
    fn battery_updates_keep_what_is_missing_as_stale() {
        let mut s = State::default();
        apply(&mut s, proto::GET_BATTERY, &[3, 2, 80, 3, 70, 4, 0x80 | 50], false);
        assert_eq!((s.left, s.right), (L(80, true), L(70, true)));
        assert_eq!(s.case, Some(Level { level: 50, charging: true, fresh: true }));
        apply(&mut s, proto::PUSH_BATTERY, &[1, 2, 79], false);
        assert_eq!((s.left, s.right), (L(79, true), L(70, false)));
        assert!(s.case.unwrap().fresh);
        apply(&mut s, proto::GET_BATTERY, &[1, 2, 79], false);
        assert!(!s.case.unwrap().fresh);
    }

    #[test]
    fn the_case_can_come_from_fast_pair() {
        let mut s = State::default();
        apply_fast_pair(&mut s, bt::FastPair::Case(0x80 | 70));
        assert_eq!(s.case, Some(Level { level: 70, charging: true, fresh: true }));
        apply(&mut s, proto::GET_BATTERY, &[2, 2, 80, 3, 70], true);
        assert!(s.case.unwrap().fresh);
        apply_fast_pair(&mut s, bt::FastPair::Case(0xFF));
        assert_eq!(s.case, L(70, false));
    }

    #[test]
    fn headphones_have_one_level() {
        let mut s = State::default();
        apply(&mut s, proto::GET_BATTERY, &[1, 6, 64], false);
        assert_eq!((s.left, s.single), (None, L(64, true)));
    }

    #[test]
    fn nonsense_changes_nothing() {
        let mut s = State::default();
        for (cmd, payload) in [
            (proto::GET_BATTERY, &[][..]),
            (proto::GET_BATTERY, &[9]),
            (proto::GET_BATTERY, &[1, 2, 127]),
            (proto::PUSH_STATUS, &[2, 2]),
            (proto::PUSH_NOISE, &[1, 99, 0]),
            (0xFFFF, &[1, 2, 80]),
        ] {
            apply(&mut s, cmd, payload, false);
        }
        assert_eq!(s, State::default());
    }

    #[test]
    fn strength_is_remembered_through_other_modes() {
        let mut s = State::default();
        apply(&mut s, proto::PUSH_NOISE, &[1, 3, 0], false);
        apply(&mut s, proto::PUSH_NOISE, &[1, 7, 0], false);
        assert_eq!((s.noise, s.strength), (Some(Noise::Transparency), Some(Noise::Low)));
    }

    #[test]
    fn places() {
        let mut s = State::default();
        apply(&mut s, proto::PUSH_STATUS, &[3, 2, 4, 3, 1, 4, 1], false);
        assert_eq!((s.left_place, s.right_place), (Some(Place::Ear), Some(Place::Case)));
        apply(&mut s, proto::GET_STATUS, &[2, 2, 1, 3, 0x80], false); // the answer looks the same
        assert_eq!((s.left_place, s.right_place), (Some(Place::Case), Some(Place::Out)));
    }

    #[test]
    fn waybar_output() {
        let set = Settings::default();
        assert_eq!(waybar_line(&State::default(), &set), r#"{"text":"","class":"off"}"#);
        let s = State { connected: true, level: Some(9), left: L(9, true), noise: Some(Noise::Mid), ..Default::default() };
        let v: serde_json::Value = serde_json::from_str(&waybar_line(&s, &set)).unwrap();
        assert_eq!(v["text"], "9");
        assert_eq!(v["class"], serde_json::json!(["on", "icon-earbuds", "critical", "anc"]));
        assert_eq!(v["tooltip"], "L 9%  mid");
        let mut set = Settings { number: false, ..set };
        assert!(waybar_line(&s, &set).contains(r#""text":" ""#));
        set.icon = Icon::None; // would leave nothing to see
        assert!(waybar_line(&s, &set).contains(r#""text":"9""#));
    }
}
