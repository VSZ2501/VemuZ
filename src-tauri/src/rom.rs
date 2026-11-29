use crate::{archive, rom3ds, romsnes};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone)]
pub struct Game {
    pub path: String,
    /// Titre lu dans l'en-tête de la ROM (tronqué à 12 caractères) ou nom du fichier
    pub title: String,
    pub code: String,
    /// Titre complet issu de la base GameTDB
    #[serde(default)]
    pub db_title: Option<String>,
    /// Titre choisi par l'utilisateur, prioritaire
    #[serde(default)]
    pub custom_title: Option<String>,
    /// Dernier lancement, en secondes depuis l'epoch Unix
    #[serde(default)]
    pub last_played: Option<u64>,
    /// Temps de jeu cumulé, en secondes (durée pendant laquelle melonDS est ouvert)
    #[serde(default)]
    pub play_time: u64,
    #[serde(default)]
    pub favorite: bool,
    /// Franchise choisie par l'utilisateur ; sinon déduite du titre dans l'interface
    #[serde(default)]
    pub franchise: Option<String>,
    /// Console du jeu (identifiant de consoles.ts). Absent dans les listes d'avant la V1.2 : DS.
    #[serde(default = "default_console")]
    pub console: String,
    /// Jeu chiffré (3DS) : certains émulateurs ne peuvent pas l'ouvrir
    #[serde(default)]
    pub encrypted: bool,
    /// Identifiant 3DS sur 16 chiffres hexadécimaux (repère le dossier de sauvegarde)
    #[serde(default)]
    pub title_id: Option<String>,
    /// Nom exact dans la base No-Intro de libretro (Super Nintendo) : sert à retrouver la jaquette
    #[serde(default)]
    pub db_name: Option<String>,
}

fn default_console() -> String {
    "ds".into()
}

impl Game {
    /// Ajoute la durée d'une partie au temps de jeu.
    pub fn add_play_time(&mut self, secs: u64) {
        self.play_time = self.play_time.saturating_add(secs);
    }

    pub fn display_title(&self) -> &str {
        self.custom_title.as_deref().or(self.db_title.as_deref()).unwrap_or(&self.title)
    }
}

/// Lit le titre et le code du jeu dans l'en-tête NDS (octets 0x00-0x0B et 0x0C-0x0F),
/// depuis un fichier .nds ou la première ROM d'une archive .zip ou .7z.
/// Retourne None si le fichier est illisible ou si l'archive ne contient aucune ROM.
/// Le nom du fichier sert de secours pour le titre.
pub fn read_game(path: &Path) -> Option<Game> {
    if rom3ds::is_3ds(path) {
        return read_3ds(path);
    }
    // Super Nintendo : fichier .sfc ou .smc, ou archive .zip qui en contient un (sinon : jeu DS)
    if romsnes::is_snes(path) || archive::is_archive(path) {
        let info = romsnes::read(path);
        if info.is_some() || romsnes::is_snes(path) {
            return read_snes(path, info);
        }
    }
    let header = if archive::is_archive(path) {
        if archive::nds_count(path) == 0 {
            return None;
        }
        archive::first_header(path)?
    } else {
        let mut header = [0u8; 16];
        File::open(path).ok()?.read_exact(&mut header).ok()?;
        header
    };

    let title = ascii_clean(&header[0..12]);
    let code = ascii_clean(&header[12..16]);
    let code = if code.len() == 4 && code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        code
    } else {
        String::new()
    };

    let title = if title.is_empty() {
        path.file_stem()?.to_string_lossy().into_owned()
    } else {
        title
    };

    Some(Game {
        path: path.to_string_lossy().into_owned(),
        title,
        code,
        db_title: None,
        custom_title: None,
        last_played: None,
        play_time: 0,
        favorite: false,
        franchise: None,
        console: "ds".into(),
        encrypted: false,
        title_id: None,
        db_name: None,
    })
}

/// Jeu 3DS : le titre de l'icône du jeu sert de titre complet (prioritaire sur GameTDB, souvent en français),
/// le nom du fichier de titre de secours.
fn read_3ds(path: &Path) -> Option<Game> {
    let info = rom3ds::read(path)?;
    Some(Game {
        path: path.to_string_lossy().into_owned(),
        title: path.file_stem()?.to_string_lossy().into_owned(),
        code: info.code,
        db_title: info.title,
        custom_title: None,
        last_played: None,
        play_time: 0,
        favorite: false,
        franchise: None,
        console: "3ds".into(),
        encrypted: info.encrypted,
        title_id: info.title_id,
        db_name: None,
    })
}

/// Jeu Super Nintendo : identifié par son CRC32 (le titre complet et la jaquette viennent de la base No-Intro),
/// titre interne ou nom du fichier en attendant.
fn read_snes(path: &Path, info: Option<romsnes::Info>) -> Option<Game> {
    let info = info?;
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    Some(Game {
        path: path.to_string_lossy().into_owned(),
        title: info.title.unwrap_or(stem),
        code: info.crc,
        db_title: None,
        custom_title: None,
        last_played: None,
        play_time: 0,
        favorite: false,
        franchise: None,
        console: "snes".into(),
        encrypted: false,
        title_id: None,
        db_name: None,
    })
}

/// Garde les caractères ASCII imprimables jusqu'au premier octet nul.
fn ascii_clean(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s: String = bytes[..end]
        .iter()
        .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '\u{FFFD}' })
        .collect();
    if s.contains('\u{FFFD}') { String::new() } else { s.trim().to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancien_json_et_temps_de_jeu() {
        let old = r#"{"path":"C:\\a.nds","title":"MARIO","code":"AMCE","last_played":12}"#;
        let mut g: Game = serde_json::from_str(old).unwrap();
        assert_eq!((g.play_time, g.favorite, g.last_played), (0, false, Some(12)));
        assert_eq!(g.franchise, None);
        assert_eq!(g.console, "ds", "ancienne liste : jeux DS");
        g.add_play_time(90);
        g.add_play_time(30);
        assert_eq!(g.play_time, 120);
        g.play_time = u64::MAX - 1;
        g.add_play_time(10);
        assert_eq!(g.play_time, u64::MAX);
    }
}

pub fn is_nds(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("nds"))
}

/// Fichier que VemuZ sait ajouter : ROM .nds, archive .zip / .7z (DS), jeu 3DS.
pub fn is_supported(path: &Path) -> bool {
    is_nds(path) || archive::is_archive(path) || rom3ds::is_3ds(path) || romsnes::is_snes(path)
}
