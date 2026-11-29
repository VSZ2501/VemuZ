//! Sauvegardes des jeux : où l'émulateur les écrit, copies automatiques, restauration.
//! DS : un fichier nommé d'après la ROM (pour une archive : la ROM qu'elle contient), avec l'extension
//! et le dossier de l'émulateur. 3DS : un dossier repéré par l'identifiant du jeu (`SaveLayout::title_dir`).
//! Les copies sont des fichiers `<horodatage>.sav` ou des dossiers `<horodatage>`.

use crate::archive;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Nombre de copies automatiques gardées par jeu
pub const KEEP: usize = 10;

#[derive(Serialize, Clone)]
pub struct FileInfo {
    pub id: String,
    pub path: String,
    pub size: u64,
    /// Dernière modification, en millisecondes depuis l'epoch Unix
    pub modified: u64,
}

#[derive(Serialize)]
pub struct StateInfo {
    pub slot: u8,
    pub modified: u64,
}

#[derive(Serialize)]
pub struct SaveInfo {
    /// Emplacement attendu de la sauvegarde (même si elle n'existe pas encore)
    pub expected: Option<String>,
    pub save: Option<FileInfo>,
    pub states: Vec<StateInfo>,
    pub backups: Vec<FileInfo>,
}

/// Où et sous quel nom un émulateur range les sauvegardes d'un jeu.
pub struct SaveLayout {
    /// Dossier des sauvegardes ; None : à côté de la ROM
    pub save_dir: Option<PathBuf>,
    /// Dossier des sauvegardes rapides ; None : à côté de la ROM
    pub state_dir: Option<PathBuf>,
    /// Extension de la sauvegarde ("sav", "dsv")
    pub save_ext: &'static str,
    /// Début de l'extension des sauvegardes rapides, suivi du numéro d'emplacement ("ml" donne .ml0) ;
    /// vide : sauvegardes rapides non affichées
    pub state_ext: &'static str,
    /// 3DS : dossier « title » de la carte SD émulée ; la sauvegarde est le dossier
    /// `<title_dir>/<8 premiers chiffres de l'identifiant>/<8 derniers>/data/00000001`
    pub title_dir: Option<PathBuf>,
}

impl SaveLayout {
    /// Fichier nommé d'après la ROM (DS).
    pub fn file(save_dir: Option<PathBuf>, state_dir: Option<PathBuf>, save_ext: &'static str, state_ext: &'static str) -> Self {
        SaveLayout { save_dir, state_dir, save_ext, state_ext, title_dir: None }
    }
}

/// Dossier et nom de base (sans extension) utilisés par l'émulateur pour ce jeu.
fn rom_base(game: &Path) -> Option<(PathBuf, String)> {
    let dir = game.parent()?.to_path_buf();
    // Archive DS : la ROM qu'elle contient ; autre archive (Super Nintendo) : le nom de l'archive
    let name = if archive::is_archive(game) {
        archive::first_nds_name(game).unwrap_or(game.file_name()?.to_string_lossy().into_owned())
    } else {
        game.file_name()?.to_string_lossy().into_owned()
    };
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s).to_string();
    Some((dir, stem))
}

/// Chemin de la sauvegarde de ce jeu (même si elle n'existe pas encore).
/// `title_id` : identifiant 3DS sur 16 chiffres hexadécimaux.
pub fn save_file(game: &Path, title_id: Option<&str>, layout: &SaveLayout) -> Option<PathBuf> {
    if let Some(title_dir) = &layout.title_dir {
        let id = title_id.filter(|t| t.len() == 16)?.to_lowercase();
        return Some(title_dir.join(&id[..8]).join(&id[8..]).join("data").join("00000001"));
    }
    let (dir, stem) = rom_base(game)?;
    Some(layout.save_dir.clone().unwrap_or(dir).join(format!("{stem}.{}", layout.save_ext)))
}

fn modified_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// Contenu d'une sauvegarde : un fichier (chemin relatif vide) ou les fichiers d'un dossier, triés.
type Snapshot = Vec<(PathBuf, Vec<u8>)>;

