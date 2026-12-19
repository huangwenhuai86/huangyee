//! Built-in commands that read or change Windows state: Wi-Fi, Bluetooth,
//! volume, media, open windows, power, the time and Settings pages.
//!
//! Windows calls run on a worker thread, so typing never waits for them. The
//! launcher keeps the latest state the worker reported and builds results
//! from it; the worker posts a message when new state arrives.

pub mod appearance;
pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod bluetooth_audio;
pub mod brightness;
pub mod media;
pub mod night_light;
pub mod open_windows;
pub mod power;
pub mod power_saver;
pub(crate) mod radio;
pub mod settings;
pub mod time;
pub mod wifi;

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName};
use windows::core::HSTRING;

use crate::indexer::{self, IconPixels};
use crate::search::{Action, Drill, Kind, ResultItem};
use crate::util::Wake;
use media::Control;
use power::Power;

const WIFI_SETTINGS: &str = "ms-settings:network-wifi";
const BLUETOOTH_SETTINGS: &str = "ms-settings:bluetooth";
const SOUND_SETTINGS: &str = "ms-settings:sound";
/// Opens the Windows network flyout, which asks for a new network's password.
const NETWORK_FLYOUT: &str = "ms-availablenetworks:";
const LOCATION_SETTINGS: &str = "ms-settings:privacy-location";
const WIFI_KEYWORDS: [&str; 4] = ["wifi", "wi-fi", "wireless", "wlan"];
/// A query that starts with this lists open windows.
const WINDOW_PREFIX: &str = "w ";
const MAX_WINDOWS: usize = 30;
/// The worker reads the state again after this many requests or this long,
/// even if more requests wait.
const MAX_BATCH: usize = 16;
const MAX_BATCH_TIME: Duration = Duration::from_millis(250);

pub mod glyph {
    pub const WIFI: &str = "\u{E701}";
    /// Wi-Fi at one, two or three arcs of signal, then full.
    pub const WIFI_STRENGTH: [&str; 4] = ["\u{E872}", "\u{E873}", "\u{E874}", WIFI];
    pub const BLUETOOTH: &str = "\u{E702}";
    pub const VOLUME: &str = "\u{E767}";
    pub const BRIGHTNESS: &str = "\u{E706}";
    pub const MUTED: &str = "\u{E74F}";
    pub const SPEAKER: &str = "\u{E7F5}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const NEXT: &str = "\u{E893}";
    pub const PREVIOUS: &str = "\u{E892}";
    pub const CLOCK: &str = "\u{E823}";
    pub const CALENDAR: &str = "\u{E787}";
    pub const WINDOW: &str = "\u{E737}";
    pub const CLOSE: &str = "\u{E711}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const CHECK: &str = "\u{E73E}";
    pub const POWER_SAVER: &str = "\u{E863}";
    pub const LOCK: &str = "\u{E72E}";
    pub const OPEN: &str = "\u{E785}";
    pub const LOCATION: &str = "\u{E81D}";
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Surface navigation and selection, handled by the launcher.
    RadioView(bool),
    RadioSelect(String),
    NightLight(bool),
    PowerSaver(bool),
    LightMode(bool),
    WindowControl(open_windows::Target, open_windows::Control),
    WifiPower(bool),
    WifiConnect(String),
    BluetoothPower(bool),
    Volume(u32),
    /// Sets every display that answers to this brightness, 0 to 100.
    Brightness(u32),
    Mute(bool),
    /// Sets an app's volume, as the Volume mixer does.
    AppVolume {
        pid: u32,
        percent: u32,
    },
    /// Makes the output device with this ID the default.
    Output(String),
    Media(Control),
    FocusWindow(isize),
    CloseWindow(isize),
    Power(Power),
    /// Quits Huangyee. The launcher handles it, so the worker never sees it.
    Quit,
    /// Opens Huangyee's config file. The launcher handles it too.
    HuangyeeSettings,
}

impl Command {
    /// Toggles and adjustments keep the launcher open and show the new state.
    pub fn stays_open(&self) -> bool {
        !matches!(
            self,
            Command::WifiConnect(_)
                | Command::FocusWindow(_)
                | Command::WindowControl(_, _)
                | Command::Power(_)
                | Command::Quit
                | Command::HuangyeeSettings
        )
    }
}

/// The latest state the worker reported. `None` until the first check, and
/// `Some(None)` if the PC lacks the device (or, for media, nothing plays).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub night_light: Option<bool>,
    /// Saver state is independent of battery presence and AC/DC supply.
    pub power_saver: Option<bool>,
    /// AC supply, also reported on PCs without a battery.
    pub plugged_in: Option<bool>,
    pub color_modes: Option<[bool; 2]>,
    pub wifi: Option<Option<wifi::State>>,
    pub bluetooth: Option<Option<bluetooth::State>>,
    pub audio: Option<Option<audio::State>>,
    /// The Wi-Fi version, such as "6E", and the Bluetooth adapter's, such as "5.4".
    pub wifi_version: Option<String>,
    pub bluetooth_version: Option<&'static str>,
    /// The display's brightness, 0 to 100.
    pub brightness: Option<Option<u32>>,
    pub media: Option<Option<media::State>>,
    pub battery: Option<Option<battery::State>>,
    pub windows: Vec<open_windows::Window>,
    /// Apps that play sound on the default output device.
    pub sessions: Vec<audio::Session>,
    /// Active output devices, the default first.
    pub outputs: Vec<audio::Output>,
}

pub enum Event {
    /// New state, icons for new programs, and how many commands the worker
    /// had run when it read the state.
    State(Box<State>, Vec<(String, Arc<IconPixels>)>, u64),
    /// The items of a list that Tab opened.
    List(Drill, Vec<ResultItem>),
    Failed(String),
}

enum Request {
    Refresh,
    List(Drill),
    Run(Command),
    Shutdown(Sender<Result<(), String>>),
}

pub struct Commands {
    requests: Sender<Request>,
}

impl Commands {
    pub fn spawn(hwnd: HWND, notify_msg: u32, icon_size: i32) -> (Commands, Receiver<Event>) {
        let (requests, rx) = channel();
        let (events, events_rx) = channel();
        let wake = Wake::new(hwnd, notify_msg);
        std::thread::Builder::new()
            .name("commands".into())
            .spawn(move || worker(rx, events, icon_size, move || wake.post()))
            .expect("could not start commands thread");
        (Commands { requests }, events_rx)
    }

    /// Detached: requests go nowhere, no worker thread, no system polling.
    /// Used by the minimal build; shutdown() then fails harmlessly.
    pub fn disabled() -> (Commands, Receiver<Event>) {
        let (requests, rx) = channel();
        drop(rx);
        let (events, events_rx) = channel();
        (Commands { requests }, events_rx)
    }

    /// Drain commands and restore Power saver before the process exits.
    pub fn shutdown(&self) -> Result<(), String> {
        let (reply, done) = channel();
        self.requests
            .send(Request::Shutdown(reply))
            .map_err(|e| e.to_string())?;
        done.recv().map_err(|e| e.to_string())?
    }

    /// Reads the state again. The launcher calls this each time it opens.
    pub fn refresh(&self) {
        let _ = self.requests.send(Request::Refresh);
    }

    /// Starts display discovery only when a surface needs brightness.
    pub fn request_brightness(&self) {
        if !crate::util::perf::hook_on("WISP_CAPTURE") {
            let requests = self.requests.clone();
            brightness::start(move || {
                let _ = requests.send(Request::Refresh);
            });
        }
    }

