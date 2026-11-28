//! Lecture des jeux 3DS : code du jeu, titre et chiffrement, sans rien déchiffrer.
//! Formats : .3ds et .cci (NCSD, partition 0 = NCCH), .cxi (NCCH seul), .cia (NCCH dans le premier contenu).
//! NCCH : « NCCH » en 0x100, code produit en 0x150 (« CTR-P-AREP »), drapeaux en 0x188 (0x18F & 4 : non chiffré),
//! ExeFS en 0x1A0 (en unités de 0x200 octets). Le titre vient de l'icône SMDH de l'ExeFS, lisible seulement
//! si le jeu n'est pas chiffré.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MEDIA: u64 = 0x200;

pub const EXTENSIONS: [&str; 4] = ["3ds", "cci", "cxi", "cia"];

pub struct Info {
    pub code: String,
    /// Titre lu dans l'icône du jeu (français, sinon anglais)
    pub title: Option<String>,
    pub encrypted: bool,
    /// Identifiant du jeu (« program ID » du NCCH, en 0x118), 16 chiffres hexadécimaux
    pub title_id: Option<String>,
}

pub fn is_3ds(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn read_at(f: &mut File, pos: u64, buf: &mut [u8]) -> Option<()> {
    f.seek(SeekFrom::Start(pos)).ok()?;
    f.read_exact(buf).ok()
}

fn u32_at(b: &[u8], i: usize) -> u64 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as u64
}

fn align64(n: u64) -> u64 {
    n.div_ceil(64) * 64
}

/// Position du NCCH principal dans le fichier, selon le format.
fn ncch_offset(f: &mut File, path: &Path) -> Option<u64> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext == "cia" {
        let mut h = [0u8; 0x20];
        read_at(f, 0, &mut h)?;
        let (header, certs, ticket, tmd) = (u32_at(&h, 0), u32_at(&h, 0x08), u32_at(&h, 0x0C), u32_at(&h, 0x10));
        return Some(align64(header) + align64(certs) + align64(ticket) + align64(tmd));
    }
    let mut h = [0u8; 0x128];
    read_at(f, 0, &mut h)?;
    match &h[0x100..0x104] {
        b"NCSD" => Some(u32_at(&h, 0x120) * MEDIA),
        b"NCCH" => Some(0),
        _ => None,
    }
}

/// Code à 4 caractères tiré du code produit (« CTR-P-AREP » donne « AREP »).
fn product_code(raw: &[u8]) -> String {
    let s: String = raw.iter().take_while(|&&b| b != 0).map(|&b| b as char).collect();
    let code = s.rsplit('-').next().unwrap_or("").trim();
    if code.len() == 4 && code.bytes().all(|b| b.is_ascii_alphanumeric()) { code.to_string() } else { String::new() }
}

