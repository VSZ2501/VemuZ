//! Connecteur Azahar (Nintendo 3DS), version Windows.
//! Configuration Qt : `user\config\qt-config.ini` à côté de l'exécutable (mode portable), sinon
//! `%APPDATA%\Azahar\config\qt-config.ini`. Chaque clé a une jumelle `clé\default` : elle doit passer à
//! false pour qu'Azahar lise la valeur écrite. Les commandes sont des « paquets » `clé:valeur,clé:valeur`
//! (échappements $0 pour « : », $1 pour « , », $2 pour « $ »). Un seul emplacement par bouton :
//! touche du clavier (code Qt) ou manette (SDL, API « controller », sans identifiant : toute manette).

use crate::emulator::{
    scan, usual_bases, Binding, Bindings, Emulator, Kind, LaunchOptions, Preset, SettingDef, Values,
};
use crate::ini::Ini;
use crate::saves::SaveLayout;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

pub struct Azahar;

/// Codes VemuZ des commandes de manette : bouton n, axe (n << 4 | 1 si négatif), stick (0 gauche, 1 droit),
/// ou commande réglée dans Azahar que VemuZ ne sait pas décrire (gardée telle quelle).
pub const PAD: i64 = 0x4000_0000;
const PAD_AXIS: i64 = PAD | 0x1_0000;
const PAD_STICK: i64 = PAD | 0x2_0000;
const PAD_OTHER: i64 = PAD | 0x3_0000;
/// Modificateur Qt du pavé numérique, absent des codes du moteur clavier d'Azahar
const KEYPAD: i64 = 0x2000_0000;

/// Boutons : nom VemuZ et clé du profil de commandes
const BUTTONS: [(&str, &str); 15] = [
    ("A", "button_a"),
    ("B", "button_b"),
    ("X", "button_x"),
    ("Y", "button_y"),
    ("L", "button_l"),
    ("R", "button_r"),
    ("ZL", "button_zl"),
    ("ZR", "button_zr"),
    ("Start", "button_start"),
    ("Select", "button_select"),
    ("Home", "button_home"),
    ("Up", "button_up"),
    ("Down", "button_down"),
    ("Left", "button_left"),
    ("Right", "button_right"),
];

/// Pad circulaire au clavier : nom VemuZ et direction du paquet « analog_from_button »
const CIRCLE_KEYS: [(&str, &str); 4] = [("Circle_Up", "up"), ("Circle_Down", "down"), ("Circle_Left", "left"), ("Circle_Right", "right")];

/// Sticks à la manette : nom VemuZ et clé du profil
const STICKS: [(&str, &str); 2] = [("CirclePad", "circle_pad"), ("CStick", "c_stick")];

/// Raccourcis (clavier) : nom VemuZ et nom Qt du raccourci, déjà encodé comme dans le fichier
const HOTKEYS: [(&str, &str); 8] = [
    ("HK_FullscreenToggle", "Fullscreen"),
    ("HK_Pause", "Continue\\Pause%20Emulation"),
    ("HK_Reset", "Restart%20Emulation"),
    ("HK_SwapScreens", "Swap%20Screens"),
    ("HK_FastForward", "Turbo%20Mode%20%28Hold%29"),
    ("HK_SpeedUp", "Increase%20Speed%20Limit"),
    ("HK_SpeedDown", "Decrease%20Speed%20Limit"),
    ("HK_LayoutToggle", "Toggle%20Screen%20Layout"),
];

// ---------- Fichier Qt ----------

/// Valeur Qt : guillemets retirés, « \\ » ramené à « \ », octets UTF-8 recomposés.
fn qget(ini: &Ini, section: &str, key: &str) -> Option<String> {
    let v = ini.get(section, key)?;
    let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v);
    let v = v.replace("\\\\", "\\").replace("\\\"", "\"");
    // Ini lit chaque octet comme un caractère : on reconstitue l'UTF-8 écrit par Qt
    let bytes: Vec<u8> = v.chars().map(|c| c as u32 as u8).collect();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Écrit une valeur et marque qu'elle n'est plus la valeur par défaut.
fn qset(ini: &mut Ini, section: &str, key: &str, value: &str) {
    let v = if value.contains([',', '"', ';', '=']) { format!("\"{}\"", value.replace('"', "\\\"")) } else { value.to_string() };
    ini.set(section, key, &v);
    ini.set(section, &format!("{key}\\default"), "false");
}

