pub mod bt;
pub mod models;
pub mod proto;

use proto::Noise;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// The popup's D-Bus name.
pub const POPUP_ID: &str = "io.github.earbar.Popup";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub level: u8,
    pub charging: bool,
    /// Reported right now; otherwise the last known level.
    pub fresh: bool,
}

impl Level {
    /// The same level, no longer reported.
    pub fn stale(self) -> Level {
        Level { charging: false, fresh: false, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Ear,
    Case,
    Out,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub connected: bool,
    pub name: String,
    /// Nothing's own channel is up; otherwise only BlueZ's single percentage is known.
    pub proto: bool,
    /// Still trying to open that channel.
    pub linking: bool,
    pub left: Option<Level>,
    pub right: Option<Level>,
    pub case: Option<Level>,
    /// Headphones and other one-piece devices.
    pub single: Option<Level>,
    pub left_place: Option<Place>,
    pub right_place: Option<Place>,
    /// What the bar shows: the emptier bud.
    pub level: Option<u8>,
    pub charging: bool,
    pub noise: Option<Noise>,
    /// Last noise cancelling strength, which "anc" goes back to.
    pub strength: Option<Noise>,
    pub modes: Vec<Noise>,
    pub firmware: String,
    /// Which pictures show this model and colour, if known. See models.rs.
    pub pictures: String,
}

impl State {
    pub fn read() -> State {
        std::fs::read(state_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Turn a command line mode into one this device has.
    pub fn resolve(&self, mode: &str) -> Option<Noise> {
        let anc = || self.strength.or_else(|| self.modes.iter().copied().find(|m| m.cancels()));
        let m = match mode {
            "anc" => anc()?,
            "toggle" if self.noise.is_some_and(|n| !n.cancels()) => anc()?,
            "toggle" if self.modes.contains(&Noise::Transparency) => Noise::Transparency,
            "toggle" => Noise::Off,
            name => Noise::ALL.into_iter().find(|m| m.name() == name)?,
        };
        self.modes.contains(&m).then_some(m)
    }

    /// Recompute the bar's figure from whatever is reporting.
    pub fn summarise(&mut self) {
        let all: Vec<Level> = [self.left, self.right, self.single].into_iter().flatten().collect();
        // at the same level, the bud that isn't charging is the one to watch
        if let Some(min) = all.iter().filter(|l| l.fresh).min_by_key(|l| (l.level, l.charging)) {
            self.level = Some(min.level);
            self.charging = min.charging;
        } else if self.level.is_none() {
            self.level = all.iter().map(|l| l.level).min();
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Icon {
    #[default]
    Earbuds,
    Headphones,
    Stem,
    /// photo.png in the config directory.
    Photo,
    Dot,
    None,
}

impl Icon {
    pub const ALL: [Icon; 6] = [Icon::Earbuds, Icon::Headphones, Icon::Stem, Icon::Photo, Icon::Dot, Icon::None];

    pub fn name(self) -> &'static str {
        match self {
            Icon::Earbuds => "earbuds",
            Icon::Headphones => "headphones",
            Icon::Stem => "stem",
            Icon::Photo => "photo",
            Icon::Dot => "dot",
            Icon::None => "none",
        }
    }
}

/// Chosen in the popup. Only the daemon writes them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub icon: Icon,
    /// Battery number in the bar.
    pub number: bool,
    /// Open the popup on connect.
    pub toast: bool,
    /// Notify when the battery gets low.
    pub warn: bool,
    /// Order in the popup: left, case, right instead of left, right, case.
    pub case_middle: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { icon: Icon::default(), number: true, toast: true, warn: false, case_middle: false }
    }
}

impl Settings {
    pub fn read() -> Settings {
        std::fs::read(settings_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn write(&self) -> io::Result<()> {
        let file = settings_file();
        std::fs::create_dir_all(config_dir())?;
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, file)
    }

    /// A copy with one setting changed, or None if there is no such setting or value.
    pub fn with(&self, key: &str, value: &str) -> Option<Settings> {
        let mut all = serde_json::to_value(self).ok()?;
        *all.get_mut(key)? = serde_json::from_str(value).unwrap_or_else(|_| value.into());
        serde_json::from_value(all).ok()
    }
}

pub fn config_dir() -> PathBuf {
    gio::glib::user_config_dir().join("earbar")
}

fn settings_file() -> PathBuf {
    config_dir().join("settings.json")
}

/// Where the icons are. The package build sets EARBAR_DATA; otherwise it is the checkout.
pub fn data_dir() -> &'static str {
    option_env!("EARBAR_DATA").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/data"))
}

pub fn run_dir() -> PathBuf {
    gio::glib::user_runtime_dir().join("earbar")
}

pub fn state_file() -> PathBuf {
    run_dir().join("state.json")
}

pub fn ctl_socket() -> PathBuf {
    run_dir().join("ctl.sock")
}

/// Send the daemon one command: `anc <mode>`, `refresh`, `disconnect` or `set <setting> <value>`.
pub fn ctl(msg: &str) -> Result<(), String> {
    let ask = || -> io::Result<String> {
        let mut s = UnixStream::connect(ctl_socket())?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.write_all(msg.as_bytes())?;
        s.shutdown(std::net::Shutdown::Write)?;
        let mut r = String::new();
        s.read_to_string(&mut r)?;
        Ok(r)
    };
    match ask() {
        Ok(r) if r == "ok" => Ok(()),
        Ok(r) => Err(r),
        Err(e) => Err(format!("no answer from the daemon, is `earbar waybar` running? ({e})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(modes: &str, noise: Option<Noise>) -> State {
        State { modes: proto::noise_modes(modes), noise, ..Default::default() }
    }

    #[test]
    fn toggle_flips_between_anc_and_the_other_mode() {
        let mut s = with("Ear (2)", Some(Noise::Off));
        assert_eq!(s.resolve("toggle"), Some(Noise::High));
        s.strength = Some(Noise::Low);
        assert_eq!(s.resolve("toggle"), Some(Noise::Low));
        s.noise = Some(Noise::Low);
        assert_eq!(s.resolve("toggle"), Some(Noise::Transparency));
        s.modes.retain(|m| *m != Noise::Transparency);
        assert_eq!(s.resolve("toggle"), Some(Noise::Off));
    }

    #[test]
    fn modes_the_device_lacks_are_refused() {
        assert_eq!(with("CMF Buds", None).resolve("adaptive"), None);
        assert_eq!(with("CMF Buds", None).resolve("anc"), Some(Noise::High));
        assert_eq!(with("Ear (stick)", None).resolve("toggle"), None);
        assert_eq!(with("Ear (2)", None).resolve("nonsense"), None);
    }

    #[test]
    fn settings_only_take_valid_values() {
        let s = Settings::default();
        assert_eq!(s.with("icon", "stem").unwrap().icon, Icon::Stem);
        assert!(!s.with("toast", "false").unwrap().toast);
        assert_eq!(s.with("icon", "banana"), None);
        assert_eq!(s.with("toast", "maybe"), None);
        assert_eq!(s.with("nope", "true"), None);
        for i in Icon::ALL {
            assert_eq!(s.with("icon", i.name()).unwrap().icon, i);
        }
    }

    #[test]
    fn the_bar_shows_the_emptier_live_bud() {
        let l = |level, fresh| Some(Level { level, charging: false, fresh });
        let mut s = State { left: l(40, true), right: l(10, false), ..Default::default() };
        s.summarise();
        assert_eq!(s.level, Some(40));
        let mut s = State { left: l(40, false), right: l(10, false), ..Default::default() };
        s.summarise();
        assert_eq!(s.level, Some(10));
        let mut s = State { single: l(70, true), ..Default::default() };
        s.summarise();
        assert_eq!(s.level, Some(70));
        // one bud in use, the other charging in the case
        let charging = |level| Some(Level { level, charging: true, fresh: true });
        let mut s = State { left: l(8, true), right: charging(60), ..Default::default() };
        s.summarise();
        assert_eq!((s.level, s.charging), (Some(8), false));
        let mut s = State { left: charging(50), right: l(50, true), ..Default::default() };
        s.summarise();
        assert!(!s.charging);
    }
}