    pub fn list(&self, drill: Drill) {
        let _ = self.requests.send(Request::List(drill));
    }

    /// Runs a command on the worker thread, then reads the state again. State
    /// events count the commands run so far, in the order of these calls.
    pub fn run(&self, command: Command) {
        let _ = self.requests.send(Request::Run(command));
    }
}

fn worker(
    requests: Receiver<Request>,
    events: Sender<Event>,
    icon_size: i32,
    notify: impl Fn() + Clone + Send + 'static,
) {
    crate::memlog::set_tag(crate::memlog::tag::COMMANDS);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    if let Err(error) = power_saver::restore_pending() {
        eprintln!("Power saver recovery: {error}");
    }
    settings::preload();
    let send = |event| {
        if events.send(event).is_ok() {
            notify();
        }
    };
    let scanning = Arc::new(AtomicBool::new(false));
    let mut icons_sent = HashSet::new();
    let mut ran = 0;
    let mut night_light_written = 0;
    let mut refresh = |ran: u64| {
        let state = read_state();
        let windows = state.windows.iter().map(|w| (w.icon_key(), &w.exe));
        let sessions = state.sessions.iter().map(|s| (s.icon_key(), &s.exe));
        let icons = windows
            .chain(sessions)
            .filter_map(|(key, exe)| Some((key?, exe.clone())))
            .filter(|(key, _)| icons_sent.insert(key.clone()))
            .filter_map(|(key, exe)| Some((key, Arc::new(exe_icon(&exe, icon_size)?))))
            .collect();
        send(Event::State(Box::new(state), icons, ran));
    };
    // Requests read ahead while checking for newer toggles; handled first.
    let mut queued = VecDeque::new();
    while let Some(first) = queued.pop_front().or_else(|| requests.recv().ok()) {
        // Handle the queued requests, then read the state once. Holding a
        // slider key queues many volume changes.
        let started = Instant::now();
        let mut stale = false;
        let mut handled = 0;
        let mut next = Some(first);
        while let Some(request) = next.take() {
            handled += 1;
            match request {
                Request::Shutdown(reply) => {
                    let _ = reply.send(power_saver::restore_pending());
                    return;
                }
                Request::Refresh => stale = true,
                // A Wi-Fi scan waits seconds for the radio, so it gets a
                // thread of its own and the worker goes on to the next
                // request. Without the thread, the list is read here.
                Request::List(drill @ Drill::WifiNetworks) => {
                    let list = move || {
                        unsafe {
                            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                        }
                        let items = list_items(drill);
                        unsafe { CoUninitialize() };
                        items
                    };
                    if !list_apart(drill, &scanning, &events, notify.clone(), list) {
                        send(Event::List(drill, list_items(drill)));
                    }
                }
                Request::List(drill) => send(Event::List(drill, list_items(drill))),
                Request::Run(command) => {
                    let skipped = superseded(&command, &requests, &mut queued);
                    let result = if skipped {
                        Ok(())
                    } else {
                        match &command {
                            Command::NightLight(on) => night_light::set(*on, &mut night_light_written),
                            Command::LightMode(light) => {
                                crate::dark_mode::note_manual(crate::dark_mode::Slot::from_light(*light));
                                appearance::set(*light)
                            }
                            Command::PowerSaver(on) => power_saver::set(*on),
                            Command::WindowControl(target, control) => target.run(*control),
                            Command::WifiPower(on) => wifi::set_power(*on),
                            Command::WifiConnect(profile) => wifi::connect(profile),
                            Command::BluetoothPower(on) => bluetooth::set_power(*on),
                            Command::Volume(percent) => audio::set_volume(*percent),
                            Command::Brightness(percent) => brightness::set(*percent),
                            Command::Mute(muted) => audio::set_mute(*muted),
                            Command::AppVolume { pid, percent } => audio::set_app_volume(*pid, *percent),
                            Command::Output(id) => audio::set_output(id),
                            Command::Media(control) => media::control(*control),
                            Command::FocusWindow(hwnd) => open_windows::focus(*hwnd),
                            Command::CloseWindow(hwnd) => open_windows::close(*hwnd),
                            Command::Power(power) => power::run(*power),
                            Command::Quit | Command::HuangyeeSettings | Command::RadioView(_) | Command::RadioSelect(_) => {
                                Ok(())
                            }
                        }
                    };
                    if let Err(error) = result {
                        send(Event::Failed(error));
                    }
                    // Apps update their media state and close windows a moment later.
                    // Play and pause wait for the app themselves.
                    if !skipped
                        && matches!(
                            command,
                            Command::Media(media::Control::Next | media::Control::Previous) | Command::CloseWindow(_)
                        )
                    {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    ran += 1;
                    stale = true;
                }
            }
            if handled < MAX_BATCH && started.elapsed() < MAX_BATCH_TIME {
                next = queued.pop_front().or_else(|| requests.try_recv().ok());
            }
        }
        if stale {
            refresh(ran);
        }
    }
    if let Err(error) = power_saver::restore_pending() {
        eprintln!("Power saver recovery: {error}");
    }
}

/// Builds a slow list on a thread of its own and sends it as the worker
/// would. `busy` is set while that thread runs: a second request for the
/// list is answered by the one already being built. False if the thread
/// could not start.
fn list_apart(
    drill: Drill,
    busy: &Arc<AtomicBool>,
    events: &Sender<Event>,
    notify: impl Fn() + Send + 'static,
    list: impl FnOnce() -> Vec<ResultItem> + Send + 'static,
) -> bool {
    if busy.swap(true, Ordering::AcqRel) {
        return true;
    }
    let (done, events) = (busy.clone(), events.clone());
    let started = std::thread::Builder::new()
        .name("commands-list".into())
        .spawn(move || {
            let items = list();
            // Cleared before the list is sent, so a request that follows the
            // list always starts a new one.
            done.store(false, Ordering::Release);
            if events.send(Event::List(drill, items)).is_ok() {
                notify();
            }
        })
        .is_ok();
    if !started {
        busy.store(false, Ordering::Release);
    }
    started
}

/// Pressing a toggle repeatedly, or holding a volume key, queues a change per
/// press, and Windows applies some slowly (radios, theme, Night Light). Each of
/// these commands sets a value, so only the latest one matters: an earlier one
/// is skipped when a newer one for the same setting is already waiting.
fn superseded(command: &Command, requests: &Receiver<Request>, queued: &mut VecDeque<Request>) -> bool {
    let Some(target) = setting(command) else {
        return false;
    };
    queued.extend(requests.try_iter());
    queued
        .iter()
        .any(|request| matches!(request, Request::Run(newer) if setting(newer) == Some(target)))
}

/// What a command sets, for commands whose outcome doesn't depend on how many
/// times they run. Media keys and window actions are left out: each press counts.
fn setting(command: &Command) -> Option<(std::mem::Discriminant<Command>, u32)> {
    let pid = match command {
        Command::AppVolume { pid, .. } => *pid,
        Command::NightLight(_)
        | Command::PowerSaver(_)
        | Command::LightMode(_)
        | Command::WifiPower(_)
        | Command::BluetoothPower(_)
        | Command::Volume(_)
        | Command::Brightness(_)
        | Command::Mute(_)
        | Command::Output(_) => 0,
        // Play and pause set a state, unlike a play/pause key that flips it.
        Command::Media(media::Control::Play | media::Control::Pause) => 1,
        _ => return None,
    };
    Some((std::mem::discriminant(command), pid))
}

fn read_state() -> State {
    // Capture runs must never read the owner's media or connected-device names.
    if crate::util::perf::hook_on("WISP_CAPTURE") {
        return State {
            power_saver: Some(false),
            plugged_in: Some(true),
            night_light: Some(true),
            brightness: Some(Some(70)),
            wifi_version: Some("6E".into()),
            bluetooth_version: Some("5.4"),
            color_modes: Some([false; 2]),
            wifi: Some(Some(wifi::State {
                on: true,
                network: Some("Home-5G".into()),
                signal: Some(80),
            })),
            bluetooth: Some(Some(bluetooth::State {
                on: true,
                connected: vec!["AirPods Pro".into()],
            })),
            audio: Some(Some(audio::State {
                volume: 62,
                muted: false,
                device: "Speakers".into(),
            })),
            media: Some(Some(media::State {
                title: "Midnight City".into(),
                artist: "M83".into(),
                app: "Spotify".into(),
                playing: true,
            })),
            battery: Some(Some(battery::State {
                percent: 82,
                plugged_in: true,
                saver: false,
            })),
            ..State::default()
        };
    }
    let (wifi, wifi_version) = wifi::state_with_version();
    State {
        power_saver: {
            power_saver::release_on_ac();
            power_saver::read()
        },
        plugged_in: power_saver::plugged_in(),
        night_light: night_light::read(),
        color_modes: appearance::read(),
        wifi: Some(wifi),
        bluetooth: Some(bluetooth::state()),
        audio: Some(audio::state()),
        brightness: brightness::state(),
        wifi_version,
        bluetooth_version: bluetooth::version(),
        media: Some(media::state()),
        battery: Some(battery::state()),
        windows: open_windows::list(),
        sessions: audio::sessions(),
        outputs: audio::outputs().unwrap_or_default(),
    }
}

fn exe_icon(exe: &str, size: i32) -> Option<IconPixels> {
    if crate::env_on("HUE_NO_ICONS") {
        return None;
    }
    // Direct shell32 extraction first; the factory stack is the fallback.
    if let Some(pixels) = unsafe { indexer::load_icon_path(exe, size) } {
        return Some(pixels);
    }
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(exe), None).ok()?;
        indexer::load_icon(&item, size)
    }
}

