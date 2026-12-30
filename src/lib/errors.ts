// Parsing and presentation helpers for backend errors.
import { t } from "nsh/i18n";

/** Error with a machine-readable `ERR_*` code and a user-facing message. */
export interface AppError {
  code: string;
  message: string;
  raw: string;
}

const CODE_RE = /^(ERR_[A-Z0-9_]+):?\s*(.*)$/;

/** Extracts the `ERR_*` code prefix from a backend message. */
function parseErrorCode(raw: string): { code: string; detail: string } {
  const trimmed = (raw ?? "").trim();
  const match = CODE_RE.exec(trimmed);
  if (match) {
    return { code: match[1], detail: match[2] || trimmed };
  }
  return { code: "", detail: trimmed };
}

/** Normalizes an unknown thrown value into an {@link AppError}. */
export function toAppError(error: unknown): AppError {
  const raw =
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : String(error);
  const { code, detail } = parseErrorCode(raw);
  return { code, message: detail || raw, raw };
}

const KNOWN_CODES: Record<string, true> = {
  ERR_INVALID_ARGUMENT: true,
  ERR_NOT_FOUND: true,
  ERR_RESOURCE_LOCKED: true,
  ERR_NON_INTERRUPTIBLE: true,
  ERR_CONFIG_CONFLICT: true,
  ERR_DEFAULT_USER_UNVERIFIED: true,
  ERR_SYMLINK_REJECTED: true,
  ERR_TOO_LARGE: true,
  ERR_UAC_CANCELLED: true,
  ERR_AUTOSTART_TOO_LONG: true,
  ERR_UNSUPPORTED_PLATFORM: true,
  ERR_WSL_NOT_INSTALLED: true,
  ERR_WSLC_NOT_INSTALLED: true,
  ERR_WSLC_UNSUPPORTED_VERSION: true,
  ERR_WSLC_DISABLED: true,
  ERR_WSLC_SESSION_NOT_FOUND: true,
  ERR_DISK_SPACE: true,
  ERR_NETWORK: true,
  ERR_COMMAND_FAILED: true,
  ERR_TIMEOUT: true,
  ERR_CANCELLED: true,
  ERR_APPROVAL_REQUIRED: true,
  ERR_NETWORK_IN_USE: true,
  ERR_INVALID_TEMPLATE: true,
};

/** Maps an error into localized text, falling back to the raw message. */
export function formatError(error: unknown): string {
  const app = toAppError(error);
  if (app.code && KNOWN_CODES[app.code]) {
    return t(`errors.${app.code}` as "errors.unknown");
  }
  if (app.code) {
    return `${app.code}: ${app.message}`;
  }
  return app.message || t("errors.unknown");
}
