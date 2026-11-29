//! Connecteur Snes9x (Super Nintendo), version Windows.
//! snes9x.conf est à côté de l'exécutable ; Snes9x le réécrit en se fermant (d'où le refus d'écrire pendant un jeu).
//! Touches écrites par leur nom : touche du clavier (« V », « Space », table keyToString de wconfig.cpp,
//! qui donne le code de touche Windows) ou manette « (J0)Button 3 », « (J0)Up » (code 0x8000 | n° << 8 | code,
//! même codage que DeSmuME). Un seul emplacement par bouton, clavier ou manette.
//! Sauvegardes .srm et sauvegardes rapides .000 à .009 dans Dir:SRAM et Dir:Savestates (« .\Saves »).

use crate::emulator::{
    scan, usual_bases, Binding, Bindings, Emulator, Kind, LaunchOptions, Preset, SettingDef, Values,
};
use crate::ini::Ini;
use crate::saves::SaveLayout;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

pub struct Snes9x;

const JOY: i64 = 0x8000;
const CONTROLS: &str = "Controls\\Win";
const HOTKEYS_SECTION: &str = "Controls\\Win\\Hotkeys";
const DISPLAY: &str = "Display\\Win";

/// Boutons de la manette 1 : nom VemuZ et nom Snes9x
const BUTTONS: [&str; 12] = ["A", "B", "X", "Y", "L", "R", "Start", "Select", "Up", "Down", "Left", "Right"];

/// Raccourcis (clavier) : nom VemuZ et nom Snes9x (« Key:<nom> », modificateur « Mods:<nom> »)
const HOTKEYS: [(&str, &str); 5] = [
    ("HK_Pause", "Pause"),
    ("HK_FastForward", "FastForward"),
    ("HK_Reset", "ResetGame"),
    ("HK_SpeedUp", "SpeedUp"),
    ("HK_SpeedDown", "SpeedDown"),
];

// ---------- Noms des touches ----------

