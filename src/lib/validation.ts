// Shared validation rules mirrored from the Rust backend.
import { t } from "nsh/i18n";

/** Validates a WSL distribution name (1..64 ASCII letters, digits, `.`, `_`, `-`). */
function isValidDistroName(name: string): boolean {
  if (!name || name.length > 64) return false;
  if (name === "." || name === "..") return false;
  return /^[A-Za-z0-9._-]+$/.test(name);
}

/** Returns a localized validation error, or `null` when the name is valid. */
export function validateDistroName(name: string): string | null {
  return isValidDistroName(name) ? null : t("wsl.distro_name_invalid");
}

/** Validates a custom terminal template: exactly one `{command}` and no other braces. */
export function validateTerminalTemplate(template: string): string | null {
  const count = template.split("{command}").length - 1;
  if (count !== 1) return t("errors.ERR_INVALID_TEMPLATE");
  const stripped = template.replaceAll("{command}", "");
  if (/[{}]/.test(stripped)) return t("errors.ERR_INVALID_TEMPLATE");
  return null;
}

/** Parses a `.env` style block into key/value pairs. */
export function parseEnvText(text: string): { key: string; value: string }[] {
  const out: { key: string; value: string }[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    let key = line.slice(0, eq).trim();
    if (key.startsWith("export ")) key = key.slice(7).trim();
    if (!key) continue;
    let value = line.slice(eq + 1).trim();
    if (
      (value.startsWith('"') && value.endsWith('"')) ||
      (value.startsWith("'") && value.endsWith("'"))
    ) {
      value = value.slice(1, -1);
    }
    out.push({ key, value });
  }
  return out;
}

/** Validates a port number string (1..65535). */
export function isValidPort(value: string): boolean {
  if (!/^\d+$/.test(value.trim())) return false;
  const n = Number(value);
  return Number.isInteger(n) && n >= 1 && n <= 65535;
}

/** Validates a CIDR IPv4 subnet (e.g. `172.20.0.0/16`). */
export function isValidIpv4Cidr(value: string): boolean {
  const m = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\/(\d{1,2})$/.exec(value.trim());
  if (!m) return false;
  for (let i = 1; i <= 4; i++) {
    const n = Number(m[i]);
    if (n < 0 || n > 255) return false;
  }
  const prefix = Number(m[5]);
  return prefix >= 0 && prefix <= 32;
}

/** Validates a positive CPU core string (e.g. `1`, `0.5`, `2.5`). */
export function isValidCpuCores(value: string): boolean {
  if (!/^\d+(\.\d+)?$/.test(value.trim())) return false;
  const n = Number(value);
  return Number.isFinite(n) && n > 0 && n <= 256;
}