/// Chaîne UTF-16 terminée par un zéro.
fn utf16(raw: &[u8]) -> String {
    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    String::from_utf16_lossy(&units).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Titre court de l'icône SMDH : français (2), sinon anglais (1), sinon le premier non vide.
fn smdh_title(f: &mut File, exefs: u64) -> Option<String> {
    let mut header = [0u8; 0xA0];
    read_at(f, exefs, &mut header)?;
    let icon = header.chunks_exact(0x10).find(|e| &e[..5] == b"icon\0")?;
    let smdh = exefs + 0x200 + u32_at(icon, 8);
    let mut data = vec![0u8; 0x8 + 16 * 0x200];
    read_at(f, smdh, &mut data)?;
    if &data[..4] != b"SMDH" {
        return None;
    }
    let title = |lang: usize| utf16(&data[0x8 + lang * 0x200..0x8 + lang * 0x200 + 0x80]);
    [2, 1].into_iter().chain(0..16).map(title).find(|t| !t.is_empty())
}

/// Lit un jeu 3DS. None si le fichier n'est pas un jeu 3DS reconnu.
pub fn read(path: &Path) -> Option<Info> {
    let mut f = File::open(path).ok()?;
    let base = ncch_offset(&mut f, path)?;
    let mut h = [0u8; 0x200];
    // Un .cia dont le contenu est chiffré n'a pas d'en-tête NCCH lisible
    if read_at(&mut f, base, &mut h).is_none() || &h[0x100..0x104] != b"NCCH" {
        return (path.extension()?.eq_ignore_ascii_case("cia")).then(|| Info { code: String::new(), title: None, encrypted: true, title_id: None });
    }
    let code = product_code(&h[0x150..0x160]);
    let id = u64::from_le_bytes(h[0x118..0x120].try_into().ok()?);
    let title_id = (id != 0).then(|| format!("{id:016X}"));
    let encrypted = h[0x18F] & 0x4 == 0;
    let title = if encrypted { None } else { smdh_title(&mut f, base + u32_at(&h, 0x1A0) * MEDIA) };
    Some(Info { code, title, encrypted, title_id })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// NCCH minimal : code produit, drapeau de chiffrement, ExeFS avec une icône SMDH.
    fn ncch(code: &str, decrypted: bool, fr: &str, en: &str) -> Vec<u8> {
        let mut n = vec![0u8; 0x600 + 0x8 + 16 * 0x200];
        n[0x100..0x104].copy_from_slice(b"NCCH");
        n[0x150..0x150 + code.len()].copy_from_slice(code.as_bytes());
        n[0x118..0x120].copy_from_slice(&0x0004_0000_0017_5E00u64.to_le_bytes());
        if decrypted {
            n[0x18F] = 0x4;
        }
        n[0x1A0..0x1A4].copy_from_slice(&1u32.to_le_bytes()); // ExeFS à 0x200
        n[0x200..0x205].copy_from_slice(b"icon\0");
        n[0x208..0x20C].copy_from_slice(&0x200u32.to_le_bytes()); // icône à 0x200 + 0x200 + 0x200
        let smdh = 0x600;
        n[smdh..smdh + 4].copy_from_slice(b"SMDH");
        let mut put = |lang: usize, s: &str| {
            let at = smdh + 0x8 + lang * 0x200;
            for (i, u) in s.encode_utf16().enumerate() {
                n[at + i * 2..at + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
            }
        };
        put(1, en);
        put(2, fr);
        n
    }

    fn write(name: &str, data: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("vemuz_{}_{name}", std::process::id()));
        fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn lit_un_3ds_dechiffre() {
        // NCSD : partition 0 à 0x4000 (unités de 0x200 : 0x20)
        let mut rom = vec![0u8; 0x4000];
        rom[0x100..0x104].copy_from_slice(b"NCSD");
        rom[0x120..0x124].copy_from_slice(&0x20u32.to_le_bytes());
        rom.extend(ncch("CTR-P-AREP", true, "Pokémon  Lune", "Pokemon Moon"));
        let p = write("jeu.3ds", &rom);
        let info = read(&p).unwrap();
        fs::remove_file(&p).unwrap();
        assert_eq!((info.code.as_str(), info.title.as_deref(), info.encrypted), ("AREP", Some("Pokémon Lune"), false));
        assert_eq!(info.title_id.as_deref(), Some("0004000000175E00"));
    }

    #[test]
    fn signale_un_jeu_chiffre() {
        let p = write("jeu.cxi", &ncch("CTR-P-AQEE", false, "", ""));
        let info = read(&p).unwrap();
        fs::remove_file(&p).unwrap();
        assert_eq!((info.code.as_str(), info.title, info.encrypted), ("AQEE", None, true));
    }

    #[test]
    fn lit_un_cia() {
        // En-tête 0x2020, certificats 0xA00, ticket 0x350, TMD 0xB34 : contenu à 0x2040 + 0xA00 + 0x380 + 0xB40
        let mut h = vec![0u8; 0x2040 + 0xA00 + 0x380 + 0xB40];
        h[0..4].copy_from_slice(&0x2020u32.to_le_bytes());
        h[8..12].copy_from_slice(&0xA00u32.to_le_bytes());
        h[0xC..0x10].copy_from_slice(&0x350u32.to_le_bytes());
        h[0x10..0x14].copy_from_slice(&0xB34u32.to_le_bytes());
        let mut ok = h.clone();
        ok.extend(ncch("CTR-P-BXYZ", true, "", "Jeu anglais"));
        let p = write("ok.cia", &ok);
        let info = read(&p).unwrap();
        // Contenu chiffré : pas d'en-tête NCCH lisible
        let mut enc = h;
        enc.extend(vec![0x5Au8; 0x400]);
        let q = write("chiffre.cia", &enc);
        let enc_info = read(&q).unwrap();
        fs::remove_file(&p).unwrap();
        fs::remove_file(&q).unwrap();
        assert_eq!((info.code.as_str(), info.title.as_deref()), ("BXYZ", Some("Jeu anglais")));
        assert!(enc_info.encrypted && enc_info.code.is_empty());
    }

    #[test]
    fn refuse_un_autre_fichier() {
        let p = write("faux.3ds", &[0u8; 0x400]);
        let r = read(&p);
        fs::remove_file(&p).unwrap();
        assert!(r.is_none());
    }
}
