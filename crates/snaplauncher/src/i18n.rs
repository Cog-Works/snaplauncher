//! Localization helpers for the launcher and settings windows.
use std::collections::HashMap;

use snap_core::i18n;
use snap_win::shell;

/// Translates an English interface string for the active language.
pub fn t(text: &str) -> String {
    let translated = i18n::tr(text);
    if translated == text
        && let Some(value) = local_translation(&i18n::language(), text)
    {
        return value.to_owned();
    }
    translated
}

/// Translates a template and fills its `{name}` placeholders.
pub fn t_args(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = t(template);
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Activates the configured language and loads its pack from
/// `%APPDATA%\SnapLauncher\languages\<code>.json` when present. Settings
/// strings added after the core table live here; an installed pack still wins.
pub fn apply(code: &str) {
    i18n::set_language(code);
    let language = i18n::language();
    let mut pack = settings_pack(&language);
    let path = shell::data_dir()
        .join("languages")
        .join(format!("{language}.json"));
    if let Ok(bytes) = std::fs::read(path)
        && let Some(overrides) = i18n::parse_overrides(&bytes)
    {
        pack.extend(overrides);
    }
    if !pack.is_empty() {
        i18n::install_overrides(&language, pack);
    }
}

/// The column of [`SETTINGS_STRINGS`] for `language`, if built in.
fn pack_column(language: &str) -> Option<usize> {
    match language {
        "es" => Some(1),
        "de" => Some(2),
        "fr" => Some(3),
        _ => None,
    }
}

/// One translation from [`SETTINGS_STRINGS`] for `language`.
fn local_translation(language: &str, text: &str) -> Option<&'static str> {
    let column = pack_column(language)?;
    SETTINGS_STRINGS
        .iter()
        .find(|&&(english, ..)| english == text)
        .and_then(|&(english, spanish, german, french)| {
            [english, spanish, german, french].get(column).copied()
        })
        .filter(|value| !value.is_empty())
}

/// Built-in translations for strings the settings window added after the core
/// table, keyed by the English text.
fn settings_pack(language: &str) -> HashMap<String, String> {
    let Some(column) = pack_column(language) else {
        return HashMap::new();
    };
    SETTINGS_STRINGS
        .iter()
        .filter_map(|&(english, spanish, german, french)| {
            let translated = [english, spanish, german, french]
                .get(column)
                .copied()
                .unwrap_or("");
            (!translated.is_empty()).then(|| (english.to_owned(), translated.to_owned()))
        })
        .collect()
}