fn row(title: impl Into<String>, subtitle: impl Into<String>, action: Action) -> ResultItem {
    ResultItem::new(Kind::Command, title, subtitle, action)
}

fn open(title: &str, link: &str) -> ResultItem {
    row(title, crate::i18n::tr("Windows Settings"), Action::Open(link.into()))
        .glyph(glyph::SETTINGS)
        .verb(crate::i18n::tr("Open"))
}

/// Whether the query lists open windows instead of searching.
pub fn is_window_query(query: &str) -> bool {
    query
        .trim_start()
        .get(..WINDOW_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(WINDOW_PREFIX))
}

/// Command results for `query`, shown above apps.
pub fn search(query: &str, state: &State) -> Vec<ResultItem> {
    // "w" alone is the start of many queries; only "w " lists windows.
    let lower = query.trim_start().to_lowercase();
    if let Some(filter) = lower.strip_prefix(WINDOW_PREFIX) {
        return window_items(filter.trim(), &state.windows);
    }
    let query = lower.trim_end();
    if query.is_empty() || query.starts_with(['>', '?']) {
        return Vec::new();
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut items = Vec::new();
    items.extend(setting_actions(query, state));
    items.extend(wifi_items(&words, state.wifi.as_ref()));
    items.extend(bluetooth_items(&words, state.bluetooth.as_ref()));
    items.extend(volume_items(&words, state.audio.as_ref()));
    items.extend(media_items(&words, state.media.as_ref()));
    items.extend(power_items(query));
    items.extend(wisp_settings_item(query));
    items.extend(quit_item(query));
    items.extend(time_items(&words));
    for (title, link) in settings::find(query) {
        let duplicate = items
            .iter()
            .any(|item| matches!(&item.action, Action::Open(l) if l == link));
        if !duplicate {
            items.push(open(title, link));
        }
    }
    items
}

/// Splits `[name, on|off]`. `None` if the query has other words.
fn toggle_target<'a>(words: &[&'a str]) -> Option<(&'a str, Option<bool>)> {
    match words {
        [name] => Some((name, None)),
        [name, "on"] => Some((name, Some(true))),
        [name, "off"] => Some((name, Some(false))),
        _ => None,
    }
}

/// A row for a radio such as Wi-Fi: its state, toggled by Enter.
/// `on` and `detail` come from the state; `None` while it is unknown.
fn radio_item(
    name: &str,
    state: Option<Option<(bool, String)>>,
    target: Option<bool>,
    power: fn(bool) -> Command,
    drill: Drill,
    settings: &str,
) -> ResultItem {
    let name = crate::i18n::tr(name);
    match state {
        None => row(name, crate::i18n::tr("Checking…"), Action::Open(settings.into()))
            .verb(crate::i18n::tr("Open")),
        Some(None) => row(
            name,
            crate::i18n::fmt("This PC has no {name} adapter.", &[("name", &name)]),
            Action::Open(settings.into()),
        )
        .verb(crate::i18n::tr("Open")),
        Some(Some((on, detail))) => match target {
            Some(target) => {
                let title = if target {
                    crate::i18n::fmt("Turn {name} on", &[("name", &name)])
                } else {
                    crate::i18n::fmt("Turn {name} off", &[("name", &name)])
                };
                let subtitle = if on == target {
                    if on {
                        crate::i18n::fmt("{name} is already on", &[("name", &name)])
                    } else {
                        crate::i18n::fmt("{name} is already off", &[("name", &name)])
                    }
                } else if detail.is_empty() {
                    crate::i18n::fmt("{name} is off", &[("name", &name)])
                } else {
                    detail
                };
                row(title, subtitle, Action::Command(power(target)))
                    .verb(crate::i18n::tr(if target { "Turn off" } else { "Turn on" }))
            }
            None => {
                let word = crate::i18n::tr(if on { "On" } else { "Off" });
                let tab =
                    crate::i18n::fmt("Tab for {what}", &[("what", &drill.title().to_lowercase())]);
                let mut item = row(
                    format!("{name} · {word}"),
                    if detail.is_empty() {
                        tab
                    } else {
                        format!("{detail} · {tab}")
                    },
                    Action::Command(power(!on)),
                )
                .verb(crate::i18n::tr(if on { "Turn off" } else { "Turn on" }));
                if on {
                    let start = format!("{name} · ").encode_utf16().count() as u32;
                    item.highlights = vec![(start, word.encode_utf16().count() as u32)];
                }
                item.drill = Some(drill);
                item
            }
        },
    }
}

fn wifi_items(words: &[&str], state: Option<&Option<wifi::State>>) -> Vec<ResultItem> {
    let Some((name, target)) = toggle_target(words) else {
        return Vec::new();
    };
    if name.chars().count() < 2 || !WIFI_KEYWORDS.iter().any(|keyword| keyword.starts_with(name)) {
        return Vec::new();
    }
    let state = state.map(|s| {
        s.as_ref().map(|s| {
            let detail = match &s.network {
                Some(network) => {
                    crate::i18n::fmt("Connected to {device}", &[("device", &network.as_str())])
                }
                None if s.on => crate::i18n::tr("Not connected").into(),
                None => String::new(),
            };
            (s.on, detail)
        })
    });
    vec![
        radio_item(
            "Wi-Fi",
            state,
            target,
            Command::WifiPower,
            Drill::WifiNetworks,
            WIFI_SETTINGS,
        )
        .glyph(glyph::WIFI),
        open(crate::i18n::tr("Wi-Fi settings"), WIFI_SETTINGS),
    ]
}

