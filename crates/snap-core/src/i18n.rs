//! Runtime localization: the active language, installed language packs and the
//! translations built into SnapLauncher.
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

/// Languages built into SnapLauncher: code and native name.
const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Español"),
    ("de", "Deutsch"),
    ("fr", "Français"),
];

/// Languages built into SnapLauncher, as `(code, native name)` pairs.
pub fn languages() -> &'static [(&'static str, &'static str)] {
    LANGUAGES
}

static LANGUAGE: LazyLock<RwLock<String>> = LazyLock::new(|| RwLock::new("en".to_owned()));
/// Language packs installed by the app, by language code.
static OVERRIDES: LazyLock<RwLock<HashMap<String, HashMap<String, String>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn normalize(code: &str) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        "en".to_owned()
    } else {
        trimmed.to_lowercase()
    }
}

/// Sets the active language. Empty or blank codes fall back to `"en"`.
pub fn set_language(code: &str) {
    *write(&LANGUAGE) = normalize(code);
}

/// The active language code.
pub fn language() -> String {
    read(&LANGUAGE).clone()
}

/// Installs a language pack for `code`, replacing any pack installed before.
pub fn install_overrides(code: &str, values: HashMap<String, String>) {
    write(&OVERRIDES).insert(normalize(code), values);
}

/// Parses a language pack: a JSON object mapping English text to translations.
pub fn parse_overrides(bytes: &[u8]) -> Option<HashMap<String, String>> {
    serde_json::from_slice(bytes).ok()
}

/// Translates an English interface string for the active language: an installed
/// pack wins, then the built-in translation, then the original text.
pub fn tr(text: &str) -> String {
    let language = language();
    {
        let overrides = read(&OVERRIDES);
        if let Some(map) = overrides.get(&language)
            && let Some(value) = map.get(text)
        {
            return value.clone();
        }
    }
    if language != "en"
        && let Some(map) = builtin(&language)
        && let Some(value) = map.get(text)
    {
        return (*value).to_owned();
    }
    text.to_owned()
}

/// Translates a template, then replaces each `{name}` with its argument.
pub fn tr_args(text: &str, args: &[(&str, &str)]) -> String {
    let mut out = tr(text);
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

fn builtin(language: &str) -> Option<&'static HashMap<&'static str, &'static str>> {
    match language {
        "es" => Some(&ES),
        "de" => Some(&DE),
        "fr" => Some(&FR),
        _ => None,
    }
}

fn table(column: usize) -> HashMap<&'static str, &'static str> {
    STRINGS
        .iter()
        .filter_map(|&(english, spanish, german, french)| {
            let value = [english, spanish, german, french]
                .get(column)
                .copied()
                .unwrap_or("");
            (!value.is_empty()).then_some((english, value))
        })
        .collect()
}

static ES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| table(1));
static DE: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| table(2));
static FR: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| table(3));