fn snapshot(path: &Path) -> Option<Snapshot> {
    if path.is_file() {
        return Some(vec![(PathBuf::new(), fs::read(path).ok()?)]);
    }
    if !path.is_dir() {
        return None;
    }
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for e in fs::read_dir(path.join(&rel)).ok()?.flatten() {
            let r = rel.join(e.file_name());
            if e.path().is_dir() {
                stack.push(r);
            } else {
                out.push((r, fs::read(e.path()).ok()?));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    (!out.is_empty()).then_some(out)
}

fn is_folder(s: &Snapshot) -> bool {
    !(s.len() == 1 && s[0].0.as_os_str().is_empty())
}

/// Écrit un contenu à la place de `dest` (fichier ou dossier).
fn write_snapshot(s: &Snapshot, dest: &Path) -> Result<(), String> {
    if !is_folder(s) {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        return fs::write(dest, &s[0].1).map_err(|e| e.to_string());
    }
    if dest.is_dir() {
        fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
    }
    for (rel, data) in s {
        let p = dest.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&p, data).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn info(path: &Path) -> Option<FileInfo> {
    let meta = fs::metadata(path).ok()?;
    let (size, modified) = if meta.is_file() {
        (meta.len(), modified_ms(&meta))
    } else {
        // Dossier : taille totale et modification la plus récente de ses fichiers
        let snap = snapshot(path)?;
        let newest = snap.iter().filter_map(|(r, _)| fs::metadata(path.join(r)).ok()).map(|m| modified_ms(&m)).max();
        (snap.iter().map(|(_, d)| d.len() as u64).sum(), newest.unwrap_or(0))
    };
    Some(FileInfo {
        id: path.file_name()?.to_string_lossy().into_owned(),
        path: path.to_string_lossy().into_owned(),
        size,
        modified,
    })
}

/// Sauvegardes rapides présentes (emplacements 0 à 9).
fn states(game: &Path, layout: &SaveLayout) -> Vec<StateInfo> {
    if layout.state_ext.is_empty() {
        return Vec::new();
    }
    let Some((dir, stem)) = rom_base(game) else { return Vec::new() };
    let dir = layout.state_dir.clone().unwrap_or(dir);
    (0..=9u8)
        .filter_map(|slot| {
            let meta = fs::metadata(dir.join(format!("{stem}.{}{slot}", layout.state_ext))).ok()?;
            Some(StateInfo { slot, modified: modified_ms(&meta) })
        })
        .collect()
}

/// Une copie : fichier `<horodatage>.sav` ou dossier `<horodatage>`.
fn is_backup(p: &Path) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if p.is_dir() {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
    } else {
        p.extension().is_some_and(|e| e == "sav")
    }
}

/// Copies d'un jeu, de la plus récente à la plus ancienne.
pub fn list_backups(dir: &Path) -> Vec<FileInfo> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut list: Vec<FileInfo> =
        entries.flatten().map(|e| e.path()).filter(|p| is_backup(p)).filter_map(|p| info(&p)).collect();
    // Les noms sont des horodatages en millisecondes, de même longueur
    list.sort_by(|a, b| b.id.cmp(&a.id));
    list
}

fn remove(path: &Path) {
    let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
}

/// Copie la sauvegarde dans `dir` si elle diffère de la dernière copie, puis garde les KEEP plus récentes.
/// Renvoie le chemin de la nouvelle copie, ou None si rien n'a été copié.
pub fn backup(save: &Path, dir: &Path) -> Result<Option<PathBuf>, String> {
    let Some(data) = snapshot(save) else { return Ok(None) };
    let list = list_backups(dir);
    if let Some(last) = list.first()
        && snapshot(Path::new(&last.path)).is_some_and(|d| d == data)
    {
        return Ok(None);
    }
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let ext = if is_folder(&data) { "" } else { ".sav" };
    let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let mut dest = dir.join(format!("{now:015}{ext}"));
    // Deux copies dans la même milliseconde : on décale
    let mut n = now;
    while dest.exists() {
        n += 1;
        dest = dir.join(format!("{n:015}{ext}"));
    }
    write_snapshot(&data, &dest)?;
    for old in list_backups(dir).iter().skip(KEEP) {
        remove(Path::new(&old.path));
    }
    Ok(Some(dest))
}

/// Remplace la sauvegarde par une copie, après avoir copié la sauvegarde actuelle.
pub fn restore(save: &Path, dir: &Path, id: &str) -> Result<(), String> {
    // L'identifiant vient du frontend : un simple nom, rien d'autre
    if id.contains(['/', '\\']) || id.contains("..") {
        return Err("Copie invalide.".into());
    }
    // Lue avant la copie de sécurité, dont la rotation peut supprimer la plus ancienne
    let data = snapshot(&dir.join(id)).ok_or("Cette copie n'existe plus.")?;
    backup(save, dir)?;
    write_snapshot(&data, save).map_err(|e| format!("Restauration impossible : {e}"))
}

/// Nom du dossier de copies d'un jeu : son code (préfixé par la console hors DS), sinon le nom de la ROM.
pub fn backup_key(console: &str, code: &str, game: &Path) -> String {
    let base = if !code.is_empty() {
        code.to_string()
    } else {
        let stem = game.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        stem.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect()
    };
    if console == "ds" { base } else { format!("{console}-{base}") }
}

pub fn get(game: &Path, title_id: Option<&str>, layout: &SaveLayout, backup_dir: &Path) -> SaveInfo {
    let expected = save_file(game, title_id, layout);
    SaveInfo {
        save: expected.as_deref().and_then(info),
        expected: expected.map(|p| p.to_string_lossy().into_owned()),
        states: states(game, layout),
        backups: list_backups(backup_dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vemuz_saves_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn chemins_de_sauvegarde() {
        let rom = Path::new("C:\\Jeux\\Mario Kart (E).nds");
        let near = SaveLayout::file(None, None, "sav", "ml");
        let elsewhere = SaveLayout::file(Some(PathBuf::from("D:\\Battery")), None, "dsv", "ds");
        assert_eq!(save_file(rom, None, &near), Some(PathBuf::from("C:\\Jeux\\Mario Kart (E).sav")));
        assert_eq!(save_file(rom, None, &elsewhere), Some(PathBuf::from("D:\\Battery\\Mario Kart (E).dsv")));
        assert_eq!(backup_key("ds", "AMCE", rom), "AMCE");
        assert_eq!(backup_key("ds", "", rom), "Mario Kart _E_");
        assert_eq!(backup_key("3ds", "AMCE", rom), "3ds-AMCE");

        let sd = SaveLayout { title_dir: Some(PathBuf::from("S:\\title")), ..SaveLayout::file(None, None, "", "") };
        let p = save_file(Path::new("C:\\Jeux\\lune.3ds"), Some("0004000000175E00"), &sd);
        assert_eq!(p, Some(PathBuf::from("S:\\title\\00040000\\00175e00\\data\\00000001")));
        assert_eq!(save_file(Path::new("C:\\x.3ds"), None, &sd), None, "identifiant inconnu");
    }

    #[test]
    fn copies_sans_doublon_et_rotation() {
        let d = temp("rotation");
        let save = d.join("jeu.sav");
        let backups = d.join("copies");

        assert_eq!(backup(&save, &backups).unwrap(), None, "pas de sauvegarde : pas de copie");
        fs::write(&save, b"v0").unwrap();
        assert!(backup(&save, &backups).unwrap().is_some());
        assert_eq!(backup(&save, &backups).unwrap(), None, "inchangée : pas de nouvelle copie");

        for i in 1..=KEEP + 2 {
            fs::write(&save, format!("v{i}")).unwrap();
            backup(&save, &backups).unwrap();
        }
        let list = list_backups(&backups);
        assert_eq!(list.len(), KEEP);
        assert_eq!(fs::read(&list[0].path).unwrap(), format!("v{}", KEEP + 2).as_bytes());

        // Restauration : l'actuelle est copiée d'abord, puis remplacée
        let oldest = list.last().unwrap().id.clone();
        let expected = fs::read(&list.last().unwrap().path).unwrap();
        fs::write(&save, b"courante").unwrap();
        restore(&save, &backups, &oldest).unwrap_or_else(|e| panic!("{e}"));
        let after = fs::read(&save).unwrap();
        let newest = fs::read(&list_backups(&backups)[0].path).unwrap();
        assert!(restore(&save, &backups, "..\\jeu.sav").is_err());
        fs::remove_dir_all(&d).unwrap();

        assert_eq!(after, expected);
        assert_eq!(newest, b"courante");
    }

    #[test]
    fn sauvegarde_en_dossier() {
        let d = temp("dossier");
        let save = d.join("00000001");
        let backups = d.join("copies");
        fs::create_dir_all(save.join("sous")).unwrap();
        fs::write(save.join("main"), b"v1").unwrap();
        fs::write(save.join("sous").join("extra"), b"x").unwrap();

        let first = backup(&save, &backups).unwrap().unwrap();
        assert!(first.is_dir());
        assert_eq!(backup(&save, &backups).unwrap(), None, "inchangée");
        let info = info(&save).unwrap();
        assert_eq!(info.size, 3);

        // Partie suivante, puis retour à la première copie
        fs::write(save.join("main"), b"v2").unwrap();
        fs::write(save.join("nouveau"), b"n").unwrap();
        let id = first.file_name().unwrap().to_string_lossy().into_owned();
        restore(&save, &backups, &id).unwrap();
        let main = fs::read(save.join("main")).unwrap();
        let gone = save.join("nouveau").exists();
        let count = list_backups(&backups).len();
        fs::remove_dir_all(&d).unwrap();

        assert_eq!(main, b"v1");
        assert!(!gone, "le dossier restauré remplace l'actuel");
        assert_eq!(count, 2, "l'état d'avant la restauration est copié");
    }
}
