//! Lecture des jeux Super Nintendo : empreinte CRC32 (qui identifie le jeu dans la base No-Intro de libretro)
//! et titre interne de secours. Formats : .sfc et .smc (avec ou sans en-tête de copieur de 512 octets),
//! et archive .zip dont le CRC32 est lu dans le répertoire central, sans rien décompresser.

use std::fs;
use std::path::Path;

pub const EXTENSIONS: [&str; 2] = ["sfc", "smc"];

pub struct Info {
    /// CRC32 en 8 chiffres hexadécimaux majuscules
    pub crc: String,
    /// Titre lu dans l'en-tête de la cartouche
    pub title: Option<String>,
}

pub fn is_snes(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn is_snes_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    EXTENSIONS.iter().any(|x| n.ends_with(&format!(".{x}")))
}

/// CRC32 (polynôme IEEE, celui des fichiers .zip et des bases No-Intro).
pub fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    !data.iter().fold(!0u32, |c, &b| table[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8))
}

/// Titre interne (21 octets) à l'emplacement dont la somme de contrôle est cohérente :
/// LoROM en 0x7FC0, HiROM en 0xFFC0, ExHiROM en 0x40FFC0.
fn internal_title(rom: &[u8]) -> Option<String> {
    for base in [0x7FC0usize, 0xFFC0, 0x40_FFC0] {
        let Some(h) = rom.get(base..base + 0x20) else { continue };
        let complement = u16::from_le_bytes([h[0x1C], h[0x1D]]);
        let checksum = u16::from_le_bytes([h[0x1E], h[0x1F]]);
        if complement ^ checksum != 0xFFFF {
            continue;
        }
        let t = &h[..21];
        if t.iter().all(|&b| (0x20..0x7F).contains(&b)) {
            let s = String::from_utf8_lossy(t).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// Retire l'en-tête de copieur (512 octets) que certains fichiers .smc ajoutent devant la cartouche.
fn without_copier_header(data: &[u8]) -> &[u8] {
    if data.len() % 1024 == 512 { &data[512..] } else { data }
}

fn read_file(path: &Path) -> Option<Info> {
    let data = fs::read(path).ok()?;
    let rom = without_copier_header(&data);
    if rom.len() < 0x8000 {
        return None;
    }
    Some(Info { crc: format!("{:08X}", crc32(rom)), title: internal_title(rom) })
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// Première cartouche d'une archive .zip : son CRC32, lu dans le répertoire central.
/// None si l'archive ne contient pas de jeu Super Nintendo.
fn read_zip(path: &Path) -> Option<Info> {
    let data = fs::read(path).ok()?;
    // Fin du répertoire central : signature PK\x05\x06, cherchée depuis la fin (commentaire éventuel)
    let eocd = (0..data.len().saturating_sub(21)).rev().take(65_557).find(|&i| data[i..].starts_with(b"PK\x05\x06"))?;
    let count = u16_at(&data, eocd + 10)?;
    let mut at = u32_at(&data, eocd + 16)? as usize;
    for _ in 0..count {
        if !data.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let crc = u32_at(&data, at + 16)?;
        let size = u32_at(&data, at + 24)?;
        let (name_len, extra_len, comment_len) = (u16_at(&data, at + 28)?, u16_at(&data, at + 30)?, u16_at(&data, at + 32)?);
        let name = String::from_utf8_lossy(data.get(at + 46..at + 46 + name_len)?).into_owned();
        // Avec un en-tête de copieur, le CRC de l'archive ne correspond pas à la base : jeu reconnu par son nom seulement
        if is_snes_name(&name) {
            let crc = if size % 1024 == 512 { String::new() } else { format!("{crc:08X}") };
            return Some(Info { crc, title: None });
        }
        at += 46 + name_len + extra_len + comment_len;
    }
    None
}

/// Lit un jeu Super Nintendo (.sfc, .smc ou .zip qui en contient un). None si ce n'en est pas un.
pub fn read(path: &Path) -> Option<Info> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) { read_zip(path) } else { read_file(path) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str, data: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("vemuz_snes_{}_{name}", std::process::id()));
        fs::write(&p, data).unwrap();
        p
    }

    /// Cartouche LoROM minimale de 64 Ko avec un en-tête valide
    fn lorom(title: &str) -> Vec<u8> {
        let mut rom = vec![0u8; 0x10000];
        let h = 0x7FC0;
        rom[h..h + 21].copy_from_slice(format!("{title:<21}").as_bytes());
        rom[h + 0x1C..h + 0x1E].copy_from_slice(&0x1234u16.to_le_bytes());
        rom[h + 0x1E..h + 0x20].copy_from_slice(&(0x1234u16 ^ 0xFFFF).to_le_bytes());
        rom
    }

    #[test]
    fn crc32_connu() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn lit_titre_et_crc_avec_ou_sans_en_tete() {
        let rom = lorom("SUPER MARIOWORLD");
        let p = temp("a.sfc", &rom);
        let mut with_header = vec![0u8; 512];
        with_header.extend_from_slice(&rom);
        let q = temp("b.smc", &with_header);
        let (a, b) = (read(&p).unwrap(), read(&q).unwrap());
        fs::remove_file(&p).unwrap();
        fs::remove_file(&q).unwrap();
        assert_eq!(a.title.as_deref(), Some("SUPER MARIOWORLD"));
        assert_eq!(a.crc, format!("{:08X}", crc32(&rom)));
        assert_eq!(b.crc, a.crc, "l'en-tête de copieur est ignoré");
    }

    #[test]
    fn lit_le_crc_d_une_archive_zip() {
        // Archive stockée sans compression, créée à la main : en-tête local, données, répertoire central, fin
        let rom = lorom("ZIPPED GAME");
        let crc = crc32(&rom);
        let name = b"Jeu (Europe).sfc";
        let mut z = Vec::new();
        z.extend_from_slice(b"PK\x03\x04");
        z.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&(rom.len() as u32).to_le_bytes());
        z.extend_from_slice(&(rom.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        z.extend_from_slice(name);
        z.extend_from_slice(&rom);
        let cd = z.len();
        z.extend_from_slice(b"PK\x01\x02");
        z.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&(rom.len() as u32).to_le_bytes());
        z.extend_from_slice(&(rom.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0; 12]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name);
        let cd_size = z.len() - cd;
        z.extend_from_slice(b"PK\x05\x06");
        z.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&(cd_size as u32).to_le_bytes());
        z.extend_from_slice(&(cd as u32).to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        let p = temp("c.zip", &z);
        let info = read(&p);
        let other = temp("d.zip", b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        let none = read(&other);
        fs::remove_file(&p).unwrap();
        fs::remove_file(&other).unwrap();
        assert_eq!(info.map(|i| i.crc), Some(format!("{crc:08X}")));
        assert!(none.is_none(), "archive vide : pas un jeu Super Nintendo");
    }
}
