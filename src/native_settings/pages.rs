use super::*;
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
                    crate::i18n::tr("Tap the Windows key alone to open Huangyee instead of Start."),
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
                    crate::i18n::tr("To change settings later, right-click the Huangyee icon in the notification area and select Settings. With the dock, the icon is behind the \u{2304} button."),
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
                    crate::i18n::tr("Huangyee replaces {query} with your search text."),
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
            _ => {}
        }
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
    pub(super) fn page_action(&mut self, c: &Control, _delta: i64, _popup: bool) -> bool {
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
            "add-folder" => {
                self.add_folder(&self.folder.clone());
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
            _ => {}
        }
        self.rebuild();
    }
    pub(super) fn hit(&self, lp: LPARAM) -> Option<usize> {
        let scale = unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.;
        let x = (lp.0 as u16 as i16) as f32 / scale;
        let y = ((lp.0 >> 16) as u16 as i16) as f32 / scale;
        self.controls.iter().enumerate().rposition(|(i, c)| {
            let yy = y + if i >= 3 { self.scroll } else { 0. };
            c.focusable()
                && (i < 3 || y >= 68.)
                && x >= c.rect.left
                && x < c.rect.right
                && yy >= c.rect.top
                && yy < c.rect.bottom
        })
    }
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
