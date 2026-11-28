//! Titres complets des jeux, depuis les bases de GameTDB (une par console), rafraîchies tous les 30 jours.

use crate::{covers, storage, AppState, GAMES_FILE};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Console, adresse de la base, nom du fichier local
const BASES: [(&str, &str, &str); 2] = [
    ("ds", "https://www.gametdb.com/dstdb.txt", "dstdb.txt"),
    ("3ds", "https://www.gametdb.com/3dstdb.txt", "3dstdb.txt"),
];
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 3600);

fn file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    Ok(storage::data_dir(app)?.join(name))
}

// La première ligne du fichier commence par "TITLES"
fn looks_valid(path: &Path) -> bool {
    let mut magic = [0u8; 6];
    File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"TITLES"
}

fn is_stale(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age > MAX_AGE)
}

/// Consoles présentes dans la bibliothèque.
fn consoles_in_library(app: &AppHandle) -> HashSet<String> {
    app.state::<AppState>().games.lock().unwrap().iter().map(|g| g.console.clone()).collect()
}

/// Télécharge les bases absentes ou anciennes, seulement pour les consoles de la bibliothèque.
/// NoCurl si curl manque, None sinon.
pub fn refresh(app: &AppHandle) -> Option<covers::Fetch> {
    let used = consoles_in_library(app);
    for (console, url, name) in BASES {
        if !used.contains(console) {
            continue;
        }
        let Ok(path) = file(app, name) else { continue };
        if path.exists() && !is_stale(&path) {
            continue;
        }
        if let covers::Fetch::NoCurl = covers::fetch(url, &path, looks_valid) {
            return Some(covers::Fetch::NoCurl);
        }
    }
    None
}

/// Renseigne le titre complet des jeux qui n'en ont pas encore. Vrai si la liste a changé.
pub fn apply(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let mut changed = false;
    for (console, _, name) in BASES {
        let wanted: HashSet<String> = state
            .games
            .lock()
            .unwrap()
            .iter()
            .filter(|g| g.console == console && !g.code.is_empty() && g.db_title.is_none())
            .map(|g| g.code.clone())
            .collect();
        if wanted.is_empty() {
            continue;
        }
        let Ok(f) = file(app, name).and_then(|p| File::open(p).map_err(|e| e.to_string())) else { continue };

        // Lecture ligne à ligne : on ne garde en mémoire que les codes utiles
        let mut found: HashMap<String, String> = HashMap::new();
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if let Some((code, title)) = line.split_once(" = ")
                && wanted.contains(code)
            {
                found.insert(code.to_string(), title.trim().to_string());
            }
        }
        let mut games = state.games.lock().unwrap();
        for g in games.iter_mut().filter(|g| g.console == console && g.db_title.is_none()) {
            if let Some(t) = found.get(&g.code) {
                g.db_title = Some(t.clone());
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
