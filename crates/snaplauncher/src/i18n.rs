//! Localization helpers for the launcher and settings windows.
use snap_core::i18n;
use snap_win::shell;

/// Translates an English interface string for the active language.
pub fn t(text: &str) -> String {
    i18n::tr(text)
}

/// Translates a template and fills its `{name}` placeholders.
pub fn t_args(template: &str, args: &[(&str, &str)]) -> String {
    i18n::tr_args(template, args)
}

/// Activates the configured language and loads its pack from
/// `%APPDATA%\SnapLauncher\languages\<code>.json` when present.
pub fn apply(code: &str) {
    i18n::set_language(code);
    let language = i18n::language();
    let path = shell::data_dir()
        .join("languages")
        .join(format!("{language}.json"));
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let Some(pack) = i18n::parse_overrides(&bytes) else {
        return;
    };
    i18n::install_overrides(&language, pack);
}