fn qbool(ini: &Ini, section: &str, key: &str, default: bool) -> bool {
    qget(ini, section, key).map_or(default, |v| v == "true")
}

fn qnum(ini: &Ini, section: &str, key: &str, default: f64) -> f64 {
    qget(ini, section, key).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

fn b(v: bool) -> &'static str {
    if v { "true" } else { "false" }
}

// ---------- Paquets de paramètres ----------

fn unescape(s: &str) -> String {
    s.replace("$0", ":").replace("$1", ",").replace("$2", "$")
}

fn escape(s: &str) -> String {
    s.replace('$', "$2").replace(',', "$1").replace(':', "$0")
}

fn parse(s: &str) -> BTreeMap<String, String> {
    s.split(',')
        .filter_map(|p| p.split_once(':'))
        .map(|(k, v)| (unescape(k), unescape(v)))
        .collect()
}

fn pack(p: &BTreeMap<String, String>) -> String {
    p.iter().map(|(k, v)| format!("{}:{}", escape(k), escape(v))).collect::<Vec<_>>().join(",")
}

fn package(pairs: &[(&str, String)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

fn keyboard(code: i64) -> BTreeMap<String, String> {
    package(&[("engine", "keyboard".into()), ("code", (code & !KEYPAD).to_string())])
}

/// Paquet « analog_from_button » par défaut : flèches et D pour ralentir, comme Azahar.
fn default_circle() -> BTreeMap<String, String> {
    let mut p = package(&[("engine", "analog_from_button".into()), ("modifier_scale", "0.500000".into())]);
    for (dir, code) in [("up", 0x0100_0013), ("down", 0x0100_0015), ("left", 0x0100_0012), ("right", 0x0100_0014), ("modifier", 68)] {
        p.insert(dir.into(), pack(&keyboard(code)));
    }
    p
}

/// Code VemuZ d'une commande de manette SDL.
fn pad_code(p: &BTreeMap<String, String>) -> i64 {
    let controller = p.get("api").is_some_and(|a| a == "controller");
    let num = |k: &str| p.get(k).and_then(|v| v.parse::<i64>().ok());
    match (controller, num("button"), num("axis")) {
        (true, Some(n), None) if (0..64).contains(&n) => PAD | n,
        (true, None, Some(a)) if (0..16).contains(&a) => {
            PAD_AXIS | (a << 4) | i64::from(p.get("direction").is_some_and(|d| d == "-"))
        }
        _ => PAD_OTHER,
    }
}

/// Paquet SDL d'un code VemuZ de bouton ou d'axe (None si le code n'en est pas un).
fn pad_package(code: i64) -> Option<BTreeMap<String, String>> {
    let base = [("engine", "sdl".to_string()), ("api", "controller".to_string())];
    match code & !0xFFFF {
        PAD => Some(package(&[base[0].clone(), base[1].clone(), ("button", (code & 0xFFFF).to_string())])),
        PAD_AXIS => {
            let neg = code & 1 == 1;
            Some(package(&[
                base[0].clone(),
                base[1].clone(),
                ("axis", ((code >> 4) & 0xFFF).to_string()),
                ("direction", if neg { "-" } else { "+" }.into()),
                ("threshold", if neg { "-0.5" } else { "0.5" }.into()),
            ]))
        }
        _ => None,
    }
}

/// Stick SDL (0 gauche : axes 0 et 1, 1 droit : axes 2 et 3). Un axe capturé désigne son stick.
fn stick_package(code: i64) -> Option<BTreeMap<String, String>> {
    let stick = match code & !0xFFFF {
        PAD_STICK => code & 1,
        PAD_AXIS => ((code >> 4) & 0xFFF) / 2,
        _ => return None,
    };
    (stick <= 1).then(|| {
        package(&[
            ("engine", "sdl".into()),
            ("api", "controller".into()),
            ("axis_x", (stick * 2).to_string()),
            ("axis_y", (stick * 2 + 1).to_string()),
            ("deadzone", "0.100000".into()),
        ])
    })
}

// ---------- Raccourcis : séquences Qt ----------

const SHIFT: i64 = 0x0200_0000;
const CTRL: i64 = 0x0400_0000;
const ALT: i64 = 0x0800_0000;

const NAMED: [(&str, i64); 22] = [
    ("Esc", 0x0100_0000),
    ("Tab", 0x0100_0001),
    ("Backspace", 0x0100_0003),
    ("Return", 0x0100_0004),
    ("Enter", 0x0100_0005),
    ("Ins", 0x0100_0006),
    ("Del", 0x0100_0007),
    ("Pause", 0x0100_0008),
    ("Home", 0x0100_0010),
    ("End", 0x0100_0011),
    ("Left", 0x0100_0012),
    ("Up", 0x0100_0013),
    ("Right", 0x0100_0014),
    ("Down", 0x0100_0015),
    ("PgUp", 0x0100_0016),
    ("PgDown", 0x0100_0017),
    ("Shift", 0x0100_0020),
    ("Ctrl", 0x0100_0021),
    ("Alt", 0x0100_0023),
    ("CapsLock", 0x0100_0024),
    ("Space", 0x20),
    ("Menu", 0x0100_0055),
];

/// Séquence Qt (« Ctrl+M », « F11 », « + ») vers code Qt avec modificateurs ; None si vide ou inconnue.
fn seq_to_code(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // La touche est le dernier élément ; « Ctrl++ » désigne la touche +
    let (mods, key) = match s.strip_suffix("++") {
        Some(m) => (m, "+"),
        None => s.rsplit_once('+').filter(|(_, k)| !k.is_empty()).unwrap_or(("", s)),
    };
    let mut code = 0;
    for m in mods.split('+').filter(|m| !m.is_empty()) {
        code |= match m {
            "Ctrl" => CTRL,
            "Shift" => SHIFT,
            "Alt" => ALT,
            "Num" => KEYPAD,
            _ => return None,
        };
    }
    let k = if let Some(&(_, c)) = NAMED.iter().find(|(n, _)| *n == key) {
        c
    } else if let Some(n) = key.strip_prefix('F').and_then(|n| n.parse::<i64>().ok()).filter(|n| (1..=35).contains(n)) {
        0x0100_0030 + n - 1
    } else if key.chars().count() == 1 {
        key.chars().next()?.to_ascii_uppercase() as i64
    } else {
        return None;
    };
    Some(code | k)
}

fn code_to_seq(code: i64) -> String {
    let mut s = String::new();
    for (bit, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+"), (KEYPAD, "Num+")] {
        if code & bit != 0 {
            s.push_str(name);
        }
    }
    let key = code & 0x01FF_FFFF;
    if let Some((n, _)) = NAMED.iter().find(|(_, c)| *c == key) {
        s.push_str(n);
    } else if (0x0100_0030..0x0100_0053).contains(&key) {
        s.push_str(&format!("F{}", key - 0x0100_0030 + 1));
    } else if let Some(c) = char::from_u32(key as u32) {
        s.push(c);
    }
    s
}

// ---------- Réglages ----------

/// Réglages simplifiés exposés dans VemuZ.
#[derive(Serialize, Deserialize)]
struct Config {
    /// 0 haut et bas, 1 un écran, 2 grand écran, 3 côte à côte, 4 fenêtres séparées, 5 hybride, 6 personnalisée
    screen_layout: i64,
    screen_swap: bool,
    screen_filter: bool,
    integer_scaling: bool,
    /// 0 logiciel, 1 OpenGL, 2 Vulkan
    graphics_api: i64,
    /// 0 taille de la fenêtre, sinon multiple de la définition d'origine
    resolution: i64,
    texture_filter: i64,
    async_shaders: bool,
    vsync: bool,
    /// 0 à 100
    volume: i64,
    /// Vitesse du jeu en % (0 : illimitée)
    speed: i64,
    /// Vitesse de l'avance rapide (turbo) en %
    fast_forward: i64,
    jit: bool,
    new_3ds: bool,
}

fn read(ini: &Ini) -> Config {
    Config {
        screen_layout: qnum(ini, "Layout", "layout_option", 0.0) as i64,
        screen_swap: qbool(ini, "Layout", "swap_screen", false),
        screen_filter: qbool(ini, "Layout", "filter_mode", true),
        integer_scaling: qbool(ini, "Renderer", "use_integer_scaling", false),
        graphics_api: qnum(ini, "Renderer", "graphics_api", 1.0) as i64,
        resolution: qnum(ini, "Renderer", "resolution_factor", 1.0) as i64,
        texture_filter: qnum(ini, "Renderer", "texture_filter", 0.0) as i64,
        async_shaders: qbool(ini, "Renderer", "async_shader_compilation", false),
        vsync: qbool(ini, "Renderer", "use_vsync", true),
        volume: (qnum(ini, "Audio", "volume", 1.0) * 100.0).round().clamp(0.0, 100.0) as i64,
        speed: qnum(ini, "Renderer", "frame_limit", 100.0).round() as i64,
        fast_forward: qnum(ini, "Renderer", "turbo_limit", 200.0).round() as i64,
        jit: qbool(ini, "Core", "use_cpu_jit", true),
        new_3ds: qbool(ini, "System", "is_new_3ds", true),
    }
}

fn write(ini: &mut Ini, c: &Config) {
    qset(ini, "Layout", "layout_option", &c.screen_layout.clamp(0, 6).to_string());
    qset(ini, "Layout", "swap_screen", b(c.screen_swap));
    qset(ini, "Layout", "filter_mode", b(c.screen_filter));
    qset(ini, "Renderer", "use_integer_scaling", b(c.integer_scaling));
    qset(ini, "Renderer", "graphics_api", &c.graphics_api.clamp(0, 2).to_string());
    qset(ini, "Renderer", "resolution_factor", &c.resolution.clamp(0, 10).to_string());
    qset(ini, "Renderer", "texture_filter", &c.texture_filter.clamp(0, 5).to_string());
    qset(ini, "Renderer", "async_shader_compilation", b(c.async_shaders));
    qset(ini, "Renderer", "use_vsync", b(c.vsync));
    qset(ini, "Audio", "volume", &format!("{:.2}", c.volume.clamp(0, 100) as f64 / 100.0));
    qset(ini, "Renderer", "frame_limit", &c.speed.clamp(0, 1000).to_string());
    qset(ini, "Renderer", "turbo_limit", &c.fast_forward.clamp(100, 1000).to_string());
    qset(ini, "Core", "use_cpu_jit", b(c.jit));
    qset(ini, "System", "is_new_3ds", b(c.new_3ds));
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

/// Dossier des données d'Azahar : `user` à côté de l'exécutable s'il existe, sinon %APPDATA%\Azahar.
fn user_dir(dir: &Path) -> Option<PathBuf> {
    let portable = dir.join("user");
    if portable.is_dir() {
        return Some(portable);
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Azahar"))
}

fn config_path(dir: &Path) -> Result<PathBuf, String> {
    user_dir(dir)
        .map(|u| u.join("config").join("qt-config.ini"))
        .filter(|p| p.is_file())
        .ok_or_else(|| "Configuration d'Azahar introuvable : ouvre Azahar une fois, puis ferme-le pour qu'il la crée.".into())
}

/// Préfixe des clés du profil de commandes actif (« profiles\1\ » pour le premier).
fn profile(ini: &Ini) -> String {
    let n = qnum(ini, "Controls", "profile", 0.0).max(0.0) as i64;
    format!("profiles\\{}\\", n + 1)
}

fn read_bindings(ini: &Ini, kind: Binding) -> Bindings {
    let pre = profile(ini);
    let get = |key: &str| parse(&qget(ini, "Controls", &format!("{pre}{key}")).unwrap_or_default());
    let mut out = Bindings::new();
    for (name, key) in BUTTONS {
        let p = get(key);
        let engine = p.get("engine").map(String::as_str);
        let code = match (kind, engine) {
            (Binding::Keyboard, Some("keyboard")) => p.get("code").and_then(|c| c.parse().ok()).filter(|&c: &i64| c > 0).unwrap_or(-1),
            (Binding::Pad, Some("sdl")) => pad_code(&p),
            _ => -1,
        };
        out.insert(name.into(), code);
    }
    match kind {
        Binding::Keyboard => {
            let circle = get("circle_pad");
            let from_keys = circle.get("engine").is_some_and(|e| e == "analog_from_button");
            for (name, dir) in CIRCLE_KEYS {
                let code = circle
                    .get(dir)
                    .filter(|_| from_keys)
                    .map(|d| parse(d))
                    .filter(|d| d.get("engine").is_some_and(|e| e == "keyboard"))
                    .and_then(|d| d.get("code").and_then(|c| c.parse().ok()))
                    .filter(|&c: &i64| c > 0)
                    .unwrap_or(-1);
                out.insert(name.into(), code);
            }
            for (name, hk) in HOTKEYS {
                let seq = qget(ini, "UI", &format!("Shortcuts\\Main%20Window\\{hk}\\KeySeq")).unwrap_or_default();
                out.insert(name.into(), seq_to_code(&seq).unwrap_or(-1));
            }
        }
        Binding::Pad => {
            for (name, key) in STICKS {
                let p = get(key);
                let code = if p.get("engine").is_some_and(|e| e == "sdl") {
                    match p.get("axis_x").map(String::as_str) {
                        Some("0") => PAD_STICK,
                        Some("2") => PAD_STICK | 1,
                        _ => PAD_OTHER,
                    }
                } else {
                    -1
                };
                out.insert(name.into(), code);
            }
        }
    }
    out
}

/// N'écrit que ce qui a changé, pour garder intactes les commandes réglées dans Azahar.
fn write_bindings(ini: &mut Ini, kind: Binding, keys: &Bindings) {
    let current = read_bindings(ini, kind);
    let changed = |name: &str| keys.get(name).copied().filter(|v| current.get(name) != Some(v));
    let pre = profile(ini);
    let path = |key: &str| format!("{pre}{key}");
    for (name, key) in BUTTONS {
        let Some(v) = changed(name) else { continue };
        let package = match kind {
            Binding::Keyboard if v > 0 && v < PAD => Some(pack(&keyboard(v))),
            Binding::Pad if v >= PAD => pad_package(v).map(|p| pack(&p)),
            // Désassigner : seulement si la commande actuelle est de ce côté
            _ if v < 0 && current.get(name).is_some_and(|&c| c >= 0) => Some(String::new()),
            _ => None,
        };
        if let Some(p) = package {
            qset(ini, "Controls", &path(key), &p);
        }
    }
    match kind {
        Binding::Keyboard => {
            if CIRCLE_KEYS.iter().any(|(n, _)| changed(n).is_some()) {
                let cur = parse(&qget(ini, "Controls", &path("circle_pad")).unwrap_or_default());
                let mut circle = if cur.get("engine").is_some_and(|e| e == "analog_from_button") { cur } else { default_circle() };
                for (name, dir) in CIRCLE_KEYS {
                    if let Some(v) = changed(name) {
                        let code = if v > 0 && v < PAD { v } else { 0 };
                        circle.insert(dir.into(), pack(&keyboard(code)));
                    }
                }
                qset(ini, "Controls", &path("circle_pad"), &pack(&circle));
            }
            for (name, hk) in HOTKEYS {
                let Some(v) = changed(name) else { continue };
                let seq = if v > 0 && v < PAD { code_to_seq(v) } else { String::new() };
                qset(ini, "UI", &format!("Shortcuts\\Main%20Window\\{hk}\\KeySeq"), &seq);
            }
        }
        Binding::Pad => {
            for (name, key) in STICKS {
                let Some(v) = changed(name) else { continue };
                if let Some(p) = stick_package(v) {
                    qset(ini, "Controls", &path(key), &pack(&p));
                } else if v < 0 && current.get(name).is_some_and(|&c| c >= 0) {
                    // Stick retiré : le pad circulaire revient aux flèches du clavier
                    let back = if key == "circle_pad" { pack(&default_circle()) } else { String::new() };
                    qset(ini, "Controls", &path(key), &back);
                }
            }
        }
    }
}

impl Emulator for Azahar {
    fn id(&self) -> &'static str {
        "azahar"
    }

    fn name(&self) -> &'static str {
        "Azahar"
    }

    fn console(&self) -> &'static str {
        "3ds"
    }

    fn executable(&self, dir: &Path) -> Option<PathBuf> {
        let exe = dir.join("azahar.exe");
        exe.is_file().then_some(exe)
    }

    fn launch(&self, dir: &Path, rom: Option<&Path>, options: &LaunchOptions) -> Result<Child, String> {
        let exe = self.executable(dir).ok_or_else(|| format!("azahar.exe introuvable dans {}", dir.display()))?;
        let mut cmd = Command::new(exe);
        cmd.current_dir(dir);
        if options.fullscreen {
            cmd.arg("-f");
        }
        // Le jeu doit être le dernier argument
        if let Some(rom) = rom {
            cmd.arg(rom);
        }
        cmd.spawn().map_err(|e| format!("Lancement impossible : {e}"))
    }

    fn detect(&self) -> Vec<PathBuf> {
        scan(self, &usual_bases(), "azahar")
    }

    fn download_url(&self) -> Option<&'static str> {
        Some("https://github.com/azahar-emu/azahar/releases/latest")
    }

    fn settings_schema(&self) -> Vec<SettingDef> {
        use Kind::*;
        const SCREENS: &str = "Écrans";
        const GRAPHICS: &str = "Graphismes";
        const AUDIO: &str = "Son et vitesse";
        vec![
            def(
                "screen_layout",
                SCREENS,
                "Disposition",
                None,
                Choice {
                    options: vec![
                        (json!(0), "Haut et bas"),
                        (json!(3), "Côte à côte"),
                        (json!(2), "Grand écran"),
                        (json!(5), "Hybride"),
                        (json!(1), "Un seul écran"),
                        (json!(4), "Fenêtres séparées"),
                        (json!(6), "Personnalisée (réglée dans Azahar)"),
                    ],
                },
            ),
            def("screen_swap", SCREENS, "Échanger les deux écrans", None, Toggle),
            def("screen_filter", SCREENS, "Adoucir l'image", None, Toggle),
            def(
                "graphics_api",
                GRAPHICS,
                "Rendu",
                Some("Vulkan est souvent le plus fluide, OpenGL le plus compatible. Le rendu logiciel est très lent."),
                Choice { options: vec![(json!(1), "OpenGL"), (json!(2), "Vulkan"), (json!(0), "Logiciel")] },
            ),
            def(
                "resolution",
                GRAPHICS,
                "Définition",
                Some("Rend les jeux plus nets, mais demande plus de puissance."),
                Choice {
                    options: vec![
                        (json!(1), "D'origine"),
                        (json!(2), "x2"),
                        (json!(3), "x3"),
                        (json!(4), "x4"),
                        (json!(5), "x5"),
                        (json!(6), "x6"),
                        (json!(8), "x8"),
                        (json!(10), "x10"),
                        (json!(0), "Selon la fenêtre"),
                    ],
                },
            ),
            def(
                "async_shaders",
                GRAPHICS,
                "Éviter les saccades",
                Some("Prépare les effets graphiques en arrière-plan. Quelques détails peuvent manquer un instant."),
                Toggle,
            ),
            def("volume", AUDIO, "Volume", None, Range { min: 0, max: 100, step: 1, unit: "%" }),
            def(
                "fast_forward",
                AUDIO,
                "Vitesse de l'avance rapide",
                Some("S'applique tant que la touche d'avance rapide est enfoncée. 100 % est la vitesse normale."),
                Range { min: 100, max: 1000, step: 25, unit: "%" },
            ),
            adv(
                "speed",
                "Vitesse du jeu",
                Some("S'applique en permanence. Les raccourcis Accélérer et Ralentir la changent pendant la partie."),
                Choice {
                    options: vec![
                        (json!(50), "50 %"),
                        (json!(75), "75 %"),
                        (json!(100), "100 % (normale)"),
                        (json!(125), "125 %"),
                        (json!(150), "150 %"),
                        (json!(200), "200 %"),
                        (json!(300), "300 %"),
                        (json!(400), "400 %"),
                        (json!(0), "Illimitée"),
                    ],
                },
            ),
            adv(
                "texture_filter",
                "Filtre des textures",
                Some("Lisse les textures agrandies. Aucun garde l'aspect d'origine."),
                Choice {
                    options: vec![
                        (json!(0), "Aucun"),
                        (json!(2), "Bicubique"),
                        (json!(3), "ScaleForce"),
                        (json!(4), "xBRZ"),
                        (json!(5), "MMPX"),
                        (json!(1), "Anime4K"),
                    ],
                },
            ),
            adv("integer_scaling", "Agrandissement sans flou", Some("Multiples entiers de la taille d'origine."), Toggle),
            adv("vsync", "Synchronisation verticale", Some("Évite les déchirures de l'image."), Toggle),
            adv("jit", "Accélération JIT", Some("Rend l'émulation bien plus rapide. À laisser activée."), Toggle),
            adv("new_3ds", "Émuler une New 3DS", Some("Nécessaire pour les jeux réservés à la New 3DS."), Toggle),
        ]
    }

    fn presets(&self) -> Vec<Preset> {
        vec![
            Preset {
                id: "recommended",
                label: "Conseillé",
                help: "Bon équilibre : image deux fois plus nette, sans saccades.",
                values: values(json!({ "graphics_api": 1, "resolution": 2, "async_shaders": true, "texture_filter": 0 })),
            },
            Preset {
                id: "performance",
                label: "Performance",
                help: "Pour un PC modeste : définition d'origine.",
                values: values(json!({ "graphics_api": 1, "resolution": 1, "async_shaders": true, "texture_filter": 0 })),
            },
            Preset {
                id: "quality",
                label: "Qualité",
                help: "Image quatre fois plus nette avec Vulkan, demande une carte graphique correcte.",
                values: values(json!({ "graphics_api": 2, "resolution": 4, "async_shaders": true, "texture_filter": 0 })),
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
        Some("azahar")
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

    /// Sauvegarde : dossier de l'identifiant du jeu dans la carte SD émulée (réglable dans Azahar).
    fn save_layout(&self, dir: &Path) -> SaveLayout {
        let ini = config_path(dir).ok().and_then(|p| Ini::load(&p).ok());
        let custom = ini.as_ref().is_some_and(|i| qbool(i, "Data%20Storage", "use_custom_storage", false));
        let sdmc = ini
            .as_ref()
            .filter(|_| custom)
            .and_then(|i| qget(i, "Data%20Storage", "sdmc_directory"))
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| user_dir(dir).map(|u| u.join("sdmc")));
        let zeros = "0".repeat(32);
        SaveLayout {
            title_dir: sdmc.map(|s| s.join("Nintendo 3DS").join(&zeros).join(&zeros).join("title")),
            ..SaveLayout::file(None, None, "", "")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SAMPLE: &str = "[Controls]\r\nprofile\\default=true\r\nprofile=0\r\nprofiles\\1\\button_a\\default=true\r\nprofiles\\1\\button_a=\"code:65,engine:keyboard\"\r\nprofiles\\1\\button_b\\default=true\r\nprofiles\\1\\button_b=\"api:controller,button:0,engine:sdl,guid:abc,port:0\"\r\nprofiles\\1\\circle_pad\\default=true\r\nprofiles\\1\\circle_pad=\"down:code$016777237$1engine$0keyboard,engine:analog_from_button,left:code$016777234$1engine$0keyboard,modifier:code$068$1engine$0keyboard,modifier_scale:0.500000,right:code$016777236$1engine$0keyboard,up:code$016777235$1engine$0keyboard\"\r\nprofiles\\size=1\r\n[Data%20Storage]\r\nuse_custom_storage\\default=true\r\nuse_custom_storage=false\r\n[UI]\r\nShortcuts\\Main%20Window\\Fullscreen\\KeySeq\\default=true\r\nShortcuts\\Main%20Window\\Fullscreen\\KeySeq=F11\r\nShortcuts\\Main%20Window\\Swap%20Screens\\KeySeq=Ctrl+M\r\n[Renderer]\r\nresolution_factor\\default=true\r\nresolution_factor=1\r\nframe_limit\\default=true\r\nframe_limit=100\r\n[Audio]\r\nvolume\\default=true\r\nvolume=1\r\n";

    fn setup(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vemuz_azahar_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("user").join("config")).unwrap();
        fs::write(d.join("azahar.exe"), b"").unwrap();
        fs::write(d.join("user").join("config").join("qt-config.ini"), SAMPLE).unwrap();
        d
    }

    #[test]
    fn paquets_et_sequences() {
        let p = parse("down:code$016777237$1engine$0keyboard,engine:analog_from_button");
        assert_eq!(p["engine"], "analog_from_button");
        assert_eq!(parse(&p["down"])["code"], "16777237");
        assert_eq!(parse(&pack(&p)), p, "aller-retour");
        assert_eq!(seq_to_code("F11"), Some(0x0100_003A));
        assert_eq!(seq_to_code("Ctrl+M"), Some(CTRL | 77));
        assert_eq!(seq_to_code("Ctrl++"), Some(CTRL | 43));
        assert_eq!(seq_to_code("-"), Some(45));
        assert_eq!(seq_to_code(""), None);
        assert_eq!(code_to_seq(CTRL | 77), "Ctrl+M");
        assert_eq!(code_to_seq(0x0100_0012), "Left");
        assert_eq!(code_to_seq(0x0100_0034), "F5");
    }

    #[test]
    fn reglages_portables_lus_et_ecrits() {
        let d = setup("reglages");
        let v = Azahar.read_settings(&d).unwrap();
        assert_eq!((v["resolution"].clone(), v["volume"].clone(), v["speed"].clone()), (json!(1), json!(100), json!(100)));
        let mut change = Values::new();
        change.insert("resolution".into(), json!(4));
        change.insert("volume".into(), json!(80));
        let back = Azahar.write_settings(&d, &change).unwrap();
        let out = fs::read_to_string(d.join("user").join("config").join("qt-config.ini")).unwrap();
        fs::remove_dir_all(&d).unwrap();
        assert_eq!((back["resolution"].clone(), back["volume"].clone()), (json!(4), json!(80)));
        assert!(out.contains("resolution_factor\\default=false\r\nresolution_factor=4") || out.contains("resolution_factor=4"));
        assert!(out.contains("resolution_factor\\default=false"), "valeur prise en compte par Azahar");
        assert!(out.contains("volume=0.80"));
    }

    #[test]
    fn touches_un_seul_emplacement() {
        let d = setup("touches");
        let kb = Azahar.read_bindings(&d, Binding::Keyboard).unwrap();
        let pad = Azahar.read_bindings(&d, Binding::Pad).unwrap();
        assert_eq!((kb["A"], kb["B"], kb["Circle_Up"], kb["HK_FullscreenToggle"], kb["HK_SwapScreens"]), (65, -1, 0x0100_0013, 0x0100_003A, CTRL | 77));
        assert_eq!((pad["A"], pad["B"], pad["CirclePad"]), (-1, PAD, -1));

        // Manette : A sur le bouton Est, pad circulaire sur le stick gauche (via un axe capturé)
        let mut p = pad.clone();
        p.insert("A".into(), PAD | 1);
        p.insert("ZL".into(), PAD_AXIS | (4 << 4));
        p.insert("CirclePad".into(), PAD_AXIS | (1 << 4) | 1);
        let p2 = Azahar.write_bindings(&d, Binding::Pad, &p).unwrap();
        // Clavier : B redevient une touche, flèche haut du pad circulaire sur Z, raccourci sur F9
        let mut k = Azahar.read_bindings(&d, Binding::Keyboard).unwrap();
        k.insert("B".into(), 66);
        k.insert("HK_SwapScreens".into(), 0x0100_0038);
        let k2 = Azahar.write_bindings(&d, Binding::Keyboard, &k).unwrap();
        let ini = Ini::load(&d.join("user").join("config").join("qt-config.ini")).unwrap();
        let pad_after = Azahar.read_bindings(&d, Binding::Pad).unwrap();
        fs::remove_dir_all(&d).unwrap();

        assert_eq!((p2["A"], p2["ZL"], p2["CirclePad"]), (PAD | 1, PAD_AXIS | (4 << 4), PAD_STICK));
        assert_eq!(k2["A"], -1, "A est passé à la manette");
        assert_eq!((k2["B"], k2["HK_SwapScreens"]), (66, 0x0100_0038));
        assert_eq!(pad_after["B"], -1, "B est revenu au clavier");
        assert_eq!(qget(&ini, "Controls", "profiles\\1\\button_a\\default").as_deref(), Some("false"));
        let circle = parse(&qget(&ini, "Controls", "profiles\\1\\circle_pad").unwrap());
        assert_eq!((circle["engine"].as_str(), circle["axis_x"].as_str()), ("sdl", "0"));
        assert_eq!(qget(&ini, "UI", "Shortcuts\\Main%20Window\\Swap%20Screens\\KeySeq").as_deref(), Some("F9"));
    }

    #[test]
    fn sauvegardes_dans_la_carte_sd() {
        let d = setup("saves");
        let l = Azahar.save_layout(&d);
        fs::remove_dir_all(&d).unwrap();
        let zeros = "0".repeat(32);
        assert_eq!(l.title_dir, Some(d.join("user").join("sdmc").join("Nintendo 3DS").join(&zeros).join(&zeros).join("title")));
    }
}
