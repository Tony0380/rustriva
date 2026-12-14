//! Only the native file chooser supplies paths. The toolbar receives no file data.
use rustriva_edge_import::{ImportError, MAX_BYTES, Preview, preview};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    PreviewImport {},
}

pub fn requested(raw: &str) -> bool {
    serde_json::from_str::<Request>(raw).is_ok()
}

#[derive(Debug)]
pub enum Problem {
    Selection,
    Read,
    Format(ImportError),
}

pub type Outcome = Result<Preview, Problem>;

fn bounded(path: &Path) -> Result<Vec<u8>, Problem> {
    let metadata = path.symlink_metadata().map_err(|_| Problem::Read)?;
    if !metadata.is_file() {
        return Err(Problem::Read);
    }
    let file = File::open(path).map_err(|_| Problem::Read)?;
    let mut buffer = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| Problem::Read)?;
    if buffer.len() > MAX_BYTES {
        return Err(Problem::Format(ImportError::TooLarge));
    }
    Ok(buffer)
}

pub fn read(paths: &[PathBuf]) -> Outcome {
    if !(1..=2).contains(&paths.len()) {
        return Err(Problem::Selection);
    }
    let (mut favorites, mut session) = (None, None);
    for path in paths {
        let suffix = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let destination = match suffix.to_ascii_lowercase().as_str() {
            "html" | "htm" if favorites.is_none() => &mut favorites,
            "json" if session.is_none() => &mut session,
            _ => return Err(Problem::Selection),
        };
        *destination = Some(path);
    }
    let html = favorites.map(|p| bounded(p)).transpose()?;
    let json = session.map(|p| bounded(p)).transpose()?;
    preview(html.as_deref(), json.as_deref()).map_err(Problem::Format)
}

fn describe(language: &str, result: &Outcome) -> String {
    let tr = |en, it| if language == "it" { it } else { en };
    let p = match result {
        Err(Problem::Read) => return tr("Cannot read the selected file.", "Impossibile leggere il file selezionato.").into(),
        Err(Problem::Selection) => return tr(
            "Select one Edge favorites file (.html), one Rustriva session (.json), or both.",
            "Scegli un file dei preferiti di Edge (.html), una sessione Rustriva (.json) o entrambi.",
        ).into(),
        Err(Problem::Format(reason)) => return match reason {
            ImportError::TooLarge => tr("Each file must be 16 MiB or smaller.", "Ogni file deve essere di 16 MiB o meno."),
            ImportError::PreviewLimit => tr("Too many items or a field is too long.", "Troppi elementi o un campo troppo lungo."),
            ImportError::InvalidFavorites => tr("Choose an HTML favorites export.", "Scegli un file HTML esportato dai preferiti."),
            ImportError::PrivateWindow => tr("Private windows cannot be imported.", "Le finestre private non possono essere importate."),
            ImportError::UnsafeAddress => tr("The session contains an unsupported address.", "La sessione contiene un indirizzo non supportato."),
            _ => tr("Choose a valid Rustriva v1 session file.", "Scegli un file di sessione Rustriva v1 valido."),
        }.into(),
        Ok(value) => value,
    };
    let count = |n: usize, en: [&str; 2], it: [&str; 2]| {
        let i = usize::from(n != 1);
        let unit = if language == "it" { it[i] } else { en[i] };
        format!("{n} {unit}")
    };
    let mut parts = Vec::new();
    if p.has_favorites {
        parts.push(format!(
            "{}\n{} · {} · {}",
            tr("Edge favorites", "Preferiti di Edge"),
            count(p.folders, ["folder", "folders"], ["cartella", "cartelle"]),
            count(
                p.favorites,
                ["favorite", "favorites"],
                ["preferito", "preferiti"]
            ),
            count(
                p.skipped_links,
                ["link excluded", "links excluded"],
                ["link escluso", "link esclusi"]
            )
        ));
    }
    if p.has_session {
        parts.push(format!(
            "{}\n{} · {} · {} · {}\n{} · {}",
            tr("Rustriva session", "Sessione Rustriva"),
            count(p.windows, ["window", "windows"], ["finestra", "finestre"]),
            count(p.tabs, ["tab", "tabs"], ["scheda", "schede"]),
            count(
                p.pinned,
                ["pinned tab", "pinned tabs"],
                ["scheda fissata", "schede fissate"]
            ),
            count(p.groups, ["group", "groups"], ["gruppo", "gruppi"]),
            count(
                p.labeled_windows,
                ["labeled window", "labeled windows"],
                ["finestra con etichetta", "finestre con etichetta"]
            ),
            count(
                p.ambiguous_windows,
                ["ambiguous window", "ambiguous windows"],
                ["finestra ambigua", "finestre ambigue"]
            )
        ));
        parts.push(
            tr(
                "Closed workspaces and synced tabs are unavailable.",
                "Le aree di lavoro chiuse e le schede sincronizzate non sono disponibili.",
            )
            .into(),
        );
    }
    parts.push(
        tr(
            "Preview only. No pages opened or data saved.",
            "Solo anteprima. Nessuna pagina aperta e nessun dato salvato.",
        )
        .into(),
    );
    parts.join("\n\n")
}