fn bluetooth_items(words: &[&str], state: Option<&Option<bluetooth::State>>) -> Vec<ResultItem> {
    let Some((name, target)) = toggle_target(words) else {
        return Vec::new();
    };
    if name != "bt" && !(name.len() >= 3 && "bluetooth".starts_with(name)) {
        return Vec::new();
    }
    let state = state.map(|s| {
        s.as_ref().map(|s| {
            let detail = match s.connected.as_slice() {
                _ if !s.on => String::new(),
                [] => crate::i18n::tr("No devices connected").into(),
                [one] => crate::i18n::fmt("Connected to {device}", &[("device", &one.as_str())]),
                [first, rest @ ..] => crate::i18n::fmt(
                    "Connected to {first} and {more} more",
                    &[("first", &first.as_str()), ("more", &rest.len().to_string())],
                ),
            };
            (s.on, detail)
        })
    });
    vec![
        radio_item(
            "Bluetooth",
            state,
            target,
            Command::BluetoothPower,
            Drill::BluetoothDevices,
            BLUETOOTH_SETTINGS,
        )
        .glyph(glyph::BLUETOOTH),
        open(crate::i18n::tr("Bluetooth settings"), BLUETOOTH_SETTINGS),
    ]
}

fn volume_items(words: &[&str], state: Option<&Option<audio::State>>) -> Vec<ResultItem> {
    let (name, argument) = match words {
        [name] => (*name, None),
        [name, argument] => (*name, Some(*argument)),
        _ => return Vec::new(),
    };
    let Some(Some(audio)) = state else {
        return Vec::new();
    };
    let now = if audio.muted {
        crate::i18n::fmt("Muted · {device}", &[("device", &audio.device)])
    } else {
        crate::i18n::fmt(
            "Now {volume}% · {device}",
            &[("volume", &audio.volume), ("device", &audio.device)],
        )
    };
    let set = |percent: u32| {
        let percent = percent.min(100);
        row(
            crate::i18n::fmt("Set volume to {percent}%", &[("percent", &percent)]),
            now.clone(),
            Action::Command(Command::Volume(percent)),
        )
        .glyph(glyph::VOLUME)
        .verb(crate::i18n::tr("Set"))
    };
    let mute = |muted: bool| {
        let (title, verb, glyph) = if muted {
            (crate::i18n::tr("Mute"), crate::i18n::tr("Mute"), glyph::MUTED)
        } else {
            (crate::i18n::tr("Unmute"), crate::i18n::tr("Unmute"), glyph::VOLUME)
        };
        row(title, now.clone(), Action::Command(Command::Mute(muted)))
            .glyph(glyph)
            .verb(verb)
    };
    match (name, argument) {
        ("mute", None) => return vec![mute(true)],
        ("unmute", None) => return vec![mute(false)],
        _ => {}
    }
    if !(name == "vol" || (name.len() >= 3 && "volume".starts_with(name))) {
        return Vec::new();
    }
    match argument {
        None => {
            let title = if audio.muted {
                crate::i18n::tr("Volume · Muted").to_string()
            } else {
                crate::i18n::fmt("Volume · {volume}%", &[("volume", &audio.volume)])
            };
            let mut item = row(
                title,
                format!(
                    "{} · {}",
                    audio.device,
                    crate::i18n::fmt(
                        "Tab for {what}",
                        &[("what", &crate::i18n::tr("Output devices"))]
                    )
                ),
                Action::Command(Command::Mute(!audio.muted)),
            )
            .glyph(if audio.muted { glyph::MUTED } else { glyph::VOLUME })
            .verb(if audio.muted {
                crate::i18n::tr("Unmute")
            } else {
                crate::i18n::tr("Mute")
            });
            item.drill = Some(Drill::AudioOutputs);
            vec![item, open(crate::i18n::tr("Sound settings"), SOUND_SETTINGS)]
        }
        Some("up") => vec![set(audio.volume + 10)],
        Some("down") => vec![set(audio.volume.saturating_sub(10))],
        Some("mute") => vec![mute(true)],
        Some("unmute") => vec![mute(false)],
        Some(value) => {
            let value = value.trim_end_matches('%');
            if let Some(step) = value.strip_prefix('+').and_then(|v| v.parse::<u32>().ok()) {
                vec![set(audio.volume + step)]
            } else if let Some(step) = value.strip_prefix('-').and_then(|v| v.parse::<u32>().ok()) {
                vec![set(audio.volume.saturating_sub(step))]
            } else if let Ok(percent) = value.parse::<u32>() {
                vec![set(percent)]
            } else {
                Vec::new()
            }
        }
    }
}