/// English source string followed by its Spanish, German and French text.
const STRINGS: &[(&str, &str, &str, &str)] = &[
    // Launcher chrome and views.
    ("Search", "Buscar", "Suchen", "Rechercher"),
    (
        "Search for apps and commands…",
        "Buscar aplicaciones y comandos…",
        "Apps und Befehle suchen…",
        "Rechercher des applications et des commandes…",
    ),
    (
        "Search clipboard history…",
        "Buscar en el historial del portapapeles…",
        "Zwischenablageverlauf durchsuchen…",
        "Rechercher dans l’historique du presse-papiers…",
    ),
    (
        "Search files…",
        "Buscar archivos…",
        "Dateien suchen…",
        "Rechercher des fichiers…",
    ),
    (
        "Search windows…",
        "Buscar ventanas…",
        "Fenster suchen…",
        "Rechercher des fenêtres…",
    ),
    (
        "Search snippets…",
        "Buscar fragmentos…",
        "Textbausteine suchen…",
        "Rechercher des extraits…",
    ),
    (
        "Search emoji and symbols…",
        "Buscar emoji y símbolos…",
        "Emojis und Symbole suchen…",
        "Rechercher des emojis et des symboles…",
    ),
    (
        "Search processes…",
        "Buscar procesos…",
        "Prozesse suchen…",
        "Rechercher des processus…",
    ),
    (
        "Search calculator history…",
        "Buscar en el historial de la calculadora…",
        "Taschenrechnerverlauf durchsuchen…",
        "Rechercher dans l’historique de la calculatrice…",
    ),
    (
        "No results",
        "Sin resultados",
        "Keine Ergebnisse",
        "Aucun résultat",
    ),
    (
        "Nothing here yet",
        "Todavía no hay nada",
        "Noch nichts vorhanden",
        "Rien pour le moment",
    ),
    (
        "No {what} match “{query}”.",
        "Ningún {what} coincide con «{query}».",
        "Keine {what} passen zu „{query}“.",
        "Aucun {what} ne correspond à « {query} ».",
    ),
    ("results", "resultados", "Ergebnisse", "résultat"),
    ("clips", "elementos", "Einträge", "éléments"),
    ("files", "archivos", "Dateien", "fichiers"),
    ("windows", "ventanas", "Fenster", "fenêtres"),
    ("snippets", "fragmentos", "Textbausteine", "extraits"),
    ("symbols", "símbolos", "Symbole", "symboles"),
    ("outputs", "salidas", "Ausgaben", "sorties"),
    ("inputs", "entradas", "Eingaben", "entrées"),
    ("processes", "procesos", "Prozesse", "processus"),
    ("calculations", "cálculos", "Berechnungen", "calculs"),
    (
        "Type to search.",
        "Escribe para buscar.",
        "Tippen, um zu suchen.",
        "Tapez pour rechercher.",
    ),
    (
        "Text you copy shows up here.",
        "El texto que copies aparece aquí.",
        "Kopierter Text erscheint hier.",
        "Le texte que vous copiez apparaît ici.",
    ),
    (
        "Type to search your files.",
        "Escribe para buscar en tus archivos.",
        "Tippen, um Ihre Dateien zu suchen.",
        "Tapez pour rechercher vos fichiers.",
    ),
    (
        "No other windows are open.",
        "No hay otras ventanas abiertas.",
        "Keine weiteren Fenster geöffnet.",
        "Aucune autre fenêtre n’est ouverte.",
    ),
    (
        "Add snippets in Settings.",
        "Añade fragmentos en Configuración.",
        "Textbausteine in den Einstellungen hinzufügen.",
        "Ajoutez des extraits dans les Paramètres.",
    ),
    (
        "No emoji found.",
        "No se encontraron emojis.",
        "Keine Emojis gefunden.",
        "Aucun emoji trouvé.",
    ),
    (
        "Script output appears here.",
        "La salida del script aparece aquí.",
        "Skriptausgabe erscheint hier.",
        "La sortie du script apparaît ici.",
    ),
    (
        "Enter a value.",
        "Introduce un valor.",
        "Wert eingeben.",
        "Saisissez une valeur.",
    ),
    (
        "No processes found.",
        "No se encontraron procesos.",
        "Keine Prozesse gefunden.",
        "Aucun processus trouvé.",
    ),
    (
        "Your calculator history appears here.",
        "Tu historial de calculadora aparece aquí.",
        "Ihr Taschenrechnerverlauf erscheint hier.",
        "L’historique de votre calculatrice apparaît ici.",
    ),
    ("Back", "Atrás", "Zurück", "Retour"),
    ("Clear", "Borrar", "Leeren", "Effacer"),
    ("Close", "Cerrar", "Schließen", "Fermer"),
    (
        "Search actions…",
        "Buscar acciones…",
        "Aktionen suchen…",
        "Rechercher des actions…",
    ),
    (
        "Search actions",
        "Buscar acciones",
        "Aktionen suchen",
        "Rechercher des actions",
    ),
    ("Actions", "Acciones", "Aktionen", "Actions"),
    ("0 results", "0 resultados", "0 Ergebnisse", "0 résultat"),
    ("Expression", "Expresión", "Ausdruck", "Expression"),
    ("Result", "Resultado", "Ergebnis", "Résultat"),
    ("Copied", "Copiado", "Kopiert", "Copié"),
    ("Size", "Tamaño", "Größe", "Taille"),
    ("Characters", "Caracteres", "Zeichen", "Caractères"),
    ("Pinned", "Fijado", "Angeheftet", "Épinglé"),
    ("Yes", "Sí", "Ja", "Oui"),
    ("No", "No", "Nein", "Non"),
    (
        "Image file is missing",
        "Falta el archivo de imagen",
        "Bilddatei fehlt",
        "Le fichier image est introuvable",
    ),
    (
        "Clipboard",
        "Portapapeles",
        "Zwischenablage",
        "Presse-papiers",
    ),
    ("Snippet", "Fragmento", "Textbaustein", "Extrait"),
    ("Files", "Archivos", "Dateien", "Fichiers"),
    ("Windows", "Ventanas", "Fenster", "Fenêtres"),
    ("Snippets", "Fragmentos", "Textbausteine", "Extraits"),
    ("Emoji", "Emoji", "Emoji", "Emoji"),
    ("Processes", "Procesos", "Prozesse", "Processus"),
    (
        "Calculator History",
        "Historial de calculadora",
        "Taschenrechnerverlauf",
        "Historique de la calculatrice",
    ),
    ("Running…", "Ejecutando…", "Wird ausgeführt…", "Exécution…"),
    ("Finished", "Terminado", "Beendet", "Terminé"),
    (
        "Exit code {code}",
        "Código de salida {code}",
        "Exit-Code {code}",
        "Code de sortie {code}",
    ),
    (
        "Argument {n} of {m}",
        "Argumento {n} de {m}",
        "Argument {n} von {m}",
        "Argument {n} sur {m}",
    ),
    ("Run", "Ejecutar", "Ausführen", "Exécuter"),
    ("Next", "Siguiente", "Weiter", "Suivant"),
    (
        "Copy Output",
        "Copiar salida",
        "Ausgabe kopieren",
        "Copier la sortie",
    ),
    ("Move", "Mover", "Verschieben", "Déplacer"),
    (
        "Edit Clip",
        "Editar elemento",
        "Eintrag bearbeiten",
        "Modifier l’élément",
    ),
    (
        "Change the text, then save.",
        "Cambia el texto y luego guarda.",
        "Text ändern und dann speichern.",
        "Modifiez le texte, puis enregistrez.",
    ),
    ("Text", "Texto", "Text", "Texte"),
    (
        "Copy to Folder",
        "Copiar a carpeta",
        "In Ordner kopieren",
        "Copier dans le dossier",
    ),
    (
        "Move to Folder",
        "Mover a carpeta",
        "In Ordner verschieben",
        "Déplacer dans le dossier",
    ),
    (
        "Folder path",
        "Ruta de carpeta",
        "Ordnerpfad",
        "Chemin du dossier",
    ),
    (
        "{placeholder}: enter a value",
        "{placeholder}: introduce un valor",
        "{placeholder}: Wert eingeben",
        "{placeholder} : saisissez une valeur",
    ),
    (
        "Enter some text.",
        "Introduce algún texto.",
        "Geben Sie etwas Text ein.",
        "Saisissez du texte.",
    ),
    // Item kinds and standard actions.
    ("Command", "Comando", "Befehl", "Commande"),
    ("Application", "Aplicación", "Anwendung", "Application"),
    (
        "Calculator",
        "Calculadora",
        "Taschenrechner",
        "Calculatrice",
    ),
    (
        "Clipboard History",
        "Historial del portapapeles",
        "Zwischenablageverlauf",
        "Historique du presse-papiers",
    ),
    (
        "Switch Windows",
        "Cambiar de ventana",
        "Fenster wechseln",
        "Changer de fenêtre",
    ),
    (
        "Search Files",
        "Buscar archivos",
        "Dateien suchen",
        "Rechercher des fichiers",
    ),
    (
        "Emoji & Symbols",
        "Emoji y símbolos",
        "Emojis und Symbole",
        "Emojis et symboles",
    ),
    ("Open", "Abrir", "Öffnen", "Ouvrir"),
    ("Paste", "Pegar", "Einfügen", "Coller"),
    ("Copy", "Copiar", "Kopieren", "Copier"),
    ("Focus", "Enfocar", "Fokussieren", "Activer"),
    (
        "End Task",
        "Finalizar tarea",
        "Task beenden",
        "Fin de tâche",
    ),
    ("Reveal", "Mostrar", "Anzeigen", "Afficher"),
    (
        "Run as Administrator",
        "Ejecutar como administrador",
        "Als Administrator ausführen",
        "Exécuter en tant qu’administrateur",
    ),
    (
        "Show in Explorer",
        "Mostrar en el Explorador",
        "Im Explorer anzeigen",
        "Afficher dans l’Explorateur",
    ),
    (
        "Copy Path",
        "Copiar ruta",
        "Pfad kopieren",
        "Copier le chemin",
    ),
    ("Delete", "Eliminar", "Löschen", "Supprimer"),
    ("Delete?", "¿Eliminar?", "Löschen?", "Supprimer ?"),
    (
        "Clear History",
        "Borrar historial",
        "Verlauf löschen",
        "Effacer l’historique",
    ),
    ("Pin", "Fijar", "Anheften", "Épingler"),
    ("Unpin", "Desfijar", "Lösen", "Désépingler"),
    ("Edit", "Editar", "Bearbeiten", "Modifier"),
    ("Save", "Guardar", "Speichern", "Enregistrer"),
    ("Cancel", "Cancelar", "Abbrechen", "Annuler"),
    ("Next", "Siguiente", "Weiter", "Suivant"),
    // Settings window.
    ("Settings", "Configuración", "Einstellungen", "Paramètres"),
    ("Shortcuts", "Atajos", "Tastenkürzel", "Raccourcis"),
    (
        "Open SnapLauncher",
        "Abrir SnapLauncher",
        "SnapLauncher öffnen",
        "Ouvrir SnapLauncher",
    ),
    (
        "Click, then press the keys. If nothing happens, another app is using them.",
        "Haz clic y pulsa las teclas. Si no ocurre nada, otra aplicación las está usando.",
        "Klicken und dann die Tasten drücken. Passiert nichts, nutzt eine andere App sie.",
        "Cliquez, puis appuyez sur les touches. Si rien ne se passe, une autre application les utilise.",
    ),
    (
        "To add one, select an app or command in SnapLauncher, press Ctrl+K and choose Set Shortcut.",
        "Para añadir uno, selecciona una aplicación o comando en SnapLauncher, pulsa Ctrl+K y elige Establecer atajo.",
        "Um eines hinzuzufügen, wählen Sie eine App oder einen Befehl in SnapLauncher, drücken Ctrl+K und wählen Tastenkürzel festlegen.",
        "Pour en ajouter un, sélectionnez une application ou une commande dans SnapLauncher, appuyez sur Ctrl+K et choisissez Définir un raccourci.",
    ),
    ("Try Again", "Reintentar", "Erneut versuchen", "Réessayer"),
    ("Remove", "Quitar", "Entfernen", "Retirer"),
    (
        "Press a shortcut…",
        "Pulsa un atajo…",
        "Tastenkürzel drücken…",
        "Appuyez sur un raccourci…",
    ),
    (
        "Press the new shortcut, or Escape to cancel",
        "Pulsa el nuevo atajo o Escape para cancelar",
        "Neues Tastenkürzel drücken oder Escape zum Abbrechen",
        "Appuyez sur le nouveau raccourci, ou Échap pour annuler",
    ),
    (
        "Another app is using this shortcut. Close it, then click Try Again, or record another.",
        "Otra aplicación está usando este atajo. Ciérrala, haz clic en Reintentar o graba otro.",
        "Eine andere App nutzt dieses Tastenkürzel. Schließen Sie sie, klicken Sie auf Erneut versuchen oder nehmen Sie ein anderes auf.",
        "Une autre application utilise ce raccourci. Fermez-la, cliquez sur Réessayer ou enregistrez-en un autre.",
    ),
    (
        "{hotkey} already opens {title}.",
        "{hotkey} ya abre {title}.",
        "{hotkey} öffnet bereits {title}.",
        "{hotkey} ouvre déjà {title}.",
    ),
    (
        "That key can't be part of a shortcut. Try another.",
        "Esa tecla no puede formar parte de un atajo. Prueba otra.",
        "Diese Taste kann nicht Teil eines Tastenkürzels sein. Versuchen Sie eine andere.",
        "Cette touche ne peut pas faire partie d’un raccourci. Essayez-en une autre.",
    ),
    (
        "Hold Ctrl, Alt or Win too, so the shortcut doesn't get in the way of typing.",
        "Mantén también Ctrl, Alt o Win para que el atajo no interfiera al escribir.",
        "Halten Sie auch Ctrl, Alt oder Win gedrückt, damit das Tastenkürzel das Tippen nicht stört.",
        "Maintenez aussi Ctrl, Alt ou Win pour que le raccourci ne gêne pas la saisie.",
    ),
    ("Appearance", "Apariencia", "Darstellung", "Apparence"),
    ("Theme", "Tema", "Design", "Thème"),
    ("System", "Sistema", "System", "Système"),
    ("Light", "Claro", "Hell", "Clair"),
    ("Dark", "Oscuro", "Dunkel", "Sombre"),
    (
        "System follows Windows' light or dark mode.",
        "Sistema sigue el modo claro u oscuro de Windows.",
        "System folgt dem hellen oder dunklen Modus von Windows.",
        "Système suit le mode clair ou sombre de Windows.",
    ),
    ("Accent", "Acento", "Akzent", "Accent"),
    (
        "Custom accent color",
        "Color de acento personalizado",
        "Benutzerdefinierte Akzentfarbe",
        "Couleur d’accent personnalisée",
    ),
    (
        "Same as the accent",
        "Igual que el acento",
        "Wie der Akzent",
        "Comme l’accent",
    ),
    (
        "Same as theme",
        "Igual que el tema",
        "Wie das Design",
        "Comme le thème",
    ),
    (
        "Match accent",
        "Igual que el acento",
        "Akzent entsprechen",
        "Assorti à l’accent",
    ),
    (
        "Windows accent",
        "Acento de Windows",
        "Windows-Akzent",
        "Accent Windows",
    ),
    ("Orange", "Naranja", "Orange", "Orange"),
    ("Blue", "Azul", "Blau", "Bleu"),
    ("Teal", "Verde azulado", "Blaugrün", "Bleu sarcelle"),
    ("Violet", "Violeta", "Violett", "Violet"),
    ("Slate", "Pizarra", "Schiefer", "Ardoise"),
    (
        "Custom",
        "Personalizado",
        "Benutzerdefiniert",
        "Personnalisé",
    ),
    (
        "Not a color yet: use #RRGGBB",
        "Todavía no es un color: usa #RRGGBB",
        "Noch keine Farbe: #RRGGBB verwenden",
        "Pas encore une couleur : utilisez #RRGGBB",
    ),
    ("Background", "Fondo", "Hintergrund", "Arrière-plan"),
    (
        "Background color",
        "Color de fondo",
        "Hintergrundfarbe",
        "Couleur d’arrière-plan",
    ),
    (
        "Custom background color",
        "Color de fondo personalizado",
        "Benutzerdefinierte Hintergrundfarbe",
        "Couleur d’arrière-plan personnalisée",
    ),
    (
        "Used with the solid background.",
        "Se usa con el fondo sólido.",
        "Wird mit dem festen Hintergrund verwendet.",
        "Utilisée avec l’arrière-plan uni.",
    ),
    (
        "Frosted glass",
        "Cristal esmerilado",
        "Milchglas",
        "Verre dépoli",
    ),
    ("Solid", "Sólido", "Fest", "Uni"),
    (
        "Transparency",
        "Transparencia",
        "Transparenz",
        "Transparence",
    ),
    ("Frost", "Escarcha", "Frost", "Givre"),
    (
        "How much the desktop behind blurs, and how grainy the glass is.",
        "Cuánto se desenfoca el escritorio de fondo y cuánto grano tiene el cristal.",
        "Wie stark der Desktop dahinter verschwimmt und wie körnig das Glas ist.",
        "À quel point le bureau derrière est flou et le verre granuleux.",
    ),
    ("Dots", "Puntos", "Punkte", "Points"),
    (
        "Corner glow",
        "Brillo de esquina",
        "Eckglühen",
        "Lueur d’angle",
    ),
    (
        "Dot and glow color",
        "Color de puntos y brillo",
        "Farbe für Punkte und Glühen",
        "Couleur des points et de la lueur",
    ),
    (
        "Custom dot and glow color",
        "Color personalizado de puntos y brillo",
        "Benutzerdefinierte Farbe für Punkte und Glühen",
        "Couleur personnalisée des points et de la lueur",
    ),
    ("Font", "Fuente", "Schrift", "Police"),
    (
        "Restart SnapLauncher to use it.",
        "Reinicia SnapLauncher para usarla.",
        "SnapLauncher neu starten, um sie zu verwenden.",
        "Redémarrez SnapLauncher pour l’utiliser.",
    ),
    (
        "Geist (default)",
        "Geist (predeterminada)",
        "Geist (Standard)",
        "Geist (par défaut)",
    ),
    (
        "Choose Font…",
        "Elegir fuente…",
        "Schriftart wählen…",
        "Choisir une police…",
    ),
    (
        "Choose font file",
        "Elegir archivo de fuente",
        "Schriftdatei wählen",
        "Choisir un fichier de police",
    ),
    ("Default", "Predeterminada", "Standard", "Par défaut"),
    (
        "Text size",
        "Tamaño del texto",
        "Textgröße",
        "Taille du texte",
    ),
    (
        "Restart SnapLauncher to apply.",
        "Reinicia SnapLauncher para aplicarlo.",
        "SnapLauncher neu starten, um es anzuwenden.",
        "Redémarrez SnapLauncher pour l’appliquer.",
    ),
    (
        "Use schedule",
        "Usar horario",
        "Zeitplan verwenden",
        "Utiliser un horaire",
    ),
    (
        "Overrides the theme at these times.",
        "Cambia el tema a estas horas.",
        "Überschreibt das Design zu diesen Zeiten.",
        "Remplace le thème à ces heures.",
    ),
    ("Light from", "Claro desde", "Hell ab", "Clair à partir de"),
    (
        "Dark from",
        "Oscuro desde",
        "Dunkel ab",
        "Sombre à partir de",
    ),
    (
        "Use HH:MM, such as 07:00",
        "Usa HH:MM, como 07:00",
        "HH:MM verwenden, z. B. 07:00",
        "Utilisez HH:MM, par exemple 07:00",
    ),
    ("Snippets", "Fragmentos", "Textbausteine", "Extraits"),
    (
        "Quicklinks",
        "Enlaces rápidos",
        "Schnelllinks",
        "Liens rapides",
    ),
    ("Aliases", "Alias", "Aliasse", "Alias"),
    (
        "Web searches",
        "Búsquedas web",
        "Websuche",
        "Recherches web",
    ),
    (
        "Search folders",
        "Carpetas de búsqueda",
        "Suchordner",
        "Dossiers de recherche",
    ),
    (
        "Excluded folders",
        "Carpetas excluidas",
        "Ausgeschlossene Ordner",
        "Dossiers exclus",
    ),
    (
        "Clipboard skip apps",
        "Aplicaciones ignoradas",
        "Ausgenommene Apps",
        "Applications ignorées",
    ),
    (
        "Add snippet",
        "Añadir fragmento",
        "Textbaustein hinzufügen",
        "Ajouter un extrait",
    ),
    (
        "Add quicklink",
        "Añadir enlace rápido",
        "Schnelllink hinzufügen",
        "Ajouter un lien rapide",
    ),
    (
        "Add alias",
        "Añadir alias",
        "Alias hinzufügen",
        "Ajouter un alias",
    ),
    (
        "Add web search",
        "Añadir búsqueda web",
        "Websuche hinzufügen",
        "Ajouter une recherche web",
    ),
    (
        "Add folder",
        "Añadir carpeta",
        "Ordner hinzufügen",
        "Ajouter un dossier",
    ),
    (
        "Add exclusion",
        "Añadir exclusión",
        "Ausschluss hinzufügen",
        "Ajouter une exclusion",
    ),
    (
        "Add app",
        "Añadir aplicación",
        "App hinzufügen",
        "Ajouter une application",
    ),
    ("Name", "Nombre", "Name", "Nom"),
    ("Alias", "Alias", "Alias", "Alias"),
    ("Folder", "Carpeta", "Ordner", "Dossier"),
    ("App", "Aplicación", "App", "Application"),
    (
        "Link or path",
        "Enlace o ruta",
        "Link oder Pfad",
        "Lien ou chemin",
    ),
    ("Title", "Título", "Titel", "Titre"),
    (
        "Search link or URL",
        "Enlace o URL de búsqueda",
        "Suchlink oder URL",
        "Lien ou URL de recherche",
    ),
    (
        "Searched by Search Files.",
        "Se busca con Buscar archivos.",
        "Wird von Dateien suchen durchsucht.",
        "Recherché par Rechercher des fichiers.",
    ),
    (
        "Left out of file search.",
        "Se excluye de la búsqueda de archivos.",
        "Von der Dateisuche ausgenommen.",
        "Exclu du recherche de fichiers.",
    ),
    (
        "Clipboard history ignores this app.",
        "El historial del portapapeles ignora esta aplicación.",
        "Der Zwischenablageverlauf ignoriert diese App.",
        "L’historique du presse-papiers ignore cette application.",
    ),
    (
        "Process names like keepass.exe. Clips copied from them are not saved.",
        "Nombres de proceso como keepass.exe. Lo copiado desde ellos no se guarda.",
        "Prozessnamen wie keepass.exe. Daraus kopierte Einträge werden nicht gespeichert.",
        "Noms de processus comme keepass.exe. Les éléments qui en proviennent ne sont pas enregistrés.",
    ),
    (
        "App or command title",
        "Título de aplicación o comando",
        "Titel der App oder des Befehls",
        "Titre d’application ou de commande",
    ),
    (
        "No app or command has this name yet.",
        "Ninguna aplicación o comando tiene este nombre todavía.",
        "Keine App und kein Befehl hat diesen Namen bisher.",
        "Aucune application ou commande ne porte encore ce nom.",
    ),
    (
        "Add {query} where the search terms go.",
        "Añade {query} donde van los términos de búsqueda.",
        "{query} dort einfügen, wo die Suchbegriffe hingehören.",
        "Ajoutez {query} à l’endroit des termes de recherche.",
    ),
    (
        "Give it a name.",
        "Dale un nombre.",
        "Geben Sie ihm einen Namen.",
        "Donnez-lui un nom.",
    ),
    (
        "Enter a folder path.",
        "Introduce una ruta de carpeta.",
        "Geben Sie einen Ordnerpfad ein.",
        "Saisissez un chemin de dossier.",
    ),
    (
        "Enter an app name.",
        "Introduce un nombre de aplicación.",
        "Geben Sie einen App-Namen ein.",
        "Saisissez un nom d’application.",
    ),
    (
        "Enter the text to paste.",
        "Introduce el texto que se pegará.",
        "Geben Sie den einzufügenden Text ein.",
        "Saisissez le texte à coller.",
    ),
    (
        "Enter a link or path.",
        "Introduce un enlace o ruta.",
        "Geben Sie einen Link oder Pfad ein.",
        "Saisissez un lien ou un chemin.",
    ),
    (
        "Enter a link or URL.",
        "Introduce un enlace o URL.",
        "Geben Sie einen Link oder eine URL ein.",
        "Saisissez un lien ou une URL.",
    ),
    (
        "That folder is already searched.",
        "Esa carpeta ya se está buscando.",
        "Dieser Ordner wird bereits durchsucht.",
        "Ce dossier est déjà recherché.",
    ),
    (
        "That folder is already excluded.",
        "Esa carpeta ya está excluida.",
        "Dieser Ordner ist bereits ausgeschlossen.",
        "Ce dossier est déjà exclu.",
    ),
    (
        "That app is already skipped.",
        "Esa aplicación ya se está ignorando.",
        "Diese App wird bereits übersprungen.",
        "Cette application est déjà ignorée.",
    ),
    (
        "There is already {noun} called {name}.",
        "Ya existe {noun} llamado {name}.",
        "Es gibt bereits {noun} namens {name}.",
        "Il existe déjà {noun} nommé {name}.",
    ),
    (
        "a snippet",
        "un fragmento",
        "einen Textbaustein",
        "un extrait",
    ),
    (
        "a quicklink",
        "un enlace rápido",
        "einen Schnelllink",
        "un lien rapide",
    ),
    ("an alias", "un alias", "einen Alias", "un alias"),
    (
        "a web search",
        "una búsqueda web",
        "eine Websuche",
        "une recherche web",
    ),
    (
        "a search folder",
        "una carpeta de búsqueda",
        "einen Suchordner",
        "un dossier de recherche",
    ),
    (
        "an excluded folder",
        "una carpeta excluida",
        "einen ausgeschlossenen Ordner",
        "un dossier exclu",
    ),
    (
        "a skipped app",
        "una aplicación ignorada",
        "eine übersprungene App",
        "une application ignorée",
    ),
    (
        "That entry changed in the config file. Nothing was saved.",
        "Esa entrada cambió en el archivo de configuración. No se guardó nada.",
        "Dieser Eintrag wurde in der Konfigurationsdatei geändert. Nichts wurde gespeichert.",
        "Cette entrée a changé dans le fichier de configuration. Rien n’a été enregistré.",
    ),
    ("General", "General", "Allgemein", "Général"),
    ("Language", "Idioma", "Sprache", "Langue"),
    (
        "Open at login",
        "Abrir al iniciar sesión",
        "Beim Anmelden öffnen",
        "Ouvrir à la connexion",
    ),
    (
        "SnapLauncher starts with Windows and waits out of sight.",
        "SnapLauncher se inicia con Windows y espera fuera de la vista.",
        "SnapLauncher startet mit Windows und wartet unsichtbar.",
        "SnapLauncher démarre avec Windows et attend en arrière-plan.",
    ),
    (
        "Clipboard history",
        "Historial del portapapeles",
        "Zwischenablageverlauf",
        "Historique du presse-papiers",
    ),
    (
        "Keeps the text you copy, on this PC only.",
        "Guarda el texto que copias, solo en este PC.",
        "Speichert kopierten Text, nur auf diesem PC.",
        "Conserve le texte que vous copiez, sur ce PC uniquement.",
    ),
    (
        "Keep images",
        "Guardar imágenes",
        "Bilder speichern",
        "Conserver les images",
    ),
    (
        "Copied pictures and screenshots, up to 200 MB.",
        "Imágenes y capturas copiadas, hasta 200 MB.",
        "Kopierte Bilder und Screenshots, bis zu 200 MB.",
        "Images et captures copiées, jusqu’à 200 Mo.",
    ),
    (
        "Keep copied files",
        "Guardar archivos copiados",
        "Kopierte Dateien speichern",
        "Conserver les fichiers copiés",
    ),
    (
        "Files copied in Explorer show up in clipboard history.",
        "Los archivos copiados en el Explorador aparecen en el historial.",
        "Im Explorer kopierte Dateien erscheinen im Zwischenablageverlauf.",
        "Les fichiers copiés dans l’Explorateur apparaissent dans l’historique.",
    ),
    (
        "Clear copied text after",
        "Borrar texto copiado tras",
        "Kopierten Text löschen nach",
        "Effacer le texte copié après",
    ),
    (
        "SnapLauncher clears what it copied if it is still on the clipboard.",
        "SnapLauncher borra lo que copió si sigue en el portapapeles.",
        "SnapLauncher löscht Kopiertes, wenn es noch in der Zwischenablage ist.",
        "SnapLauncher efface ce qu’il a copié si c’est encore dans le presse-papiers.",
    ),
    ("Never", "Nunca", "Nie", "Jamais"),
    (
        "Clips to keep",
        "Elementos a guardar",
        "Einträge behalten",
        "Éléments à conserver",
    ),
    (
        "Pinned clips stay whatever the number.",
        "Los elementos fijados se conservan sea cual sea el número.",
        "Angeheftete Einträge bleiben unabhängig von der Zahl.",
        "Les éléments épinglés restent quel que soit le nombre.",
    ),
    (
        "Sync folder",
        "Carpeta de sincronización",
        "Synchronisierungsordner",
        "Dossier de synchronisation",
    ),
    (
        "Keep settings, usage and optionally clipboard history in sync through a cloud folder.",
        "Sincroniza ajustes, uso y opcionalmente el historial mediante una carpeta en la nube.",
        "Einstellungen, Nutzung und optional den Zwischenablageverlauf über einen Cloud-Ordner synchronisieren.",
        "Synchroniser les paramètres, l’utilisation et éventuellement l’historique via un dossier cloud.",
    ),
    ("Not set", "Sin definir", "Nicht festgelegt", "Non défini"),
    (
        "Choose Folder…",
        "Elegir carpeta…",
        "Ordner wählen…",
        "Choisir un dossier…",
    ),
    (
        "Choose sync folder",
        "Elegir carpeta de sincronización",
        "Synchronisierungsordner wählen",
        "Choisir le dossier de synchronisation",
    ),
    ("Clear", "Borrar", "Leeren", "Effacer"),
    (
        "Sync clipboard history",
        "Sincronizar historial del portapapeles",
        "Zwischenablageverlauf synchronisieren",
        "Synchroniser l’historique du presse-papiers",
    ),
    (
        "Also sync copied text and images. On by default only if you turn it on.",
        "Sincroniza también texto e imágenes copiados. Solo se activa si lo activas tú.",
        "Auch kopierten Text und Bilder synchronisieren. Standardmäßig nur an, wenn Sie es einschalten.",
        "Synchronise aussi le texte et les images copiés. Actif par défaut seulement si vous l’activez.",
    ),
    (
        "Sync now",
        "Sincronizar ahora",
        "Jetzt synchronisieren",
        "Synchroniser maintenant",
    ),
    (
        "Config file",
        "Archivo de configuración",
        "Konfigurationsdatei",
        "Fichier de configuration",
    ),
    (
        "Everything else lives in the config file. Run Reload in SnapLauncher after editing it.",
        "Todo lo demás está en el archivo de configuración. Ejecuta Recargar en SnapLauncher tras editarlo.",
        "Alles andere steht in der Konfigurationsdatei. Nach dem Bearbeiten in SnapLauncher Neu laden ausführen.",
        "Tout le reste se trouve dans le fichier de configuration. Lancez Recharger dans SnapLauncher après l’avoir modifié.",
    ),
    (
        "Edit config file",
        "Editar archivo de configuración",
        "Konfigurationsdatei bearbeiten",
        "Modifier le fichier de configuration",
    ),
    ("Scripts", "Scripts", "Skripte", "Scripts"),
    (
        "Scripts in this folder show up as commands.",
        "Los scripts de esta carpeta aparecen como comandos.",
        "Skripte in diesem Ordner erscheinen als Befehle.",
        "Les scripts de ce dossier apparaissent comme des commandes.",
    ),
    (
        "Open folder",
        "Abrir carpeta",
        "Ordner öffnen",
        "Ouvrir le dossier",
    ),
    ("Plugins", "Complementos", "Plugins", "Extensions"),
    (
        "Open the folder plugins live in.",
        "Abre la carpeta donde están los complementos.",
        "Ordner mit den Plugins öffnen.",
        "Ouvre le dossier des extensions.",
    ),
    (
        "Open Plugins Folder",
        "Abrir carpeta de complementos",
        "Plugin-Ordner öffnen",
        "Ouvrir le dossier des extensions",
    ),
    (
        "Export Settings",
        "Exportar configuración",
        "Einstellungen exportieren",
        "Exporter les paramètres",
    ),
    (
        "Save your settings to a backup file.",
        "Guarda tus ajustes en un archivo de copia de seguridad.",
        "Einstellungen in einer Sicherungsdatei speichern.",
        "Enregistrer vos paramètres dans un fichier de sauvegarde.",
    ),
    (
        "Export Settings…",
        "Exportar configuración…",
        "Einstellungen exportieren…",
        "Exporter les paramètres…",
    ),
    (
        "Import Settings",
        "Importar configuración",
        "Einstellungen importieren",
        "Importer les paramètres",
    ),
    (
        "Load settings from a backup file.",
        "Carga ajustes desde un archivo de copia de seguridad.",
        "Einstellungen aus einer Sicherungsdatei laden.",
        "Charger les paramètres depuis un fichier de sauvegarde.",
    ),
    (
        "Import Settings…",
        "Importar configuración…",
        "Einstellungen importieren…",
        "Importer les paramètres…",
    ),
    (
        "Reset Settings",
        "Restablecer configuración",
        "Einstellungen zurücksetzen",
        "Réinitialiser les paramètres",
    ),
    (
        "Restore all settings to their defaults.",
        "Restaura todos los ajustes a sus valores predeterminados.",
        "Alle Einstellungen auf die Standardwerte zurücksetzen.",
        "Rétablir tous les paramètres par défaut.",
    ),
    (
        "Reset Settings…",
        "Restablecer configuración…",
        "Einstellungen zurücksetzen…",
        "Réinitialiser les paramètres…",
    ),
    (
        "Reset?",
        "¿Restablecer?",
        "Zurücksetzen?",
        "Réinitialiser ?",
    ),
    ("Online", "En línea", "Online", "En ligne"),
    (
        "Check for updates",
        "Buscar actualizaciones",
        "Nach Updates suchen",
        "Rechercher des mises à jour",
    ),
    (
        "Currency rates",
        "Tipos de cambio",
        "Wechselkurse",
        "Taux de change",
    ),
    (
        "{version} is available.",
        "{version} está disponible.",
        "{version} ist verfügbar.",
        "{version} est disponible.",
    ),
    (
        "You have {version}. Asks GitHub once a day.",
        "Tienes la versión {version}. Pregunta a GitHub una vez al día.",
        "Sie haben {version}. Fragt GitHub einmal am Tag.",
        "Vous avez {version}. Interroge GitHub une fois par jour.",
    ),
    (
        "Daily rates from the European Central Bank, through frankfurter.dev. What you type isn't sent.",
        "Tipos diarios del Banco Central Europeo, mediante frankfurter.dev. Lo que escribes no se envía.",
        "Tägliche Kurse der Europäischen Zentralbank über frankfurter.dev. Was Sie tippen, wird nicht gesendet.",
        "Taux quotidiens de la Banque centrale européenne, via frankfurter.dev. Ce que vous tapez n’est pas envoyé.",
    ),
    (
        "Open Settings",
        "Abrir configuración",
        "Einstellungen öffnen",
        "Ouvrir les paramètres",
    ),
    (
        "Search Snippets",
        "Buscar fragmentos",
        "Textbausteine suchen",
        "Rechercher des extraits",
    ),
    (
        "Restore Deleted Clips",
        "Restaurar elementos eliminados",
        "Gelöschte Elemente wiederherstellen",
        "Restaurer les éléments supprimés",
    ),
    ("Reload", "Recargar", "Neu laden", "Recharger"),
    (
        "Edit Config File",
        "Editar archivo de configuración",
        "Konfigurationsdatei bearbeiten",
        "Modifier le fichier de configuration",
    ),
    (
        "Quit SnapLauncher",
        "Salir de SnapLauncher",
        "SnapLauncher beenden",
        "Quitter SnapLauncher",
    ),
    (
        "Sync Now",
        "Sincronizar ahora",
        "Jetzt synchronisieren",
        "Synchroniser maintenant",
    ),
    (
        "Display Off",
        "Apagar pantalla",
        "Bildschirm ausschalten",
        "Éteindre l’écran",
    ),
    (
        "Brightness Up",
        "Subir brillo",
        "Helligkeit erhöhen",
        "Augmenter la luminosité",
    ),
    (
        "Brightness Down",
        "Bajar brillo",
        "Helligkeit verringern",
        "Diminuer la luminosité",
    ),
    (
        "Toggle Wi-Fi",
        "Activar o desactivar Wi-Fi",
        "WLAN umschalten",
        "Activer/désactiver le Wi-Fi",
    ),
    (
        "Toggle Bluetooth",
        "Activar o desactivar Bluetooth",
        "Bluetooth umschalten",
        "Activer/désactiver Bluetooth",
    ),
    (
        "Toggle Night Light",
        "Activar o desactivar luz nocturna",
        "Nachtlicht umschalten",
        "Activer/désactiver l’éclairage nocturne",
    ),
    (
        "Open Download Page",
        "Abrir página de descarga",
        "Downloadseite öffnen",
        "Ouvrir la page de téléchargement",
    ),
    (
        "Download and Install",
        "Descargar e instalar",
        "Herunterladen und installieren",
        "Télécharger et installer",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_translate_and_overrides_win() {
        set_language("");
        assert_eq!(language(), "en");
        assert_eq!(tr("Settings"), "Settings");
        assert_eq!(
            tr_args("Argument {n} of {m}", &[("n", "1"), ("m", "2")]),
            "Argument 1 of 2"
        );
        set_language("ES");
        assert_eq!(language(), "es");
        assert_eq!(tr("Settings"), "Configuración");
        assert_eq!(tr("Unknown string"), "Unknown string");
        assert_eq!(
            tr_args("Argument {n} of {m}", &[("n", "1"), ("m", "2")]),
            "Argumento 1 de 2"
        );
        let pack = HashMap::from([
            ("Settings".to_owned(), "Ajustes".to_owned()),
            ("Custom".to_owned(), "Propio".to_owned()),
        ]);
        install_overrides("es", pack);
        assert_eq!(tr("Settings"), "Ajustes");
        assert_eq!(tr("Custom"), "Propio");
        assert_eq!(tr("Open"), "Abrir");
        assert_eq!(
            parse_overrides(br#"{"Settings":"Ajustes"}"#),
            Some(HashMap::from([(
                "Settings".to_owned(),
                "Ajustes".to_owned()
            )]))
        );
        assert_eq!(parse_overrides(b"not json"), None);
        set_language("zz");
        assert_eq!(tr("Settings"), "Settings");
        let other = HashMap::from([("Settings".to_owned(), "Réglages".to_owned())]);
        install_overrides("fr", other);
        set_language("fr");
        assert_eq!(tr("Settings"), "Réglages");
        assert_eq!(tr("Open"), "Ouvrir");
        set_language("en");
        assert_eq!(tr("Settings"), "Settings");
        install_overrides("es", HashMap::new());
        install_overrides("fr", HashMap::new());
    }
}
