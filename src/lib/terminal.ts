// Terminal presentation helpers: Nerd Font detection and title filtering.

/** Fallback monospace stack used when no Nerd Font is installed. */
export const TERMINAL_FALLBACK_FONT =
  "Cascadia Code, Cascadia Mono, JetBrains Mono, Consolas, monospace";

// Nerd Font families preferred for terminal rendering, best first.
// The Mono (NFM) variants keep every glyph one cell wide, which matches the terminal grid.
const NERD_FONT_PRIORITY = [
  "JetBrainsMono NFM",
  "JetBrainsMono NF",
  "JetBrainsMonoNL NFM",
  "JetBrainsMonoNL NF",
  "CaskaydiaCove NFM",
  "CaskaydiaCove NF",
  "FiraCode NFM",
  "FiraCode NF",
  "MesloLGS NFM",
  "MesloLGS NF",
  "Hack NFM",
  "Hack NF",
  "IosevkaTerm NFM",
  "IosevkaTerm NF",
  "Iosevka NFM",
  "Iosevka NF",
  "SauceCodePro NFM",
  "SauceCodePro NF",
  "RobotoMono NFM",
  "RobotoMono NF",
  "VictorMono NFM",
  "VictorMono NF",
  "DejaVuSansMono NFM",
  "DejaVuSansMono NF",
];

/** Picks the best installed Nerd Font family for terminal rendering. */
function pickTerminalFont(installed: string[]): string | null {
  const byLower = new Map(installed.map((name) => [name.toLowerCase(), name]));
  for (const candidate of NERD_FONT_PRIORITY) {
    const hit = byLower.get(candidate.toLowerCase());
    if (hit) return hit;
  }
  const nerd = installed.filter(
    (name) => /nerd|(?:^|\s)nfm?(?:\s|$)/i.test(name) && !/^symbols\b/i.test(name),
  );
  if (nerd.length === 0) return null;
  return (
    nerd.find((name) => /nfm(?:\s|$)/i.test(name)) ??
    nerd.find((name) => /mono/i.test(name)) ??
    nerd[0]
  );
}

/** Builds the terminal font stack, preferring an installed Nerd Font for prompt glyphs. */
export function buildTerminalFontStack(installed: string[]): string {
  const family = pickTerminalFont(installed);
  const stack: string[] = [];
  if (family) stack.push(`"${family}"`);
  for (const symbol of ["Symbols Nerd Font Mono", "Symbols Nerd Font"]) {
    const hit = installed.find((name) => name.toLowerCase() === symbol.toLowerCase());
    if (hit) stack.push(`"${hit}"`);
  }
  stack.push("Cascadia Code", "Cascadia Mono", "JetBrains Mono", "Consolas", "monospace");
  return stack.join(", ");
}

/** Whether a program-reported terminal title is an executable path rather than a shell title. */
export function isExecutableTerminalTitle(title: string): boolean {
  const value = title.trim();
  if (!value) return true;
  if (/^[a-zA-Z]:[\\/]/.test(value)) return true;
  if (/^\\\\/.test(value)) return true;
  if (/(?:^|[\\/])[^\\/]+\.(?:exe|cmd|bat|com)$/i.test(value)) return true;
  return false;
}