/// Nom Snes9x d'un code de touche Windows (table keyToString), None si Snes9x n'en a pas.
fn key_name(code: i64) -> Option<String> {
    let named = match code {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x10 => "Shift",
        0x11 => "Control",
        0x12 => "Alt",
        0x13 => "Pause",
        0x14 => "Capslock",
        0x20 => "Space",
        0x21 => "PgUp",
        0x22 => "PgDn",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Insert",
        0x2E => "Delete",
        0x6A => "Numpad *",
        0x6B => "Numpad +",
        0x6D => "Numpad -",
        0x6E => "Numpad .",
        0x6F => "Numpad /",
        0xA0 => "LShift",
        0xA1 => "RShift",
        0xA2 => "LCtrl",
        0xA3 => "RCtrl",
        0xA4 => "LAlt",
        0xA5 => "RAlt",
        0xBA => ";",
        0xBB => "+",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC => "Backslash",
        0xDD => "]",
        0xDE => "'",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.into());
    }
    match code {
        0x30..=0x39 | 0x41..=0x5A => Some((code as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Pad{}", code - 0x60)),
        0x70..=0x7B => Some(format!("F{}", code - 0x6F)),
        _ => None,
    }
}

/// Code d'un nom de touche du clavier (sans distinction de casse, comme Snes9x).
fn key_code(name: &str) -> Option<i64> {
    (1..256).find(|&c| key_name(c).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// Nom d'une commande de manette (partie après « (J0) »).
fn joy_name(code: i64) -> Option<String> {
    let names = [
        (0, "Left"),
        (1, "Right"),
        (2, "Up"),
        (3, "Down"),
        (4, "POV Left"),
        (5, "POV Right"),
        (6, "POV Up"),
        (7, "POV Down"),
        (41, "Z Up"),
        (42, "Z Down"),
        (43, "R Up"),
        (44, "R Down"),
        (45, "U Up"),
        (46, "U Down"),
        (47, "V Up"),
        (48, "V Down"),
        (49, "POV Dn Left"),
        (50, "POV Dn Right"),
        (51, "POV Up Left"),
        (52, "POV Up Right"),
    ];
    if let Some((_, n)) = names.iter().find(|(c, _)| *c == code) {
        return Some(n.to_string());
    }
    (8..=40).contains(&code).then(|| format!("Button {}", code - 8))
}

/// Valeur d'une touche dans snes9x.conf vers code (0x8000 et plus : manette), None si non assignée.
fn parse_binding(value: &str) -> Option<i64> {
    let v = value.trim();
    if let Some(rest) = v.strip_prefix("(J") {
        let (num, name) = rest.split_once(')')?;
        let pad = i64::from_str_radix(num, 16).ok()?;
        let code = (0..=52).find(|&c| joy_name(c).is_some_and(|n| n.eq_ignore_ascii_case(name)))?;
        return Some(JOY | (pad << 8) | code);
    }
    key_code(v)
}

fn format_binding(code: i64) -> Option<String> {
    if code >= JOY {
        return Some(format!("(J{:x}){}", (code >> 8) & 0xF, joy_name(code & 0xFF)?));
    }
    key_name(code)
}

// ---------- Fichier ----------

/// Valeur sans le commentaire de fin de ligne (« V   # ... »).
fn val(ini: &Ini, section: &str, key: &str) -> Option<String> {
    ini.get(section, key).map(|v| v.split(" #").next().unwrap_or("").trim().to_string())
}

fn flag(ini: &Ini, section: &str, key: &str, default: bool) -> bool {
    val(ini, section, key).map_or(default, |v| matches!(v.to_ascii_uppercase().as_str(), "TRUE" | "ON" | "1"))
}

fn num(ini: &Ini, section: &str, key: &str, default: i64) -> i64 {
    val(ini, section, key).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn tf(v: bool) -> &'static str {
    if v { "TRUE" } else { "FALSE" }
}

fn config_path(dir: &Path) -> Result<PathBuf, String> {
    let p = dir.join("snes9x.conf");
    if p.is_file() {
        Ok(p)
    } else {
        Err("Configuration de Snes9x introuvable : ouvre Snes9x une fois, puis ferme-le pour qu'il la crée.".into())
    }
}

// ---------- Réglages ----------

#[derive(Serialize, Deserialize)]
struct Config {
    /// Largeur de référence du format : 256 pixels carrés (8:7), 299 télé (4:3)
    aspect: i64,
    /// Filtre d'image de Snes9x (FilterType)
    filter: i64,
    smooth: bool,
    integer_scaling: bool,
    /// 0 à 100
    volume: i64,
    /// Accélération du processeur de la console (0 à 3) : moins de ralentissements dans certains jeux
    overclock: i64,
    /// Plus de 34 sprites par ligne : moins de clignotements
    no_flicker: bool,
    vsync: bool,
    pause_on_blur: bool,
}

fn read(ini: &Ini) -> Config {
    Config {
        aspect: if num(ini, DISPLAY, "Stretch:AspectRatioBaseWidth", 256) >= 290 { 299 } else { 256 },
        filter: num(ini, DISPLAY, "FilterType", 0),
        smooth: flag(ini, DISPLAY, "Stretch:BilinearFilter", true),
        integer_scaling: flag(ini, DISPLAY, "Stretch:IntegerScaling", false),
        volume: num(ini, "Sound\\Win", "VolumeRegular", 100).clamp(0, 100),
        overclock: num(ini, "Hack", "CPUOverclockMode", 0).clamp(0, 3),
        no_flicker: num(ini, "Hack", "MaxSpriteTilesPerLine", 34) > 34,
        vsync: flag(ini, DISPLAY, "Vsync", false),
        pause_on_blur: flag(ini, "Settings\\Win", "PauseWhenInactive", true),
    }
}

fn write(ini: &mut Ini, c: &Config) {
    ini.set(DISPLAY, "Stretch:AspectRatioBaseWidth", if c.aspect >= 290 { "299" } else { "256" });
    ini.set(DISPLAY, "Stretch:MaintainAspectRatio", "TRUE");
    ini.set(DISPLAY, "FilterType", &c.filter.clamp(0, 32).to_string());
    ini.set(DISPLAY, "Stretch:BilinearFilter", tf(c.smooth));
    ini.set(DISPLAY, "Stretch:IntegerScaling", tf(c.integer_scaling));
    let volume = c.volume.clamp(0, 100).to_string();
    ini.set("Sound\\Win", "VolumeRegular", &volume);
    ini.set("Sound\\Win", "VolumeTurbo", &volume);
    ini.set("Hack", "CPUOverclockMode", &c.overclock.clamp(0, 3).to_string());
    ini.set("Hack", "MaxSpriteTilesPerLine", if c.no_flicker { "128" } else { "34" });
    ini.set(DISPLAY, "Vsync", tf(c.vsync));
    ini.set("Settings\\Win", "PauseWhenInactive", tf(c.pause_on_blur));
}

fn to_values(c: &Config) -> Values {
    match serde_json::to_value(c) {
        Ok(Value::Object(m)) => m,
        _ => Values::new(),
    }
}

fn values(v: Value) -> Values {
    match v {
        Value::Object(m) => m,
        _ => Values::new(),
    }
}

fn def(id: &'static str, group: &'static str, label: &'static str, help: Option<&'static str>, kind: Kind) -> SettingDef {
    SettingDef { id, label, help, group, advanced: false, kind }
}

fn adv(id: &'static str, label: &'static str, help: Option<&'static str>, kind: Kind) -> SettingDef {
    SettingDef { id, label, help, group: "Avancé", advanced: true, kind }
}

fn read_bindings(ini: &Ini, kind: Binding) -> Bindings {
    let mut out = Bindings::new();
    for b in BUTTONS {
        let v = val(ini, CONTROLS, &format!("Joypad1:{b}")).and_then(|v| parse_binding(&v)).unwrap_or(-1);
        let mine = match kind {
            Binding::Keyboard => v > 0 && v < JOY,
            Binding::Pad => v >= JOY,
        };
        out.insert(b.to_string(), if mine { v } else { -1 });
    }
    if let Binding::Keyboard = kind {
        for (name, key) in HOTKEYS {
            let v = val(ini, HOTKEYS_SECTION, &format!("Key:{key}")).and_then(|v| parse_binding(&v)).filter(|&c| c < JOY);
            out.insert(name.to_string(), v.unwrap_or(-1));
        }
    }
    out
}

/// Une commande assignée remplace celle de l'autre côté ; désassigner n'efface que si elle est de ce côté.
fn write_bindings(ini: &mut Ini, kind: Binding, keys: &Bindings) {
    for b in BUTTONS {
        let Some(&v) = keys.get(b) else { continue };
        let key = format!("Joypad1:{b}");
        let valid = match kind {
            Binding::Keyboard => v > 0 && v < JOY,
            Binding::Pad => v >= JOY && v <= 0xFFFF,
        };
        if valid {
            if let Some(s) = format_binding(v) {
                ini.set(CONTROLS, &key, &s);
            }
        } else if v < 0 {
            let cur = val(ini, CONTROLS, &key).and_then(|v| parse_binding(&v)).unwrap_or(-1);
            let mine = match kind {
                Binding::Keyboard => cur > 0 && cur < JOY,
                Binding::Pad => cur >= JOY,
            };
            if mine {
                ini.set(CONTROLS, &key, "Unassigned");
            }
        }
    }
    if let Binding::Keyboard = kind {
        for (name, key) in HOTKEYS {
            let Some(&v) = keys.get(name) else { continue };
            let s = if v > 0 && v < JOY { format_binding(v) } else { None };
            ini.set(HOTKEYS_SECTION, &format!("Key:{key}"), s.as_deref().unwrap_or("Unassigned"));
            // Touche seule, sans Ctrl, Maj ni Alt
            ini.set(HOTKEYS_SECTION, &format!("Mods:{key}"), "none");
        }
    }
}

/// Dossier réglé dans [Settings\Win\Files], relatif au dossier de Snes9x.
fn files_dir(ini: Option<&Ini>, dir: &Path, key: &str) -> PathBuf {
    match ini.and_then(|i| val(i, "Settings\\Win\\Files", key)).filter(|v| !v.is_empty()) {
        Some(v) => dir.join(v),
        None => dir.join("Saves"),
    }
}

impl Emulator for Snes9x {
    fn id(&self) -> &'static str {
        "snes9x"
    }

    fn name(&self) -> &'static str {
        "Snes9x"
    }

    fn console(&self) -> &'static str {
        "snes"
    }

    /// snes9x-x64.exe en priorité, sinon snes9x.exe (version 32 bits).
    fn executable(&self, dir: &Path) -> Option<PathBuf> {
        ["snes9x-x64.exe", "snes9x.exe"].iter().map(|n| dir.join(n)).find(|p| p.is_file())
    }

    fn launch(&self, dir: &Path, rom: Option<&Path>, options: &LaunchOptions) -> Result<Child, String> {
        let exe = self.executable(dir).ok_or_else(|| format!("Snes9x introuvable dans {}", dir.display()))?;
        let mut cmd = Command::new(exe);
        cmd.current_dir(dir);
        if options.fullscreen {
            cmd.arg("-fullscreen");
        }
        if let Some(rom) = rom {
            cmd.arg(rom);
        }
        cmd.spawn().map_err(|e| format!("Lancement impossible : {e}"))
    }

    fn detect(&self) -> Vec<PathBuf> {
        scan(self, &usual_bases(), "snes9x")
    }

    fn download_url(&self) -> Option<&'static str> {
        Some("https://github.com/snes9xgit/snes9x/releases/latest")
    }

    fn settings_schema(&self) -> Vec<SettingDef> {
        use Kind::*;
        const IMAGE: &str = "Image";
        const AUDIO: &str = "Son";
        vec![
            def(
                "aspect",
                IMAGE,
                "Format de l'image",
                Some("Télé : l'image élargie comme sur les téléviseurs d'époque. Pixels carrés : l'image brute de la console."),
                Choice { options: vec![(json!(299), "Télé (4:3)"), (json!(256), "Pixels carrés")] },
            ),
            def(
                "filter",
                IMAGE,
                "Filtre d'image",
                Some("Donne à l'image l'aspect d'une vieille télé, ou lisse les pixels."),
                Choice {
                    options: vec![
                        (json!(0), "Aucun"),
                        (json!(6), "Télé d'époque (signal composite)"),
                        (json!(8), "Télé d'époque (signal RGB)"),
                        (json!(3), "Lignes de balayage"),
                        (json!(12), "Lissé (hq2x)"),
                        (json!(30), "Lissé net (4xBRZ)"),
                    ],
                },
            ),
            def("smooth", IMAGE, "Adoucir l'image", Some("Lisse l'agrandissement de l'image à la taille de l'écran."), Toggle),
            def("volume", AUDIO, "Volume", None, Range { min: 0, max: 100, step: 1, unit: "%" }),
            adv(
                "overclock",
                "Réduire les ralentissements",
                Some("Accélère le processeur de la console : certains jeux ralentissent moins, d'autres peuvent mal fonctionner."),
                Choice { options: vec![(json!(0), "Non"), (json!(1), "Un peu"), (json!(2), "Moyen"), (json!(3), "Au maximum")] },
            ),
            adv("no_flicker", "Moins de clignotements", Some("Affiche tous les sprites, même quand la console les ferait clignoter."), Toggle),
            adv("integer_scaling", "Agrandissement sans flou", Some("Multiples entiers de la taille d'origine."), Toggle),
            adv("vsync", "Synchronisation verticale", Some("Évite les déchirures de l'image."), Toggle),
            adv("pause_on_blur", "Mettre en pause quand la fenêtre perd le focus", None, Toggle),
        ]
    }

    fn presets(&self) -> Vec<Preset> {
        vec![
            Preset {
                id: "recommended",
                label: "Conseillé",
                help: "Format télé, image adoucie, sans filtre.",
                values: values(json!({ "aspect": 299, "filter": 0, "smooth": true, "integer_scaling": false })),
            },
            Preset {
                id: "crt",
                label: "Télé d'époque",
                help: "Le rendu d'une télé à tube, comme sur la console branchée au salon.",
                values: values(json!({ "aspect": 299, "filter": 6, "smooth": true, "integer_scaling": false })),
            },
            Preset {
                id: "pixels",
                label: "Pixels nets",
                help: "Les pixels bruts de la console, sans aucun lissage.",
                values: values(json!({ "aspect": 256, "filter": 0, "smooth": false, "integer_scaling": true })),
            },
        ]
    }

    fn read_settings(&self, dir: &Path) -> Result<Values, String> {
        Ok(to_values(&read(&Ini::load(&config_path(dir)?)?)))
    }

    fn write_settings(&self, dir: &Path, values: &Values) -> Result<Values, String> {
        let path = config_path(dir)?;
        let mut ini = Ini::load(&path)?;
        let mut merged = to_values(&read(&ini));
        merged.extend(values.clone());
        let c: Config = serde_json::from_value(Value::Object(merged)).map_err(|_| "Réglage invalide.".to_string())?;
        write(&mut ini, &c);
        ini.save(&path)?;
        self.read_settings(dir)
    }

    fn bindings_format(&self) -> Option<&'static str> {
        Some("snes9x")
    }

    fn read_bindings(&self, dir: &Path, kind: Binding) -> Result<Bindings, String> {
        Ok(read_bindings(&Ini::load(&config_path(dir)?)?, kind))
    }

    fn write_bindings(&self, dir: &Path, kind: Binding, keys: &Bindings) -> Result<Bindings, String> {
        let path = config_path(dir)?;
        let mut ini = Ini::load(&path)?;
        write_bindings(&mut ini, kind, keys);
        ini.save(&path)?;
        Ok(read_bindings(&ini, kind))
    }

    fn save_layout(&self, dir: &Path) -> SaveLayout {
        let ini = config_path(dir).ok().and_then(|p| Ini::load(&p).ok());
        SaveLayout::file(
            Some(files_dir(ini.as_ref(), dir, "Dir:SRAM")),
            Some(files_dir(ini.as_ref(), dir, "Dir:Savestates")),
            "srm",
            "00",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SAMPLE: &str = "[Hack]\r\nCPUOverclockMode       = 0      # CPU Overclock\r\nMaxSpriteTilesPerLine  = 34     # Max\r\n[Sound\\Win]\r\nVolumeRegular    = 100      # volume\r\nVolumeTurbo      = 100\r\n[Display\\Win]\r\n                FilterType           = 0      # output filter\r\n        Stretch:BilinearFilter       = TRUE   # allows\r\n        Stretch:AspectRatioBaseWidth = 256    # base\r\n[Settings\\Win]\r\nPauseWhenInactive          = TRUE   # true\r\n[Settings\\Win\\Files]\r\nDir:Savestates   = .\\Saves        # dir\r\nDir:SRAM         = .\\Saves        # dir\r\n[Controls\\Win]\r\n     Joypad1:Up                   = Up\r\n     Joypad1:A                    = V\r\n     Joypad1:B                    = (J0)Button 1\r\n     Joypad1:Start                = Space\r\n     Joypad1:Select               = Enter\r\n[Controls\\Win\\Hotkeys]\r\n    Key:FastForward       = Tab\r\n   Mods:FastForward       = none\r\n    Key:ResetGame         = R\r\n   Mods:ResetGame         = Ctrl Alt\r\n";

    fn setup(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vemuz_snes9x_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("snes9x.conf"), SAMPLE).unwrap();
        d
    }

    #[test]
    fn noms_des_touches() {
        assert_eq!(key_code("V"), Some(0x56));
        assert_eq!(key_code("space"), Some(0x20), "sans distinction de casse");
        assert_eq!(key_code("Backslash"), Some(0xDC));
        assert_eq!(key_code("Pad3"), Some(0x63));
        assert_eq!(key_code("F11"), Some(0x7A));
        assert_eq!(key_code("Unassigned"), None);
        assert_eq!(parse_binding("(J0)Button 3"), Some(JOY | 11));
        assert_eq!(parse_binding("(J1)POV Up"), Some(JOY | 0x100 | 6));
        assert_eq!(format_binding(JOY | 0x100 | 6).as_deref(), Some("(J1)POV Up"));
        assert_eq!(format_binding(0x0D).as_deref(), Some("Enter"));
    }

    #[test]
    fn reglages_lus_et_ecrits() {
        let d = setup("reglages");
        let v = Snes9x.read_settings(&d).unwrap();
        assert_eq!((v["aspect"].clone(), v["smooth"].clone(), v["volume"].clone()), (json!(256), json!(true), json!(100)));
        let mut change = Values::new();
        change.insert("aspect".into(), json!(299));
        change.insert("filter".into(), json!(6));
        change.insert("no_flicker".into(), json!(true));
        change.insert("volume".into(), json!(70));
        let back = Snes9x.write_settings(&d, &change).unwrap();
        let ini = Ini::load(&d.join("snes9x.conf")).unwrap();
        fs::remove_dir_all(&d).unwrap();
        assert_eq!((back["aspect"].clone(), back["filter"].clone(), back["no_flicker"].clone()), (json!(299), json!(6), json!(true)));
        assert_eq!(val(&ini, "Sound\\Win", "VolumeTurbo").as_deref(), Some("70"));
        assert_eq!(val(&ini, "Hack", "MaxSpriteTilesPerLine").as_deref(), Some("128"));
    }

    #[test]
    fn un_seul_emplacement_par_bouton() {
        let d = setup("touches");
        let kb = Snes9x.read_bindings(&d, Binding::Keyboard).unwrap();
        let pad = Snes9x.read_bindings(&d, Binding::Pad).unwrap();
        assert_eq!((kb["A"], kb["B"], kb["Up"], kb["HK_FastForward"], kb["HK_Reset"]), (0x56, -1, 0x26, 0x09, 0x52));
        assert_eq!((pad["A"], pad["B"]), (-1, JOY | 9));

        let mut p = pad.clone();
        p.insert("A".into(), JOY | 8);
        Snes9x.write_bindings(&d, Binding::Pad, &p).unwrap();
        let mut k = Snes9x.read_bindings(&d, Binding::Keyboard).unwrap();
        k.insert("B".into(), -1);
        k.insert("HK_Reset".into(), 0x74);
        let k2 = Snes9x.write_bindings(&d, Binding::Keyboard, &k).unwrap();
        let ini = Ini::load(&d.join("snes9x.conf")).unwrap();
        fs::remove_dir_all(&d).unwrap();

        assert_eq!(k2["A"], -1, "A est passé à la manette");
        assert_eq!(val(&ini, CONTROLS, "Joypad1:A").as_deref(), Some("(J0)Button 0"));
        assert_eq!(val(&ini, CONTROLS, "Joypad1:B").as_deref(), Some("(J0)Button 1"), "la manette de B est gardée");
        assert_eq!(val(&ini, HOTKEYS_SECTION, "Key:ResetGame").as_deref(), Some("F5"));
        assert_eq!(val(&ini, HOTKEYS_SECTION, "Mods:ResetGame").as_deref(), Some("none"));
    }

    #[test]
    fn sauvegardes_dans_saves() {
        let d = setup("saves");
        let l = Snes9x.save_layout(&d);
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(l.save_dir, Some(d.join(".\\Saves")));
        assert_eq!((l.save_ext, l.state_ext), ("srm", "00"));
    }

    #[test]
    fn prereglages_valides() {
        let ini = Ini::load_str(SAMPLE);
        for p in Snes9x.presets() {
            let mut merged = to_values(&read(&ini));
            merged.extend(p.values.clone());
            assert!(serde_json::from_value::<Config>(Value::Object(merged)).is_ok(), "{} invalide", p.id);
        }
    }
}
