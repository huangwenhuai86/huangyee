use super::*;
use windows::Win32::UI::Shell::*;
const PRESETS: [&str; 9] = [
    "#000000FF",
    "#0F172ABF",
    "#1E3A8ABF",
    "#0F766EBF",
    "#166534BF",
    "#6B21A8BF",
    "#9F1239BF",
    "#B45309BF",
    "#475569BF",
];
impl Settings {
    pub(super) fn page_rows(&self, rows: &mut Vec<Control>) {
        let c = &self.config;
        let edge = crate::dock::logic::Edge::parse(&c.dock_edge);
        let edge_name = match edge {
            crate::dock::logic::Edge::Bottom => crate::i18n::tr("Bottom"),
            crate::dock::logic::Edge::Left => crate::i18n::tr("Left"),
            crate::dock::logic::Edge::Right => crate::i18n::tr("Right"),
        };
        let mut add =
            |id: &str, label: &str, hint: &str, kind: Kind| rows.push(Control::new(id, label, hint, kind, true));
        if let Some(step) = self.welcome {
            if step == 0 {
                add(
                    "intro",
                    &crate::i18n::fmt(
                        crate::i18n::tr("Move the pointer to the {edge} edge of the screen to see the dock. Press the shortcut, type a few letters of an app or file, and press Enter."),
                        &[("edge", &edge_name)],
                    ),
                    "",
                    Kind::Heading,
                );
            }
            if step < 2 {
                add("hotkey", crate::i18n::tr("Shortcut"), "", Kind::Text(c.hotkey.clone()));
                add(
                    "record",
                    "",
                    "",
                    Kind::Button(
                        if self.recording {
                            crate::i18n::tr("Press a shortcut...").into()
                        } else {
                            crate::i18n::tr("Record").into()
                        }
                    ),
                );
                add(
                    "win_key",
                    crate::i18n::tr("Use Win key"),
                    crate::i18n::tr("Tap the Windows key alone to open Wisp instead of Start."),
                    Kind::Toggle(c.win_key),
                );
                if !c.win_key && system::has_shortcut_conflict(&c.hotkey, self.conflict) {
                    add(
                        "warning",
                        crate::i18n::tr("PowerToys Run also uses Alt+Space."),
                        crate::i18n::tr("Turn it off in PowerToys Settings, or choose another shortcut."),
                        Kind::Heading,
                    );
                }
            } else {
                add("autostart", crate::i18n::tr("Start with Windows"), "", Kind::Toggle(self.autostart));
                add(
                    "tray-hint",
                    crate::i18n::tr("To change settings later, right-click the Wisp icon in the notification area and select Settings. With the dock, the icon is behind the \u{2304} button."),
                    "",
                    Kind::Heading,
                );
            }
            if step > 0 {
                add("back", "", "", Kind::Button(crate::i18n::tr("Back").into()));
            }
            add(
                "next",
                "",
                "",
                Kind::Button(if step == 2 { crate::i18n::tr("Done") } else { crate::i18n::tr("Next step") }.into()),
            );
            for row in rows.iter_mut().skip(4) {
                if matches!(row.id.as_str(), "hotkey" | "record") {
                    row.enabled = !c.win_key;
                }
                if row.id == "next" {
                    row.enabled = self.error.is_none();
                }
            }
            return;
        }
        match self.page {
            1 => {
                add("look", crate::i18n::tr("Look"), "", Kind::Heading);
                for (id, label, hint, values, current) in [
                    (
                        "theme",
                        crate::i18n::tr("Theme"),
                        "",
                        vec![
                            ("system", crate::i18n::tr("System")),
                            ("dark", crate::i18n::tr("Dark")),
                            ("light", crate::i18n::tr("Light")),
                        ],
                        c.theme.name(),
                    ),
                    (
                        "backdrop",
                        crate::i18n::tr("Backdrop"),
                        crate::i18n::tr("Acrylic and Mica blur what is behind the launcher and fade in. Solid appears at once."),
                        vec![
                            ("acrylic", crate::i18n::tr("Acrylic")),
                            ("mica", crate::i18n::tr("Mica")),
                            ("solid", crate::i18n::tr("Solid")),
                        ],
                        c.backdrop.name(),
                    ),
                ] {
                    let selected = values.iter().position(|(v, _)| *v == current).unwrap_or(0);
                    add(
                        id,
                        label,
                        hint,
                        Kind::Select {
                            choices: values.into_iter().map(|(v, l)| (v.into(), l.into())).collect(),
                            selected,
                        },
                    );
                }
                add(
                    "transparency",
                    crate::i18n::tr("Transparency"),
                    crate::i18n::tr("How much of Acrylic or Mica shows through. Solid ignores it."),
                    Kind::Slider {
                        value: i64::from(c.transparency),
                        min: 0,
                        max: 100,
                    },
                );
                // The Windows accent, a few named colors, and a color set in config.toml.
                let mut choices: Vec<(String, String)> =
                    std::iter::once(("", crate::i18n::tr("Windows accent")))
                    .chain(HIGHLIGHTS.iter().copied())
                    .map(|(value, label)| (value.into(), crate::i18n::tr(label).into()))
                    .collect();
                let current = c.highlight_color.trim().to_uppercase();
                if !current.is_empty() && !choices.iter().any(|(value, _)| *value == current) {
                    choices.push((
                        current.clone(),
                        crate::i18n::fmt(crate::i18n::tr("Custom {color}"), &[("color", &current)]),
                    ));
                }
                let selected = choices.iter().position(|(value, _)| *value == current).unwrap_or(0);
                add(
                    "highlight_color",
                    crate::i18n::tr("Highlight color"),
                    crate::i18n::tr("Selected rows, matched letters, switches and sliders."),
                    Kind::Select { choices, selected },
                );
                add(
                    "dark-mode-heading",
                    crate::i18n::tr("Windows theme schedule"),
                    "",
                    Kind::Heading,
                );
                add(
                    "dark_mode_auto",
                    crate::i18n::tr("Auto dark mode"),
                    crate::i18n::tr("Switches the Windows light and dark theme on a schedule. Switching by hand is respected until the next scheduled change."),
                    Kind::Toggle(c.dark_mode_auto),
                );
                if c.dark_mode_auto {
                    let schedule = if c.dark_mode_schedule == "sun" { "sun" } else { "fixed" };
                    let schedule_choices: Vec<(String, String)> = vec![
                        ("fixed".to_owned(), crate::i18n::tr("Fixed times").into()),
                        ("sun".to_owned(), crate::i18n::tr("Sunrise and sunset").into()),
                    ];
                    let schedule_selected = schedule_choices
                        .iter()
                        .position(|(value, _)| *value == schedule)
                        .unwrap_or(0);
                    add(
                        "dark_mode_schedule",
                        crate::i18n::tr("Schedule"),
                        "",
                        Kind::Select {
                            choices: schedule_choices,
                            selected: schedule_selected,
                        },
                    );
                    if schedule == "fixed" {
                        add(
                            "dark_mode_light_at",
                            crate::i18n::tr("Light mode starts at"),
                            crate::i18n::tr("A 24-hour time, such as 07:00."),
                            Kind::Text(c.dark_mode_light_at.clone()),
                        );
                        add(
                            "dark_mode_dark_at",
                            crate::i18n::tr("Dark mode starts at"),
                            "",
                            Kind::Text(c.dark_mode_dark_at.clone()),
                        );
                    } else {
                        add(
                            "dark_mode_sunrise_offset",
                            crate::i18n::tr("Sunrise offset"),
                            crate::i18n::tr("Minutes to move the switch, from -120 to 120."),
                            Kind::Slider {
                                value: c.dark_mode_sunrise_offset,
                                min: -120,
                                max: 120,
                            },
                        );
                        add(
                            "dark_mode_sunset_offset",
                            crate::i18n::tr("Sunset offset"),
                            "",
                            Kind::Slider {
                                value: c.dark_mode_sunset_offset,
                                min: -120,
                                max: 120,
                            },
                        );
                        add(
                            "dark_mode_lat",
                            crate::i18n::tr("Latitude"),
                            crate::i18n::tr("Leave both empty to estimate from the time zone."),
                            Kind::Text(c.dark_mode_lat.clone()),
                        );
                        add(
                            "dark_mode_lon",
                            crate::i18n::tr("Longitude"),
                            "",
                            Kind::Text(c.dark_mode_lon.clone()),
                        );
                    }
                }
                add("advanced", crate::i18n::tr("Advanced"), "", Kind::Button(String::new()));
                if self.advanced {
                    add(
                        "dock_margin",
                        if edge.vertical() {
                            crate::i18n::tr("Gap beside the dock")
                        } else {
                            crate::i18n::tr("Gap below the dock")
                        },
                        "",
                        Kind::Slider {
                            value: i64::from(c.dock_margin),
                            min: 0,
                            max: 24,
                        },
                    );
                    add(
                        "custom-color",
                        crate::i18n::tr("Custom dock color"),
                        crate::i18n::tr("Colors the dock and the launcher."),
                        Kind::Toggle(!c.dock_color.is_empty()),
                    );
                    if !c.dock_color.is_empty() {
                        add(
                            "picker",
                            crate::i18n::tr("Dock color"),
                            crate::i18n::tr("With Acrylic, the color's alpha sets how much of the theme's acrylic shows through. Mica and Solid show the color at full strength."),
                            Kind::Button(self.shown_color().into()),
                        );
                        if self.picker {
                            let color = self.shown_color();
                            add(
                                "preset",
                                crate::i18n::tr("Palette"),
                                "",
                                Kind::Select {
                                    choices: PRESETS.iter().map(|s| (s.to_string(), s.to_string())).collect(),
                                    selected: PRESETS.iter().position(|s| *s == color).unwrap_or(2),
                                },
                            );
                            add("dock_color_hex", crate::i18n::tr("Hex"), "", Kind::Text(color.into()));
                            let rgba = rgba(color);
                            for (i, (id, label)) in [
                                ("red", crate::i18n::tr("Red")),
                                ("green", crate::i18n::tr("Green")),
                                ("blue", crate::i18n::tr("Blue")),
                                ("alpha", crate::i18n::tr("Opacity")),
                            ]
                            .iter()
                            .enumerate()
                            {
                                add(id, label, "", Kind::Text(rgba[i].to_string()));
                            }
                        }
                    }
                }
                add("results", crate::i18n::tr("Results"), "", Kind::Heading);
                add(
                    "max_results",
                    crate::i18n::tr("Visible results"),
                    "",
                    Kind::Slider {
                        value: c.max_results as i64,
                        min: 1,
                        max: 20,
                    },
                );
            }
            2 => {
                add("apps-web", crate::i18n::tr("Apps and web"), "", Kind::Heading);
                add(
                    "show_recent",
                    crate::i18n::tr("Recent apps"),
                    crate::i18n::tr("Shown when the search box is empty."),
                    Kind::Toggle(c.show_recent),
                );
                add(
                    "clear_search",
                    crate::i18n::tr("Clear search after opening"),
                    "",
                    Kind::Toggle(c.clear_search),
                );
                add(
                    "search_url",
                    crate::i18n::tr("Web search URL"),
                    crate::i18n::tr("Wisp replaces {query} with your search text."),
                    Kind::Text(c.search_url.clone()),
                );
                add("files", crate::i18n::tr("Files"), "", Kind::Heading);
                add("file_search", crate::i18n::tr("File search"), "", Kind::Toggle(c.file_search));
                add(
                    "file_search_everything",
                    crate::i18n::tr("Use Everything"),
                    crate::i18n::tr("When Everything is running, search every drive with it."),
                    Kind::Toggle(c.file_search_everything),
                );
                add(
                    "folder",
                    crate::i18n::tr("Skipped folders"),
                    crate::i18n::tr("Names that start with a dot are always skipped."),
                    Kind::Text(self.folder.clone()),
                );
                add("add-folder", "", "", Kind::Button(crate::i18n::tr("Add").into()));
                for (i, name) in c.file_search_exclude.iter().enumerate() {
                    add(&format!("remove:{i}"), name, "", Kind::Button(crate::i18n::tr("Remove").into()));
                }
            }
            3 => {
                let mut version =
                    crate::i18n::fmt_ordered(crate::i18n::tr("Version {}"), &[&env!("CARGO_PKG_VERSION")]);
                if let Some(check) = self.update_notice.status(crate::util::now_secs()) {
                    version.push_str(" · ");
                    version.push_str(&check);
                }
                add("version", "Wisp", &version, Kind::Heading);
                let (status, label) = match &self.updates {
                    Updates::Idle => ("".into(), crate::i18n::tr("Check for updates")),
                    Updates::Checking => (
                        crate::i18n::tr("Checking for updates...").into(),
                        crate::i18n::tr("Checking..."),
                    ),
                    Updates::Latest => (
                        if crate::channel::NIGHTLY {
                            crate::i18n::tr("Nightly builds skip checks.")
                        } else {
                            crate::i18n::tr("Up to date.")
                        }
                        .into(),
                        crate::i18n::tr("Check again"),
                    ),
                    Updates::Available(release) => (
                        crate::i18n::fmt(
                            crate::i18n::tr("Wisp {version} is available."),
                            &[("version", &release.version())],
                        ),
                        crate::i18n::tr("Install and restart"),
                    ),
                    Updates::Installing => (
                        crate::i18n::tr("Installing and restarting...").into(),
                        crate::i18n::tr("Installing..."),
                    ),
                    Updates::Failed(error) => (error.clone(), crate::i18n::tr("Try again")),
                };
                // Package-manager installs update through their manager.
                let status = match crate::install::current_manager() {
                    Some(manager) if status.is_empty() => manager.instruction().to_string(),
                    _ => status,
                };
                add("update-action", crate::i18n::tr("Updates"), &status, Kind::Button(label.into()));
                if matches!(self.updates, Updates::Available(_)) {
                    add("release-notes", "", "", Kind::Link(crate::i18n::tr("What's new").into()));
                }
                add("links", "", "", Kind::Heading);
                add(
                    "open-config",
                    crate::i18n::tr("Config file"),
                    &self.store.path.display().to_string(),
                    Kind::Button(crate::i18n::tr("Open").into()),
                );
                add(
                    "source",
                    crate::i18n::tr("Source code"),
                    "github.com/SumirSeth/wisp",
                    Kind::Button(crate::i18n::tr("Open").into()),
                );
            }
            _ => {}
        }
    }
    fn shown_color(&self) -> &str {
        self.pending_color
            .as_deref()
            .unwrap_or(if self.config.dock_color.is_empty() {
                &self.color
            } else {
                &self.config.dock_color
            })
    }
    pub(super) fn cancel_color(&mut self) {
        self.pending_color = None;
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), super::COLOR_TIMER);
            }
        }
    }
    pub(super) fn flush_color(&mut self) {
        let value = self.pending_color.take();
        self.cancel_color();
        if let Some(value) = value
            && value != self.config.dock_color
        {
            self.save("dock_color", value.into());
        }
    }
    fn queue_color(&mut self, value: String) {
        self.color = value.clone();
        self.pending_color = Some(value);
        if !self.hwnd.is_invalid() {
            unsafe {
                SetTimer(Some(self.hwnd), super::COLOR_TIMER, 250, None);
            }
        }
        self.rebuild();
    }
    pub(super) fn edit_color(&mut self, text: &str, channel: Option<&str>) {
        let mut color = rgba(self.shown_color());
        if let Some(channel) = channel {
            let Ok(value) = text.parse::<u8>() else {
                self.error = Some(crate::i18n::tr("Enter a whole number from 0 to 255.").into());
                self.rebuild();
                return;
            };
            color[match channel {
                "red" => 0,
                "green" => 1,
                "blue" => 2,
                _ => 3,
            }] = value;
        } else {
            if text.is_empty() || crate::settings_config::validate_color(text).is_err() {
                self.error = Some(crate::i18n::tr("Use #RRGGBB or #RRGGBBAA.").into());
                self.rebuild();
                return;
            }
            let alpha = color[3];
            color = rgba(text);
            if text.trim().len() == 7 {
                color[3] = alpha;
            }
        }
        self.error = None;
        self.queue_color(format!(
            "#{:02X}{:02X}{:02X}{:02X}",
            color[0], color[1], color[2], color[3]
        ));
    }
    pub(super) fn add_folder(&mut self, text: &str) {
        let name = text.trim();
        if name.is_empty() || name.contains(['/', '\\']) {
            self.error = Some(crate::i18n::tr("Enter a folder name, such as node_modules.").into());
        } else if self
            .config
            .file_search_exclude
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name))
        {
            self.error = Some(crate::i18n::tr("This folder name is already in the list.").into());
        } else {
            let mut folders = self.config.file_search_exclude.clone();
            folders.push(name.into());
            self.folder.clear();
            if self
                .focus
                .and_then(|i| self.controls.get(i))
                .is_some_and(|c| c.id == "folder")
            {
                self.editor = Editor::default();
            }
            self.save(
                "file_search_exclude",
                toml_edit::Value::Array(folders.iter().map(String::as_str).collect()),
            );
        }
        self.rebuild();
    }
    pub(super) fn page_action(&mut self, c: &Control, delta: i64, popup: bool) -> bool {
        if let Some(index) = c.id.strip_prefix("remove:").and_then(|s| s.parse::<usize>().ok()) {
            let mut folders = self.config.file_search_exclude.clone();
            if index < folders.len() {
                folders.remove(index);
                self.save(
                    "file_search_exclude",
                    toml_edit::Value::Array(folders.iter().map(String::as_str).collect()),
                );
            }
            return true;
        }
        match c.id.as_str() {
            "advanced" => {
                self.advanced = !self.advanced;
            }
            "picker" => {
                self.picker = !self.picker;
            }
            "custom-color" => {
                if !self.config.dock_color.is_empty() {
                    self.color = self.shown_color().into();
                }
                self.cancel_color();
                self.save(
                    "dock_color",
                    if self.config.dock_color.is_empty() {
                        self.color.clone()
                    } else {
                        String::new()
                    }
                    .into(),
                );
            }
            "preset" => {
                if let Kind::Select { choices, selected } = &c.kind
                    && let Some(i) = if popup {
                        self.popup(&c.rect, choices, *selected)
                    } else {
                        Some((*selected as i64 + delta).rem_euclid(choices.len() as i64) as usize)
                    }
                {
                    self.queue_color(choices[i].0.clone());
                }
            }
            "add-folder" => {
                self.add_folder(&self.folder.clone());
            }
            "update-action" => {
                if matches!(self.updates, Updates::Available(_)) {
                    self.install_update();
                } else if !self.preview {
                    self.check_updates();
                }
            }
            "source" | "release-notes" => {
                let url = windows::core::HSTRING::from(if c.id == "source" {
                    "https://github.com/SumirSeth/wisp"
                } else {
                    "https://github.com/SumirSeth/wisp/releases/latest"
                });
                unsafe {
                    ShellExecuteW(
                        Some(self.hwnd),
                        windows::core::w!("open"),
                        PCWSTR(url.as_ptr()),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    );
                }
            }
            "back" | "next" => {
                self.recording = false;
                if c.id == "next" && self.welcome == Some(2) {
                    unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                } else {
                    if c.id == "next"
                        && !self.config.win_key
                        && let Err(error) = self.store.set("hotkey", self.config.hotkey.clone().into())
                    {
                        // Say why the step stays, rather than ignore the click.
                        self.error = Some(error);
                        self.rebuild();
                        return true;
                    }
                    self.welcome = self.welcome.map(|s| {
                        if c.id == "back" {
                            s.saturating_sub(1)
                        } else {
                            (s + 1).min(2)
                        }
                    });
                    self.conflict = system::powertoys_run_enabled().unwrap_or(false);
                    self.scroll = 0.;
                    self.focus = None;
                }
            }
            _ => return false,
        }
        self.rebuild();
        true
    }
    pub(super) fn text_changed(&mut self) {
        let id = self
            .focus
            .and_then(|i| self.controls.get(i))
            .map(|c| c.id.clone())
            .unwrap_or_default();
        let text = self.editor.text().to_owned();
        match id.as_str() {
            "hotkey" => self.error = crate::hotkey::parse(&text).err(),
            // Checked as it is typed, and saved when the field is left.
            "search_url" => self.error = crate::settings_config::validate_url(&text).err(),
            "dock_color_hex" | "red" | "green" | "blue" | "alpha" if !text.is_empty() => {
                self.edit_color(&text, if id == "dock_color_hex" { None } else { Some(&id) });
            }
            _ => {}
        }
        self.rebuild();
    }
    pub(super) fn hit(&self, lp: LPARAM) -> Option<usize> {
        let scale = unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.;
        let x = (lp.0 as u16 as i16) as f32 / scale;
        let y = ((lp.0 >> 16) as u16 as i16) as f32 / scale;
        self.controls.iter().enumerate().rposition(|(i, c)| {
            let yy = y + if i >= 4 { self.scroll } else { 0. };
            c.focusable()
                && (i < 4 || y >= 68.)
                && x >= c.rect.left
                && x < c.rect.right
                && yy >= c.rect.top
                && yy < c.rect.bottom
        })
    }
}
pub(super) fn rgba(text: &str) -> [u8; 4] {
    let hex = text.trim().trim_start_matches('#');
    let mut result = [0, 0, 0, 255];
    for (i, value) in result.iter_mut().enumerate() {
        if let Some(part) = hex.get(i * 2..i * 2 + 2) {
            *value = u8::from_str_radix(part, 16).unwrap_or(0);
        }
    }
    result
}

/// Highlight colors offered in Settings, dark enough for text on the light theme.
const HIGHLIGHTS: [(&str, &str); 8] = [
    ("#73559C", "Violet"),
    ("#0F6CBD", "Blue"),
    ("#0E7C86", "Teal"),
    ("#107C41", "Green"),
    ("#C4511F", "Orange"),
    ("#C42B1C", "Red"),
    ("#B4178E", "Pink"),
    ("#5F5F6B", "Graphite"),
];