#[cfg(any(windows, target_os = "macos"))]
pub fn choose(window: &tao::window::Window, language: &str) -> Option<Vec<PathBuf>> {
    let title = if language == "it" {
        "Anteprima dei preferiti di Edge o di una sessione Rustriva"
    } else {
        "Preview Edge favorites or a Rustriva session"
    };
    rfd::FileDialog::new()
        .set_parent(window)
        .set_title(title)
        .add_filter("HTML / JSON", &["html", "htm", "json"])
        .pick_files()
}

#[cfg(any(windows, target_os = "macos"))]
pub fn show(window: &tao::window::Window, language: &str, result: Outcome) {
    let title = if language == "it" {
        "Anteprima importazione"
    } else {
        "Import preview"
    };
    let level = if result.is_ok() {
        rfd::MessageLevel::Info
    } else {
        rfd::MessageLevel::Warning
    };
    rfd::MessageDialog::new()
        .set_parent(window)
        .set_level(level)
        .set_title(title)
        .set_description(describe(language, &result))
        .show();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name)
    }

    #[test]
    fn preview_reads_the_two_selected_formats_in_either_order_and_only_returns_counts() {
        let pair = [fixture("session-v1.json"), fixture("favorites.html")];
        let first = read(&pair).unwrap();
        let mut reversed = pair.clone();
        reversed.reverse();
        assert_eq!(first, read(&reversed).unwrap());
        assert_eq!(
            (first.folders, first.favorites, first.skipped_links),
            (3, 4, 1)
        );
        assert_eq!(
            (first.windows, first.tabs, first.pinned, first.groups),
            (2, 4, 1, 1)
        );
        assert!(!read(&pair[..1]).unwrap().has_favorites);
        assert!(!read(&pair[1..]).unwrap().has_session);
        let it = describe("it", &Ok(first));
        assert!(it.contains("4 schede · 1 scheda fissata · 1 gruppo"));
        assert!(it.contains("1 link escluso"));
        let en = describe("en", &Ok(first));
        assert!(
            en.contains("4 tabs · 1 pinned tab · 1 group\n1 labeled window · 1 ambiguous window")
        );
        assert!(en.contains("1 link excluded"));
        assert!(!describe("en", &Ok(first)).contains("Portal"));
    }

    #[test]
    fn paths_are_never_accepted_from_ipc_and_malformed_selections_fail_closed() {
        assert!(requested(r#"{"preview_import":{}}"#));
        assert!(!requested(r#"{"preview_import":{"path":"any"}}"#));
        assert!(matches!(read(&[]), Err(Problem::Selection)));
        assert!(matches!(
            read(&[fixture("session-v1.json"), fixture("session-v1.json")]),
            Err(Problem::Selection)
        ));
        assert!(matches!(
            read(&[fixture("anything.txt")]),
            Err(Problem::Selection)
        ));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("large.HTML");
        File::create(&path)
            .unwrap()
            .set_len(MAX_BYTES as u64 + 1)
            .unwrap();
        assert!(matches!(
            read(&[path]),
            Err(Problem::Format(ImportError::TooLarge))
        ));
    }
}
