// Unified toast notification helper built on nsh-ui toast().
import { toast } from "nsh-ui";
import { formatError } from "../lib/errors";

/** Shows a success toast. */
export function toastSuccess(title: string, description?: string): void {
  toast(title, { kind: "success", description: description ?? null, duration: 3200 });
}

/** Shows an informational toast. */
export function toastInfo(title: string, description?: string): void {
  toast(title, { kind: "info", description: description ?? null, duration: 3200 });
}


/** Shows an error toast from an unknown thrown error. */
export function toastError(title: string, error: unknown): void {
  toast(title, { kind: "error", description: formatError(error), duration: 6000 });
}