/// English source string followed by its Spanish, German and French text.
const SETTINGS_STRINGS: &[(&str, &str, &str, &str)] = &[
    (
        "Accessibility",
        "Accesibilidad",
        "Barrierefreiheit",
        "Accessibilité",
    ),
    (
        "Reduced motion",
        "Reducir movimiento",
        "Bewegung reduzieren",
        "Réduire les animations",
    ),
    (
        "Turns off non-essential animations.",
        "Desactiva las animaciones no esenciales.",
        "Schaltet nicht wesentliche Animationen aus.",
        "Désactive les animations non essentielles.",
    ),
    (
        "High contrast",
        "Alto contraste",
        "Hoher Kontrast",
        "Contraste élevé",
    ),
    (
        "Uses a high-contrast palette in the launcher and Settings.",
        "Usa una paleta de alto contraste en el lanzador y en Configuración.",
        "Verwendet eine kontrastreiche Palette in Launcher und Einstellungen.",
        "Utilise une palette à fort contraste dans le lanceur et les Paramètres.",
    ),
    (
        "Update channel",
        "Canal de actualizaciones",
        "Update-Kanal",
        "Canal de mises à jour",
    ),
    ("Stable", "Estable", "Stabil", "Stable"),
    ("Beta", "Beta", "Beta", "Bêta"),
    (
        "Beta also includes prerelease versions.",
        "Beta incluye versiones preliminares.",
        "Beta enthält auch Vorabversionen.",
        "Beta inclut aussi les préversions.",
    ),
    (
        "Update policy",
        "Política de actualizaciones",
        "Update-Richtlinie",
        "Politique de mises à jour",
    ),
    ("Notify", "Notificar", "Benachrichtigen", "Notifier"),
    ("Automatic", "Automática", "Automatisch", "Automatique"),
    ("Manual", "Manual", "Manuell", "Manuel"),
    (
        "Automatic installs new versions for you. Manual only checks when you ask.",
        "Automática instala las nuevas versiones por ti. Manual solo comprueba cuando lo pides.",
        "Automatisch installiert neue Versionen für Sie. Manuell sucht nur auf Anfrage.",
        "Automatique installe les nouvelles versions à votre place. Manuel ne vérifie que sur demande.",
    ),
    (
        "Check now",
        "Comprobar ahora",
        "Jetzt prüfen",
        "Vérifier maintenant",
    ),
    (
        "Check Now",
        "Comprobar ahora",
        "Jetzt prüfen",
        "Vérifier maintenant",
    ),
    (
        "Ask GitHub right away, whatever the update policy.",
        "Pregunta a GitHub al momento, sea cual sea la política de actualizaciones.",
        "Fragt GitHub sofort, unabhängig von der Update-Richtlinie.",
        "Interroge GitHub immédiatement, quelle que soit la politique de mises à jour.",
    ),
    (
        "Turn on Check for updates first.",
        "Activa primero Buscar actualizaciones.",
        "Aktivieren Sie zuerst Nach Updates suchen.",
        "Activez d'abord Rechercher des mises à jour.",
    ),
    (
        "Already checking for updates.",
        "Ya se están buscando actualizaciones.",
        "Es wird bereits nach Updates gesucht.",
        "Recherche de mises à jour déjà en cours.",
    ),
    (
        "Checking for updates…",
        "Buscando actualizaciones…",
        "Suche nach Updates…",
        "Recherche de mises à jour…",
    ),
    (
        "You have {version}. Checks only when you press Check Now.",
        "Tienes la versión {version}. Solo comprueba cuando pulsas Comprobar ahora.",
        "Sie haben {version}. Prüft nur, wenn Sie Jetzt prüfen drücken.",
        "Vous avez la version {version}. Ne vérifie que lorsque vous cliquez sur Vérifier maintenant.",
    ),
    (
        "Roll back to {version}",
        "Volver a {version}",
        "Auf {version} zurücksetzen",
        "Revenir à {version}",
    ),
    (
        "Restore the previous version kept in your data folder.",
        "Restaura la versión anterior guardada en tu carpeta de datos.",
        "Stellt die vorherige Version aus Ihrem Datenordner wieder her.",
        "Restaure la version précédente conservée dans votre dossier de données.",
    ),
    (
        "Sync",
        "Sincronización",
        "Synchronisierung",
        "Synchronisation",
    ),
    (
        "Sync settings",
        "Sincronizar ajustes",
        "Einstellungen synchronisieren",
        "Synchroniser les paramètres",
    ),
    (
        "Keep your settings in sync through the sync folder.",
        "Mantén tus ajustes sincronizados mediante la carpeta de sincronización.",
        "Hält Ihre Einstellungen über den Synchronisierungsordner aktuell.",
        "Synchronise vos paramètres via le dossier de synchronisation.",
    ),
    (
        "Sync frecency",
        "Sincronizar frecuencia de uso",
        "Nutzungshäufigkeit synchronisieren",
        "Synchroniser la fréquence d’utilisation",
    ),
    (
        "Share which apps and commands you use most between devices.",
        "Comparte entre dispositivos qué aplicaciones y comandos usas más.",
        "Teilt zwischen Geräten, welche Apps und Befehle Sie am meisten nutzen.",
        "Partage entre appareils les applications et commandes que vous utilisez le plus.",
    ),
    (
        "Encrypt sync files",
        "Cifrar archivos de sincronización",
        "Synchronisierungsdateien verschlüsseln",
        "Chiffrer les fichiers de synchronisation",
    ),
    (
        "Protect synchronized files with a passphrase.",
        "Protege los archivos sincronizados con una frase de contraseña.",
        "Schützt synchronisierte Dateien mit einer Passphrase.",
        "Protège les fichiers synchronisés avec une phrase secrète.",
    ),
    (
        "Passphrase",
        "Frase de contraseña",
        "Passphrase",
        "Phrase secrète",
    ),
    (
        "Use the same passphrase on every device. Stored locally, never synced.",
        "Usa la misma frase de contraseña en todos los dispositivos. Se guarda localmente, no se sincroniza.",
        "Verwenden Sie auf jedem Gerät dieselbe Passphrase. Wird nur lokal gespeichert, nie synchronisiert.",
        "Utilisez la même phrase secrète sur chaque appareil. Stockée localement, jamais synchronisée.",
    ),
    (
        "Backup copies to keep",
        "Copias de seguridad a conservar",
        "Aufzubewahrende Sicherungskopien",
        "Copies de sauvegarde à conserver",
    ),
    (
        "Automatic local backups kept in the data folder.",
        "Copias automáticas locales guardadas en la carpeta de datos.",
        "Automatische lokale Sicherungen im Datenordner.",
        "Sauvegardes locales automatiques conservées dans le dossier de données.",
    ),
];
