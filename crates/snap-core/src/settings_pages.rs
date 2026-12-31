//! Windows Settings pages opened through `ms-settings:` URIs.

/// (title, URI suffix, extra keywords) for each supported Settings page.
pub(crate) const PAGES: &[(&str, &str, &[&str])] = &[
    // System
    ("Display", "display", &[]),
    ("Night Light", "nightlight", &[]),
    ("Sound", "sound", &[]),
    ("Notifications", "notifications", &[]),
    ("Power & Sleep", "powersleep", &["battery"]),
    ("Storage", "storagesense", &["disk space"]),
    ("Multitasking", "multitasking", &[]),
    ("Clipboard Settings", "clipboard", &[]),
    ("Remote Desktop", "remotedesktop", &[]),
    ("About This PC", "about", &["specs", "version"]),
    // Devices
    ("Bluetooth", "bluetooth", &[]),
    ("Printers & Scanners", "printers", &[]),
    ("Mouse", "mousetouchpad", &[]),
    ("Touchpad", "devices-touchpad", &[]),
    ("Typing", "typing", &["keyboard"]),
    ("USB", "usb", &[]),
    // Network
    ("Network & Internet", "network-status", &[]),
    ("Wi-Fi", "network-wifi", &["wifi", "wireless"]),
    ("Ethernet", "network-ethernet", &[]),
    ("VPN", "network-vpn", &[]),
    ("Mobile Hotspot", "network-mobilehotspot", &[]),
    ("Airplane Mode", "network-airplanemode", &[]),
    ("Proxy", "network-proxy", &[]),
    // Personalization
    ("Personalization", "personalization", &[]),
    ("Background", "personalization-background", &["wallpaper"]),
    ("Colors", "colors", &["accent", "dark mode"]),
    ("Themes", "themes", &[]),
    ("Lock Screen", "lockscreen", &[]),
    ("Taskbar", "taskbar", &[]),
    ("Start Menu", "personalization-start", &[]),
    ("Fonts", "fonts", &[]),
    // Apps
    (
        "Installed Apps",
        "appsfeatures",
        &["uninstall", "remove programs"],
    ),
    ("Default Apps", "defaultapps", &[]),
    ("Startup Apps", "startupapps", &[]),
    ("Optional Features", "optionalfeatures", &[]),
    // Accounts and time
    ("Your Info", "yourinfo", &[]),
    (
        "Sign-in Options",
        "signinoptions",
        &["password", "pin", "hello"],
    ),
    ("Email & Accounts", "emailandaccounts", &[]),
    ("Date & Time", "dateandtime", &[]),
    ("Language & Region", "regionlanguage", &[]),
    ("Speech", "speech", &[]),
    // Access and privacy
    ("Text Size", "easeofaccess-display", &[]),
    ("Magnifier", "easeofaccess-magnifier", &[]),
    ("Visual Effects", "easeofaccess-visualeffects", &[]),
    ("Privacy & Security", "privacy", &[]),
    ("Camera Privacy", "privacy-webcam", &["camera"]),
    ("Microphone Privacy", "privacy-microphone", &[]),
    ("Location", "privacy-location", &[]),
    // Update
    ("Windows Update", "windowsupdate", &[]),
    ("Update History", "windowsupdate-history", &[]),
    ("Recovery", "recovery", &[]),
    ("Activation", "activation", &[]),
    ("Troubleshoot", "troubleshoot", &[]),
    ("Windows Security", "windowsdefender", &[]),
    ("Game Mode", "gaming-gamemode", &[]),
    ("Developer Settings", "developers", &[]),
];