fn media_items(words: &[&str], state: Option<&Option<media::State>>) -> Vec<ResultItem> {
    let [name] = words else {
        return Vec::new();
    };
    let Some(Some(media)) = state else {
        // Nothing to control. Only "media" and "music" say so.
        return if matches!(*name, "media" | "music") {
            vec![
                row(crate::i18n::tr("Nothing is playing"), "", Action::None)
                    .glyph(glyph::PLAY)
                    .verb(""),
            ]
        } else {
            Vec::new()
        };
    };
    let track = [media.title.as_str(), media.artist.as_str(), media.app.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let control = |title: &str, control: Control, glyph: &'static str, verb: &'static str| {
        row(title, track.clone(), Action::Command(Command::Media(control)))
            .glyph(glyph)
            .verb(verb)
    };
    // One play/pause toggle for whatever is playing, under every name.
    let status = if media.playing {
        crate::i18n::tr("Playing")
    } else {
        crate::i18n::tr("Paused")
    };
    let toggle = row(
        if media.title.is_empty() {
            status
        } else {
            media.title.as_str()
        },
        [media.artist.as_str(), media.app.as_str(), status]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        Action::Command(Command::Media(Control::toggle(media.playing))),
    )
    .glyph(if media.playing { glyph::PAUSE } else { glyph::PLAY })
    .verb(if media.playing {
        crate::i18n::tr("Pause")
    } else {
        crate::i18n::tr("Play")
    });
    match *name {
        "play" | "resume" | "pause" => vec![toggle],
        "next" | "skip" => vec![control(
            crate::i18n::tr("Next track"),
            Control::Next,
            glyph::NEXT,
            crate::i18n::tr("Next"),
        )],
        "previous" | "prev" => vec![control(
            crate::i18n::tr("Previous track"),
            Control::Previous,
            glyph::PREVIOUS,
            crate::i18n::tr("Previous"),
        )],
        "media" | "music" => vec![
            toggle,
            control(
                crate::i18n::tr("Next track"),
                Control::Next,
                glyph::NEXT,
                crate::i18n::tr("Next"),
            ),
            control(
                crate::i18n::tr("Previous track"),
                Control::Previous,
                glyph::PREVIOUS,
                crate::i18n::tr("Previous"),
            ),
        ],
        _ => Vec::new(),
    }
}

fn power_items(query: &str) -> Vec<ResultItem> {
    let asks_hibernate = Power::Hibernate
        .keywords()
        .iter()
        .any(|keyword| keyword.starts_with(query));
    power_items_with_capability(query, asks_hibernate && power::can_hibernate())
}

fn power_items_with_capability(query: &str, can_hibernate: bool) -> Vec<ResultItem> {
    if query.chars().count() < 3 {
        return Vec::new();
    }
    Power::ALL
        .into_iter()
        .filter(|p| *p != Power::Hibernate || can_hibernate)
        .filter(|p| p.keywords().iter().any(|keyword| keyword.starts_with(query)))
        .map(|p| {
            let subtitle = if p.needs_confirmation() {
                format!(
                    "{} · {}",
                    crate::i18n::tr(p.description()),
                    crate::i18n::tr("Press Enter twice")
                )
            } else {
                crate::i18n::tr(p.description()).to_string()
            };
            row(
                crate::i18n::tr(p.title()),
                subtitle,
                Action::Command(Command::Power(p)),
            )
            .glyph(p.glyph())
            .verb(crate::i18n::tr(p.title()))
        })
        .collect()
}

/// Huangyee's own Settings, for `wisp`, `settings` or `wisp settings`, so they
/// don't need the tray icon, which is hidden with the taskbar.
fn wisp_settings_item(query: &str) -> Option<ResultItem> {
    if query.chars().count() < 3 {
        return None;
    }
    let name = crate::channel::NAME.to_lowercase();
    let matches = [
        "wisp",
        "wisp settings",
        "settings",
        "preferences",
        &name,
        &format!("{name} settings"),
    ]
    .iter()
    .any(|keyword| keyword.starts_with(query));
    matches.then(|| {
        row(
            format!("{} {}", crate::channel::NAME, crate::i18n::tr("Settings")),
            crate::i18n::tr("Theme, shortcut, dock and more"),
            Action::Command(Command::HuangyeeSettings),
        )
        .glyph(glyph::SETTINGS)
        .verb(crate::i18n::tr("Open"))
    })
}

/// The tray icon is hidden with the taskbar, so the launcher offers Quit too.
fn quit_item(query: &str) -> Option<ResultItem> {
    if query.chars().count() < 3 {
        return None;
    }
    let name = crate::channel::NAME.to_lowercase();
    let matches = ["quit", "exit"]
        .iter()
        .any(|verb| verb.starts_with(query) || format!("{verb} {name}").starts_with(query));
    matches.then(|| {
        let title = format!("{} {}", crate::i18n::tr("Quit"), crate::channel::NAME);
        row(
            &title,
            crate::i18n::tr("Closes the launcher and restores the taskbar"),
            Action::Command(Command::Quit),
        )
        .glyph(glyph::CLOSE)
        .verb(crate::i18n::tr("Quit"))
    })
}

/// `time`, `date`, `time tokyo`, `time in tokyo` and `tokyo time`.
fn time_items(words: &[&str]) -> Vec<ResultItem> {
    let place = match words {
        ["time"] | ["now"] => {
            let now = time::local();
            return vec![
                row(
                    format!("{} · {}", now.time(), now.short_date()),
                    crate::i18n::fmt(
                        "{query} · Enter to copy",
                        &[("query", &crate::i18n::tr("Local time"))],
                    ),
                    Action::Copy(now.time()),
                )
                .glyph(glyph::CLOCK)
                .verb(crate::i18n::tr("Copy")),
            ];
        }
        ["date"] | ["today"] => {
            let date = time::local().long_date();
            return vec![
                row(
                    date.clone(),
                    crate::i18n::fmt(
                        "{query} · Enter to copy",
                        &[("query", &crate::i18n::tr("Today"))],
                    ),
                    Action::Copy(date),
                )
                .glyph(glyph::CALENDAR)
                .verb(crate::i18n::tr("Copy")),
            ];
        }
        ["time", "in", place @ ..] | ["time", place @ ..] => place.join(" "),
        [place @ .., "time"] if !place.is_empty() => place.join(" "),
        _ => return Vec::new(),
    };
    time::find(&place)
        .into_iter()
        .filter_map(|(zone, city)| {
            let clock = time::in_zone(zone)?;
            Some(
                row(
                    format!("{} · {}", clock.time(), clock.short_date()),
                    format!("{city} · {}", clock.difference()),
                    Action::Copy(clock.time()),
                )
                .glyph(glyph::CLOCK)
                .verb(crate::i18n::tr("Copy")),
            )
        })
        .collect()
}

fn window_items(filter: &str, windows: &[open_windows::Window]) -> Vec<ResultItem> {
    let words: Vec<&str> = filter.split_whitespace().collect();
    windows
        .iter()
        .filter(|w| {
            let text = format!("{} {}", w.title, open_windows::program_name(&w.exe)).to_lowercase();
            words.iter().all(|word| text.contains(word))
        })
        .take(MAX_WINDOWS)
        .map(|w| {
            let mut item = row(
                w.title.clone(),
                open_windows::program_name(&w.exe),
                Action::Command(Command::FocusWindow(w.hwnd)),
            )
            .glyph(glyph::WINDOW)
            .verb(crate::i18n::tr("Switch"));
            item.icon = w.icon_key();
            item
        })
        .collect()
}

/// The row shown while a list loads.
pub fn loading(drill: Drill) -> ResultItem {
    let title = match drill {
        Drill::WifiNetworks => crate::i18n::tr("Looking for networks…"),
        Drill::BluetoothDevices => crate::i18n::tr("Looking for devices…"),
        Drill::AudioOutputs => crate::i18n::tr("Looking for output devices…"),
    };
    row(title, "", Action::None).glyph(drill.glyph()).verb("")
}

/// Builds a list that Tab opened. Runs on the worker thread.
fn list_items(drill: Drill) -> Vec<ResultItem> {
    match drill {
        Drill::WifiNetworks => network_items(Some(&wifi::state()), Some(&wifi::networks())),
        Drill::BluetoothDevices => device_items(bluetooth::state()),
        Drill::AudioOutputs => output_items(audio::outputs()),
    }
}

/// Rows for the Wi-Fi network list. `networks` is `None` while loading.
pub fn network_items(
    state: Option<&Option<wifi::State>>,
    networks: Option<&Result<wifi::Networks, String>>,
) -> Vec<ResultItem> {
    if let Some(Some(state)) = state
        && !state.on
    {
        return vec![
            row(
                crate::i18n::fmt(
                    "{name} is off",
                    &[("name", &crate::i18n::tr("Wi-Fi"))],
                ),
                crate::i18n::tr("Turn it on to see networks"),
                Action::Command(Command::WifiPower(true)),
            )
            .glyph(glyph::WIFI)
            .verb(crate::i18n::tr("Turn on")),
        ];
    }
    let networks = match networks {
        None => return vec![loading(Drill::WifiNetworks)],
        Some(Err(error)) => {
            return vec![
                row(
                    crate::i18n::tr("Cannot list networks"),
                    error,
                    Action::Open(WIFI_SETTINGS.into()),
                )
                .glyph(glyph::WIFI)
                .verb(crate::i18n::tr("Open")),
            ];
        }
        Some(Ok(networks)) => networks,
    };
    let mut items: Vec<ResultItem> = networks
        .list
        .iter()
        .map(|network| {
            let mut details = vec![if network.connected {
                crate::i18n::tr("Connected")
            } else if network.profile.is_some() {
                crate::i18n::tr("Saved")
            } else {
                crate::i18n::tr("New")
            }];
            // Without location access, saved networks have no security details.
            if !networks.location_off {
                details.push(if network.secured {
                    crate::i18n::tr("secured")
                } else {
                    crate::i18n::tr("open")
                });
            }
            let mut subtitle = details.join(" · ");
            if let Some(signal) = network.signal {
                subtitle.push_str(&format!(
                    " · {}",
                    crate::i18n::fmt("{signal}% signal", &[("signal", &signal)])
                ));
            }
            let (action, verb) = match &network.profile {
                _ if network.connected => (
                    Action::Open(WIFI_SETTINGS.into()),
                    crate::i18n::tr("Settings"),
                ),
                Some(profile) => (
                    Action::Command(Command::WifiConnect(profile.clone())),
                    crate::i18n::tr("Connect"),
                ),
                None => (Action::Open(NETWORK_FLYOUT.into()), crate::i18n::tr("Connect")),
            };
            let glyph = if network.connected {
                glyph::CHECK
            } else if network.secured {
                glyph::LOCK
            } else {
                glyph::OPEN
            };
            row(network.name.clone(), subtitle, action).glyph(glyph).verb(verb)
        })
        .collect();
    if networks.location_off {
        items.push(
            row(
                crate::i18n::tr("Show networks nearby"),
                crate::i18n::tr("Windows needs location access to list nearby Wi-Fi networks"),
                Action::Open(LOCATION_SETTINGS.into()),
            )
            .glyph(glyph::LOCATION)
            .verb(crate::i18n::tr("Open")),
        );
    }
    items
}

/// Paired Bluetooth devices. Windows has no API to connect a paired device,
/// so Enter opens Bluetooth settings.
fn device_items(state: Option<bluetooth::State>) -> Vec<ResultItem> {
    match state {
        None => vec![open(
            &crate::i18n::fmt(
                "This PC has no {name} adapter.",
                &[("name", &crate::i18n::tr("Bluetooth"))],
            ),
            BLUETOOTH_SETTINGS,
        )],
        Some(state) if !state.on => vec![
            row(
                crate::i18n::fmt(
                    "{name} is off",
                    &[("name", &crate::i18n::tr("Bluetooth"))],
                ),
                crate::i18n::tr("Turn it on to see devices"),
                Action::Command(Command::BluetoothPower(true)),
            )
            .glyph(glyph::BLUETOOTH)
            .verb(crate::i18n::tr("Turn on")),
        ],
        Some(_) => {
            let devices = bluetooth::devices();
            if devices.is_empty() {
                return vec![open(crate::i18n::tr("No paired devices"), BLUETOOTH_SETTINGS)];
            }
            devices
                .into_iter()
                .map(|device| {
                    let (subtitle, glyph) = if device.connected {
                        (
                            crate::i18n::tr("Connected · Enter for Bluetooth settings"),
                            glyph::CHECK,
                        )
                    } else {
                        (
                            crate::i18n::tr("Paired · Enter for Bluetooth settings"),
                            glyph::BLUETOOTH,
                        )
                    };
                    row(device.name, subtitle, Action::Open(BLUETOOTH_SETTINGS.into()))
                        .glyph(glyph)
                        .verb(crate::i18n::tr("Settings"))
                })
                .collect()
        }
    }
}

fn output_items(outputs: Result<Vec<audio::Output>, String>) -> Vec<ResultItem> {
    match outputs {
        Err(error) => vec![open(
            &crate::i18n::fmt(
                "Cannot list output devices: {error}",
                &[("error", &error)]
            ),
            SOUND_SETTINGS,
        )],
        Ok(outputs) if outputs.is_empty() => {
            vec![open(crate::i18n::tr("No output devices"), SOUND_SETTINGS)]
        }
        Ok(outputs) => outputs
            .into_iter()
            .map(|output| {
                if output.default {
                    row(
                        output.name,
                        crate::i18n::tr("In use"),
                        Action::Open(SOUND_SETTINGS.into()),
                    )
                    .glyph(glyph::CHECK)
                    .verb(crate::i18n::tr("Settings"))
                } else {
                    row(
                        output.name,
                        crate::i18n::tr("Output device"),
                        Action::Command(Command::Output(output.id)),
                    )
                    .glyph(glyph::SPEAKER)
                    .verb(crate::i18n::tr("Use"))
                }
            })
            .collect(),
    }
}

pub fn radio_on_bluetooth() -> bool {
    radio::is_on(windows::Devices::Radios::RadioKind::Bluetooth).unwrap_or(false)
}

fn setting_actions(query: &str, state: &State) -> Vec<ResultItem> {
    let mut items = Vec::new();
    if query.len() >= 3 {
        for keyword in ["night light", "nightlight", "blue light"] {
            let target = if keyword.starts_with(query) {
                state.night_light.map(|on| !on)
            } else {
                match query.strip_prefix(keyword) {
                    Some(" on") => state.night_light.map(|_| true),
                    Some(" off") => state.night_light.map(|_| false),
                    _ => None,
                }
            };
            if let (Some(target), Some(on)) = (target, state.night_light) {
                items.push(
                    row(
                        crate::i18n::fmt(
                            if target { "Turn {name} on" } else { "Turn {name} off" },
                            &[("name", &crate::i18n::tr("Night light"))],
                        ),
                        crate::i18n::fmt(
                            if on { "{name} is on" } else { "{name} is off" },
                            &[("name", &crate::i18n::tr("Night light"))],
                        ),
                        Action::Command(Command::NightLight(target)),
                    )
                    .glyph(glyph::SETTINGS),
                );
                break;
            }
        }
        // One toggle: any of these names offers the mode that isn't on now.
        if let Some(modes) = state.color_modes
            && [
                "theme",
                "toggle theme",
                "switch theme",
                "dark mode",
                "light mode",
                "color mode",
                "colour mode",
            ]
            .iter()
            .any(|keyword| keyword.starts_with(query))
        {
            let light = !modes[0];
            let current = match modes {
                [true, true] => crate::i18n::tr("Light mode is on"),
                [false, false] => crate::i18n::tr("Dark mode is on"),
                _ => crate::i18n::tr("Mixed app and system modes"),
            };
            items.push(
                row(
                    if light {
                        crate::i18n::tr("Switch to light mode")
                    } else {
                        crate::i18n::tr("Switch to dark mode")
                    },
                    current,
                    Action::Command(Command::LightMode(light)),
                )
                .glyph(glyph::SETTINGS),
            );
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_list_is_built_off_the_worker_and_asked_for_once() {
        let busy = Arc::new(AtomicBool::new(false));
        let (events, received) = channel();
        let (release, wait) = channel::<()>();
        let (notified, notifications) = channel();
        let notify = move || notified.send(()).unwrap();
        let slow = move || {
            wait.recv().unwrap();
            vec![loading(Drill::WifiNetworks)]
        };
        // Returns while the list is still being built.
        assert!(list_apart(Drill::WifiNetworks, &busy, &events, notify.clone(), slow));
        assert!(busy.load(Ordering::Acquire));
        assert!(received.try_recv().is_err());
        // A second request waits for the same list rather than building another.
        let second = || panic!("a list is already being built");
        assert!(list_apart(Drill::WifiNetworks, &busy, &events, notify.clone(), second));
        release.send(()).unwrap();
        let timeout = Duration::from_secs(10);
        let Ok(Event::List(Drill::WifiNetworks, items)) = received.recv_timeout(timeout) else {
            panic!("the list never arrived");
        };
        assert_eq!(items.len(), 1);
        notifications.recv_timeout(timeout).unwrap();
        // Once it has arrived, the next request builds a new list.
        assert!(!busy.load(Ordering::Acquire));
        assert!(list_apart(Drill::WifiNetworks, &busy, &events, notify, Vec::new));
        assert!(matches!(received.recv_timeout(timeout), Ok(Event::List(_, items)) if items.is_empty()));
    }

    fn ready() -> State {
        State {
            wifi: Some(Some(wifi::State {
                signal: None,
                on: true,
                network: Some("Home".into()),
            })),
            bluetooth: Some(Some(bluetooth::State {
                on: false,
                connected: Vec::new(),
            })),
            audio: Some(Some(audio::State {
                volume: 43,
                muted: false,
                device: "Speakers".into(),
            })),
            media: Some(Some(media::State {
                title: "Song".into(),
                artist: "Band".into(),
                app: "Spotify".into(),
                playing: true,
            })),
            windows: vec![open_windows::Window {
                hwnd: 1,
                title: "README.md - runner - Visual Studio Code".into(),
                exe: r"C:\Apps\Code.exe".into(),
            }],
            ..State::default()
        }
    }

    fn titles(query: &str, state: &State) -> Vec<String> {
        search(query, state).into_iter().map(|item| item.title).collect()
    }

    #[test]
    fn matches_wifi_keywords_and_on_off() {
        let state = ready();
        assert!(search("w", &state).is_empty());
        assert!(titles("note", &state).is_empty());
        assert!(titles("wifi please", &state).is_empty());
        for query in ["wi", "wifi", "Wi-Fi", "wireless", "wlan"] {
            assert_eq!(
                titles(query, &state)[0],
                format!("{} · {}", crate::i18n::tr("Wi-Fi"), crate::i18n::tr("On")),
                "{query}"
            );
        }
        let off = &search("wifi off", &state)[0];
        let wifi = crate::i18n::tr("Wi-Fi");
        assert_eq!(
            off.title,
            crate::i18n::fmt("Turn {name} off", &[("name", &wifi)])
        );
        assert!(matches!(off.action, Action::Command(Command::WifiPower(false))));
    }

    #[test]
    fn radio_rows_toggle_and_drill_into_lists() {
        let on = &search("wifi", &ready())[0];
        let device = crate::i18n::fmt("Connected to {device}", &[("device", &"Home")]);
        let tab = crate::i18n::fmt(
            "Tab for {what}",
            &[("what", &Drill::WifiNetworks.title().to_lowercase())],
        );
        assert_eq!(on.subtitle, format!("{device} · {tab}"));
        assert_eq!(on.enter_label(), crate::i18n::tr("Turn off"));
        assert_eq!(on.drill, Some(Drill::WifiNetworks));
        let word = crate::i18n::tr("On");
        assert_eq!(
            on.highlights,
            vec![(
                format!("{} · ", crate::i18n::tr("Wi-Fi")).encode_utf16().count() as u32,
                word.encode_utf16().count() as u32
            )]
        );
        assert_eq!(
            search("wifi", &State::default())[0].subtitle,
            crate::i18n::tr("Checking…")
        );
        let bt = &search("bt", &ready())[0];
        assert_eq!(
            bt.title,
            format!("{} · {}", crate::i18n::tr("Bluetooth"), crate::i18n::tr("Off"))
        );
        assert!(matches!(bt.action, Action::Command(Command::BluetoothPower(true))));
        assert_eq!(
            titles("blu", &ready())[0],
            format!("{} · {}", crate::i18n::tr("Bluetooth"), crate::i18n::tr("Off"))
        );
        assert!(titles("bl", &ready()).is_empty());
    }

    #[test]
    fn sets_volume_and_mutes() {
        let state = ready();
        assert_eq!(
            titles("vol", &state)[0],
            crate::i18n::fmt("Volume · {volume}%", &[("volume", &43u32)])
        );
        assert_eq!(
            titles("vol 40", &state),
            [crate::i18n::fmt("Set volume to {percent}%", &[("percent", &40u32)])]
        );
        assert_eq!(
            titles("volume 140", &state),
            [crate::i18n::fmt("Set volume to {percent}%", &[("percent", &100u32)])]
        );
        assert_eq!(
            titles("vol up", &state),
            [crate::i18n::fmt("Set volume to {percent}%", &[("percent", &53u32)])]
        );
        assert_eq!(
            titles("vol -50", &state),
            [crate::i18n::fmt("Set volume to {percent}%", &[("percent", &0u32)])]
        );
        assert_eq!(titles("mute", &state), [crate::i18n::tr("Mute")]);
        assert!(titles("vol loud", &state).is_empty());
    }

    #[test]
    fn controls_media_only_while_something_plays() {
        let state = ready();
        // Play, resume and pause all offer the same toggle as "media".
        assert_eq!(titles("pause", &state), ["Song"]);
        assert_eq!(titles("play", &state), titles("music", &state)[..1]);
        assert_eq!(search("next", &state)[0].subtitle, "Song · Band · Spotify");
        assert_eq!(titles("music", &state)[0], "Song");
        let idle = State {
            media: Some(None),
            ..ready()
        };
        assert!(titles("next", &idle).is_empty());
        assert_eq!(titles("music", &idle), [crate::i18n::tr("Nothing is playing")]);
    }

    #[test]
    fn finds_power_commands_time_and_settings() {
        let state = ready();
        assert_eq!(titles("restart", &state), [crate::i18n::tr("Restart")]);
        assert_eq!(titles("shut", &state), [crate::i18n::tr("Shut down")]);
        assert!(titles("re", &state).is_empty());
        let quit = format!("{} {}", crate::i18n::tr("Quit"), crate::channel::NAME);
        assert_eq!(titles("quit", &state), [quit.clone()]);
        assert_eq!(titles("exit wi", &state), [quit]);
        let settings = format!("{} {}", crate::channel::NAME, crate::i18n::tr("Settings"));
        for query in [
            "wisp",
            "wis",
            "wisp settings",
            "wisp set",
            "settings",
            "sett",
            "preferences",
        ] {
            assert!(titles(query, &state).contains(&settings), "{query}");
        }
        assert!(!titles("se", &state).contains(&settings));
        assert!(!titles("wifi", &state).contains(&settings));
        assert_eq!(
            search("lock", &state)[0].subtitle,
            crate::i18n::tr("Locks the PC")
        );
        assert_eq!(
            search("restart", &state)[0].subtitle,
            format!(
                "{} · {}",
                crate::i18n::tr("Restarts the PC"),
                crate::i18n::tr("Press Enter twice")
            )
        );
        assert!(search("time", &state)[0].title.contains(" · "));
        assert_eq!(search("time tokyo", &state)[0].glyph, Some(glyph::CLOCK));
        assert!(search("time tokyo", &state)[0].subtitle.starts_with("Tokyo · "));
        assert!(search("time vienna", &state)[0].subtitle.starts_with("Vienna · "));
        assert_eq!(titles("display", &state), ["Display"]);
        // The Bluetooth command already links to its settings page, so the
        // matching Settings page is not listed again.
        assert_eq!(
            titles("bluetooth", &state),
            [
                format!("{} · {}", crate::i18n::tr("Bluetooth"), crate::i18n::tr("Off")),
                crate::i18n::tr("Bluetooth settings").to_string(),
            ]
        );
    }

    #[test]
    fn hibernate_keywords_only_match_when_capable() {
        for query in ["hib", "hiber", "hibernate", "hibernation"] {
            let items = power_items_with_capability(query, true);
            assert_eq!(items.len(), 1, "{query}");
            assert_eq!(items[0].title, crate::i18n::tr("Hibernate"));
            assert_eq!(
                items[0].subtitle,
                crate::i18n::tr("Saves your session and turns off the PC")
            );
            assert!(matches!(
                items[0].action,
                Action::Command(Command::Power(Power::Hibernate))
            ));
            assert!(!Command::Power(Power::Hibernate).stays_open());
            assert!(power_items_with_capability(query, false).is_empty(), "{query}");
        }
        assert!(power_items_with_capability("hi", true).is_empty());
        assert!(power_items_with_capability("hibernate please", true).is_empty());
        assert_eq!(
            power_items_with_capability("sleep", false)[0].title,
            crate::i18n::tr("Sleep")
        );
        assert!(!Power::Hibernate.needs_confirmation());
        assert!(Power::ShutDown.needs_confirmation());
        assert!(Power::Restart.needs_confirmation());
    }

    #[test]
    fn lists_windows_after_w() {
        let state = ready();
        assert!(is_window_query("w code"));
        assert!(is_window_query("  W code"));
        assert!(!is_window_query("wifi"));
        assert!(!is_window_query("w"));
        // A first letter of more than one byte is not cut in half.
        assert!(!is_window_query("é"));
        assert_eq!(search("  W CODE ", &state).len(), 1);
        assert_eq!(
            titles(" WiFi ", &state)[0],
            format!("{} · {}", crate::i18n::tr("Wi-Fi"), crate::i18n::tr("On"))
        );
        let items = search("w code", &state);
        assert_eq!(items[0].subtitle, "Code");
        assert_eq!(items[0].icon.as_deref(), Some(r"exe:c:\apps\code.exe"));
        assert!(search("w zzz", &state).is_empty());
        assert_eq!(search("w ", &state).len(), 1);
    }

    #[test]
    fn network_rows_connect_saved_networks() {
        let state = ready();
        let networks = Ok(wifi::Networks {
            list: vec![
                wifi::Network {
                    name: "Home".into(),
                    profile: Some("Home".into()),
                    connected: true,
                    secured: true,
                    signal: Some(80),
                },
                wifi::Network {
                    name: "Office".into(),
                    profile: Some("Office".into()),
                    connected: false,
                    secured: true,
                    signal: None,
                },
            ],
            location_off: true,
        });
        let items = network_items(state.wifi.as_ref(), Some(&networks));
        assert_eq!(
            items[0].subtitle,
            format!(
                "{} · {}",
                crate::i18n::tr("Connected"),
                crate::i18n::fmt("{signal}% signal", &[("signal", &80u32)])
            )
        );
        assert_eq!(items[1].subtitle, crate::i18n::tr("Saved"));
        assert!(matches!(&items[1].action, Action::Command(Command::WifiConnect(p)) if p == "Office"));
        assert_eq!(
            items.last().unwrap().title,
            crate::i18n::tr("Show networks nearby")
        );
        assert_eq!(
            network_items(state.wifi.as_ref(), None)[0].title,
            crate::i18n::tr("Looking for networks…")
        );
    }
}

#[cfg(test)]
mod system_action_tests {
    use super::*;
    #[test]
    fn night_light_keeps_settings_and_hides_unreadable_toggle() {
        let mut state = State::default();
        assert!(
            search("night light", &state)
                .iter()
                .all(|i| !matches!(i.action, Action::Command(Command::NightLight(_))))
        );
        assert!(
            search("night light", &state)
                .iter()
                .any(|i| matches!(&i.action, Action::Open(uri) if uri == "ms-settings:nightlight"))
        );
        for on in [false, true] {
            state.night_light = Some(on);
            let rows = search("night light", &state);
            assert_eq!(
                rows[0].title,
                crate::i18n::fmt(
                    if on { "Turn {name} off" } else { "Turn {name} on" },
                    &[("name", &crate::i18n::tr("Night light"))]
                )
            );
            assert!(matches!(rows[0].action, Action::Command(Command::NightLight(target)) if target != on));
            assert!(matches!(
                search("night light off", &state)[0].action,
                Action::Command(Command::NightLight(false))
            ));
        }
        for (query, target) in [("nightlight on", true), ("blue light off", false)] {
            assert!(matches!(
                search(query, &state)[0].action,
                Action::Command(Command::NightLight(on)) if on == target
            ));
        }
        assert!(
            search("night light nonsense", &state)
                .iter()
                .all(|i| !matches!(i.action, Action::Command(Command::NightLight(_))))
        );
    }
    #[test]
    fn only_the_latest_toggle_of_a_kind_runs() {
        let (send, requests) = channel();
        let mut queued = VecDeque::new();
        send.send(Request::Run(Command::NightLight(true))).unwrap();
        send.send(Request::Run(Command::LightMode(true))).unwrap();
        // A newer theme request is waiting: skip this one.
        assert!(superseded(&Command::LightMode(false), &requests, &mut queued));
        // Consume the unrelated request before checking the remaining theme request.
        queued.pop_front();
        assert!(!superseded(&Command::NightLight(true), &requests, &mut queued));
        queued.pop_front();
        assert!(!superseded(&Command::LightMode(true), &requests, &mut queued));
        queued.clear();
        send.send(Request::Run(Command::PowerSaver(false))).unwrap();
        assert!(superseded(&Command::PowerSaver(true), &requests, &mut queued));
        // Radios, volume and mute: the latest press wins too.
        queued.clear();
        send.send(Request::Run(Command::BluetoothPower(false))).unwrap();
        assert!(superseded(&Command::BluetoothPower(true), &requests, &mut queued));
        assert!(!superseded(&Command::WifiPower(true), &requests, &mut queued));
        // Per-app volume only replaces the same app.
        queued.clear();
        send.send(Request::Run(Command::AppVolume { pid: 7, percent: 30 }))
            .unwrap();
        assert!(!superseded(
            &Command::AppVolume { pid: 8, percent: 50 },
            &requests,
            &mut queued
        ));
        assert!(superseded(
            &Command::AppVolume { pid: 7, percent: 50 },
            &requests,
            &mut queued
        ));
        // Play and pause replace each other; track skips count every press.
        queued.clear();
        send.send(Request::Run(Command::Media(media::Control::Pause))).unwrap();
        assert!(superseded(
            &Command::Media(media::Control::Play),
            &requests,
            &mut queued
        ));
        queued.clear();
        send.send(Request::Run(Command::Media(media::Control::Next))).unwrap();
        assert!(!superseded(
            &Command::Media(media::Control::Next),
            &requests,
            &mut queued
        ));
    }
    #[test]
    fn color_mode_is_one_toggle_under_every_name() {
        for (modes, light, subtitle) in [
            ([true, true], false, crate::i18n::tr("Light mode is on")),
            ([false, false], true, crate::i18n::tr("Dark mode is on")),
            ([true, false], false, crate::i18n::tr("Mixed app and system modes")),
        ] {
            let state = State {
                color_modes: Some(modes),
                ..State::default()
            };
            for query in ["theme", "dark", "dark mode", "light mode", "toggle theme"] {
                let rows: Vec<_> = search(query, &state)
                    .into_iter()
                    .filter(|i| matches!(i.action, Action::Command(Command::LightMode(_))))
                    .collect();
                assert_eq!(rows.len(), 1, "{query}");
                assert!(matches!(rows[0].action, Action::Command(Command::LightMode(target)) if target == light));
                assert_eq!(rows[0].subtitle, subtitle);
            }
        }
    }
}
