// Commandes d'Azahar (3DS). Clavier : codes Qt, comme melonDS. Manette : SDL en mode « controller »,
// qui range les boutons de la même façon quelle que soit la marque (Croix = A, Rond = B...).
// Codes VemuZ (azahar.rs) : PAD | n bouton ; PAD_AXIS | axe << 4 | 1 si négatif ; PAD_STICK | 0 ou 1 ; PAD_OTHER.

import type { PadInput, PadType } from "./padmap";

const PAD = 0x4000_0000;
const PAD_AXIS = PAD | 0x1_0000;
const PAD_STICK = PAD | 0x2_0000;
const PAD_OTHER = PAD | 0x3_0000;

const button = (n: number) => PAD | n;
const axis = (n: number, negative = false) => PAD_AXIS | (n << 4) | (negative ? 1 : 0);

// Bouton standard de l'API Gamepad (index) vers commande SDL « controller »
const STANDARD: number[] = [
  button(0), button(1), button(2), button(3), button(9), button(10), axis(4), axis(5),
  button(4), button(6), button(7), button(8), button(11), button(12), button(13), button(14), button(5),
];

// Noms des boutons SDL « controller » (ordre SDL), selon la manette
const NAMES: Record<PadType, string[]> = {
  xbox: ["A", "B", "X", "Y", "Back", "Xbox", "Start", "Clic stick gauche", "Clic stick droit", "LB", "RB",
    "Flèche haut", "Flèche bas", "Flèche gauche", "Flèche droite"],
  ps: ["Croix", "Rond", "Carré", "Triangle", "Share", "PS", "Options", "L3", "R3", "L1", "R1",
    "Flèche haut", "Flèche bas", "Flèche gauche", "Flèche droite"],
  other: ["Bas", "Droite", "Gauche", "Haut", "Select", "Accueil", "Start", "Clic stick gauche", "Clic stick droit",
    "Épaule gauche", "Épaule droite", "Flèche haut", "Flèche bas", "Flèche gauche", "Flèche droite"],
};

const TRIGGERS: Record<PadType, [string, string]> = {
  xbox: ["LT", "RT"],
  ps: ["L2", "R2"],
  other: ["Gâchette gauche", "Gâchette droite"],
};

/** Commande Azahar pour ce que l'utilisateur a pressé. */
export function toAzPad(_t: PadType, input: PadInput): number | null {
  if ("button" in input) return STANDARD[input.button] ?? null;
  return input.axis <= 3 ? axis(input.axis, input.dir < 0) : null;
}

/** Nom lisible d'une commande de manette Azahar. */
export function azPadName(t: PadType, code: number): string {
  if (code < PAD) return "Non assignée";
  const kind = code & ~0xffff;
  if (kind === PAD) return NAMES[t][code & 0xffff] ?? `Bouton ${code & 0xffff}`;
  if (kind === PAD_STICK) return code & 1 ? "Stick droit" : "Stick gauche";
  if (kind === PAD_AXIS) {
    const n = (code >> 4) & 0xfff;
    const neg = (code & 1) === 1;
    if (n === 4 || n === 5) return TRIGGERS[t][n - 4];
    const stick = n < 2 ? "Stick gauche" : "Stick droit";
    const dir = n % 2 === 1 ? (neg ? "vers le haut" : "vers le bas") : neg ? "vers la gauche" : "vers la droite";
    return n <= 3 ? `${stick} ${dir}` : `Axe ${n}`;
  }
  if (kind === PAD_OTHER) return "Réglé dans Azahar";
  return "Non assignée";
}

/** Disposition conseillée : boutons de la 3DS à la même place, pad circulaire sur le stick gauche. */
export function azPadSuggested(): Record<string, number> {
  return {
    A: button(1), B: button(0), X: button(3), Y: button(2), L: button(9), R: button(10),
    ZL: axis(4), ZR: axis(5), Start: button(6), Select: button(4), Home: button(5),
    Up: button(11), Down: button(12), Left: button(13), Right: button(14),
    CirclePad: PAD_STICK, CStick: PAD_STICK | 1,
  };
}

/** Disposition conseillée au clavier (codes Qt) : pad circulaire sur les flèches. */
export const AZ_KEY_SUGGESTED: Record<string, number> = {
  A: 0x58, // X
  B: 0x5a, // Z
  X: 0x53, // S
  Y: 0x41, // A
  L: 0x51, // Q
  R: 0x57, // W
  ZL: 0x31, // 1
  ZR: 0x32, // 2
  Start: 0x01000004, // Entrée
  Select: 0x01000003, // Retour arrière
  Home: 0x42, // B
  Up: 0x54, // T
  Down: 0x47, // G
  Left: 0x46, // F
  Right: 0x48, // H
  Circle_Up: 0x01000013,
  Circle_Down: 0x01000015,
  Circle_Left: 0x01000012,
  Circle_Right: 0x01000014,
  HK_FullscreenToggle: 0x0100003a, // F11
  HK_Pause: 0x01000033, // F4
  HK_Reset: 0x01000035, // F6
  HK_SwapScreens: 0x01000038, // F9
  HK_LayoutToggle: 0x01000039, // F10
  HK_FastForward: 0x01000001, // Tab
  HK_SpeedUp: 0x2b, // +
  HK_SpeedDown: 0x2d, // -
};
