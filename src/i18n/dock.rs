//! Chinese translations for the dock, its popups and the tray.

pub(super) fn translate(key: &str) -> Option<&'static str> {
    match key {
        // Tray menu items (src/tray.rs).
        "Huangyee update" => Some("Huangyee 更新"),
        // Tray menu: open the app. Mixed placeholders: \t separates the hotkey.
        "Open {}\t{hotkey}" => Some("打开 {}\t{hotkey}"),
        "Rescan apps" => Some("重新扫描应用"),
        "Settings" => Some("设置"),
        "Edit config file" => Some("编辑配置文件"),
        "Start with Windows" => Some("开机自动启动"),
        "Quit" => Some("退出"),
        // Elevation failure balloon (src/dock.rs).
        "Could not run {} as administrator" => Some("无法以管理员身份运行 {}"),
        // UAC prompt text shown by Windows (src/dock.rs).
        "User Account Control" => Some("用户账户控制"),
        // Process menu (src/dock/menu.rs).
        "Could not end {}" => Some("无法结束 {}"),
        // Explanation under "Could not end"; keeps the leading space.
        " It may be running as another user or protected by Windows. Task Manager can end it." => Some(" 它可能以其他用户身份运行，或受 Windows 保护。可在任务管理器中结束它。"),
        "Show taskbar" => Some("显示任务栏"),
        "Taskbar settings" => Some("任务栏设置"),
        "Unpin from dock" => Some("从 Dock 取消固定"),
        "Pin to dock" => Some("固定到 Dock"),
        "Minimize all windows" => Some("最小化所有窗口"),
        "Minimize window" => Some("最小化窗口"),
        "Close all windows" => Some("关闭所有窗口"),
        "Close window" => Some("关闭窗口"),
        "End task" => Some("结束任务"),
        "New window" => Some("新建窗口"),
        "Run as administrator" => Some("以管理员身份运行"),
        "Open file location" => Some("打开文件位置"),
        "Properties" => Some("属性"),
        // Calendar flyout (src/dock/calendar.rs).
        "Week {}" => Some("第 {} 周"),
        "Focus timer" => Some("专注计时器"),
        "ends {}" => Some("结束于 {}"),
        "same time" => Some("同一时间"),
        // Weekday fallback when the locale lookup fails (the ENGLISH array in
        // src/dock/calendar.rs); the keys are two-letter English abbreviations.
        "Su" => Some("日"),
        "Mo" => Some("一"),
        "Tu" => Some("二"),
        "We" => Some("三"),
        "Th" => Some("四"),
        "Fr" => Some("五"),
        "Sa" => Some("六"),
        // Desktop switcher (src/dock/desktops.rs).
        "Desktop {}" => Some("桌面 {}"),
        // Jump list groups (src/dock/jump_lists.rs).
        "Recent" => Some("最近"),
        "Frequent" => Some("常用"),
        "Tasks" => Some("任务"),
        // Tray overflow tip (src/dock/tips.rs).
        "Show hidden icons" => Some("显示隐藏的图标"),
        // Pin file errors (src/dock/pins.rs).
        "Cannot save dock pins." => Some("无法保存 Dock 固定项。"),
        "Cannot find the pins folder." => Some("找不到固定项文件夹。"),
        // Save-failure balloon titled in src/app.rs (out of this region, but
        // wrapped there; the entry lives here so a translation exists).
        "Could not save dock pins" => Some("无法保存 Dock 固定项"),
        // Status flyout (src/dock/status.rs); the mute indicator is shared
        // with the volume flyout in src/dock/render.rs.
        "Muted" => Some("已静音"),
        "Volume {}%" => Some("音量 {}%"),
        "No audio device" => Some("没有音频设备"),
        // Appended to the battery percentage while charging.
        ", charging" => Some("，正在充电"),
        "Battery {}%{}" => Some("电量 {}%{}"),
        "No battery" => Some("没有电池"),
        "Ethernet" => Some("以太网"),
        "Wi-Fi off" => Some("Wi-Fi 已关闭"),
        "Wi-Fi on, not connected" => Some("Wi-Fi 已开启，未连接"),
        "Wi-Fi: {n}" => Some("Wi-Fi：{n}"),
        "Wi-Fi: checking" => Some("Wi-Fi：正在检测"),
        "No Wi-Fi" => Some("没有 Wi-Fi"),
        "Bluetooth off" => Some("蓝牙已关闭"),
        "Bluetooth: {name} (+{})" => Some("蓝牙：{name}（+{}）"),
        "Bluetooth: {name}" => Some("蓝牙：{name}"),
        "Bluetooth on" => Some("蓝牙已开启"),
        "Bluetooth: checking" => Some("蓝牙：正在检测"),
        "No Bluetooth" => Some("没有蓝牙"),
        // Focus timer expiry (src/dock/render.rs).
        "Time's up" => Some("时间到"),
        _ => None,
    }
}
