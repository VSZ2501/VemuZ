//! Bases No-Intro de libretro (consoles que GameTDB ne couvre pas, comme la Super Nintendo).
//! Le fichier DAT associe l'empreinte CRC32 de chaque cartouche à son nom exact, par exemple
//! « Super Mario World (USA) ». Ce nom donne un titre lisible et l'adresse de la jaquette dans
//! le dépôt libretro-thumbnails. Base rafraîchie tous les 30 jours, seulement si la console est utilisée.

use crate::{covers, storage, AppState, GAMES_FILE};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager};

struct Base {
    console: &'static str,
    dat: &'static str,
    file: &'static str,
    /// Dépôt GitHub des jaquettes (libretro-thumbnails)
    thumbs: &'static str,
}

const BASES: [Base; 1] = [Base {
    console: "snes",
    dat: "https://raw.githubusercontent.com/libretro/libretro-database/master/metadat/no-intro/Nintendo%20-%20Super%20Nintendo%20Entertainment%20System.dat",
    file: "snes.dat",
    thumbs: "Nintendo_-_Super_Nintendo_Entertainment_System",
}];

const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 3600);

fn base(console: &str) -> Option<&'static Base> {
    BASES.iter().find(|b| b.console == console)
}

/// Console dont les titres et les jaquettes viennent de libretro.
pub fn covers(console: &str) -> bool {
    base(console).is_some()
}

fn file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    Ok(storage::data_dir(app)?.join(name))
}

fn looks_valid(path: &Path) -> bool {
    let mut magic = [0u8; 10];
    File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"clrmamepro"
}

fn is_stale(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age > MAX_AGE)
}

/// Télécharge les bases absentes ou anciennes des consoles présentes dans la bibliothèque.
pub fn refresh(app: &AppHandle) -> Option<covers::Fetch> {
    let used: HashSet<String> = app.state::<AppState>().games.lock().unwrap().iter().map(|g| g.console.clone()).collect();
    for b in BASES.iter().filter(|b| used.contains(b.console)) {
        let Ok(path) = file(app, b.file) else { continue };
        if path.exists() && !is_stale(&path) {
            continue;
        }
        if let covers::Fetch::NoCurl = covers::fetch(b.dat, &path, looks_valid) {
            return Some(covers::Fetch::NoCurl);
        }
    }
    None
}

/// Lit un fichier DAT ligne à ligne et ne garde que les CRC voulus : CRC vers nom du jeu.
fn lookup(reader: impl BufRead, wanted: &HashSet<String>) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let mut name = String::new();
    for line in reader.lines().map_while(Result::ok) {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("name \"") {
            name = rest.trim_end_matches('"').to_string();
        } else if l.starts_with("rom (")
            && let Some(crc) = l.split_whitespace().skip_while(|w| *w != "crc").nth(1)
        {
            let crc = crc.to_ascii_uppercase();
            if wanted.contains(&crc) && !name.is_empty() {
                found.entry(crc).or_insert_with(|| name.clone());
            }
        }
    }
    found
}

/// Titre lisible : sans les mentions entre parenthèses ou crochets, « Zelda, The - X » devient « The Zelda - X ».
pub fn pretty(name: &str) -> String {
    let mut s = String::new();
    let mut depth = 0;
    for c in name.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ if depth == 0 => s.push(c),
            _ => {}
        }
    }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (head, tail) = match s.split_once(" - ") {
        Some((h, t)) => (h.to_string(), format!(" - {t}")),
        None => (s.clone(), String::new()),
    };
    match head.strip_suffix(", The") {
        Some(h) => format!("The {h}{tail}"),
        None => s,
    }
}

/// Renseigne le nom No-Intro et le titre des jeux qui n'en ont pas encore. Vrai si la liste a changé.
pub fn apply(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let mut changed = false;
    for b in &BASES {
        let wanted: HashSet<String> = state
            .games
            .lock()
            .unwrap()
            .iter()
            .filter(|g| g.console == b.console && !g.code.is_empty() && g.db_name.is_none())
            .map(|g| g.code.clone())
            .collect();
        if wanted.is_empty() {
            continue;
        }
        let Ok(f) = file(app, b.file).and_then(|p| File::open(p).map_err(|e| e.to_string())) else { continue };
        let found = lookup(BufReader::new(f), &wanted);
        let mut games = state.games.lock().unwrap();
        for g in games.iter_mut().filter(|g| g.console == b.console && g.db_name.is_none()) {
            if let Some(name) = found.get(&g.code) {
                g.db_title = Some(pretty(name));
                g.db_name = Some(name.clone());
                changed = true;
            }
        }
    }
    if changed {
        let mut games = state.games.lock().unwrap();
        games.sort_by_key(|g| g.display_title().to_lowercase());
        let _ = storage::save(app, GAMES_FILE, &*games);
    }
    changed
}

/// Adresse de la jaquette d'un jeu. libretro remplace &*/:`<>?\| par « _ » dans les noms de fichiers.
pub fn cover_url(console: &str, name: &str) -> Option<String> {
    let b = base(console)?;
    let file: String = name.chars().map(|c| if "&*/:`<>?\\|".contains(c) { '_' } else { c }).collect();
    let encoded: String = format!("{file}.png")
        .bytes()
        .map(|c| if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") })
        .collect();
    Some(format!("https://raw.githubusercontent.com/libretro-thumbnails/{}/master/Named_Boxarts/{encoded}", b.thumbs))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAT: &str = "clrmamepro (\n\tname \"Nintendo - Super Nintendo Entertainment System\"\n)\n\ngame (\n\tname \"Super Mario World (USA)\"\n\tregion \"USA\"\n\trom ( name \"Super Mario World (USA).sfc\" size 524288 crc B19ED489 md5 00 sha1 00 )\n)\ngame (\n\tname \"Legend of Zelda, The - A Link to the Past (Europe)\"\n\trom ( name \"x.sfc\" size 1 crc 7c4c4b2b md5 00 )\n)\n";

    #[test]
    fn retrouve_les_jeux_par_crc() {
        let wanted: HashSet<String> = ["B19ED489".to_string(), "7C4C4B2B".to_string(), "00000000".to_string()].into();
        let found = lookup(DAT.as_bytes(), &wanted);
        assert_eq!(found.get("B19ED489").map(String::as_str), Some("Super Mario World (USA)"));
        assert_eq!(found.get("7C4C4B2B").map(String::as_str), Some("Legend of Zelda, The - A Link to the Past (Europe)"));
        assert!(!found.contains_key("00000000"));
    }

    #[test]
    fn titres_lisibles() {
        assert_eq!(pretty("Super Mario World (USA)"), "Super Mario World");
        assert_eq!(pretty("Legend of Zelda, The - A Link to the Past (Europe) (Rev 1)"), "The Legend of Zelda - A Link to the Past");
        assert_eq!(pretty("Addams Family, The (USA)"), "The Addams Family");
        assert_eq!(pretty("Super Mario All-Stars + Super Mario World (USA) [b]"), "Super Mario All-Stars + Super Mario World");
    }

    #[test]
    fn adresse_des_jaquettes() {
        assert_eq!(
            cover_url("snes", "Super Mario World (USA)").unwrap(),
            "https://raw.githubusercontent.com/libretro-thumbnails/Nintendo_-_Super_Nintendo_Entertainment_System/master/Named_Boxarts/Super%20Mario%20World%20%28USA%29.png"
        );
        assert!(cover_url("snes", "Mega Man X2: Test & Co").unwrap().ends_with("Mega%20Man%20X2_%20Test%20_%20Co.png"));
        assert_eq!(cover_url("ds", "x"), None);
    }
}
