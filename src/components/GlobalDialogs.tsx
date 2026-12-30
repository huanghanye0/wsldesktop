// GlobalDialogs: close/quit confirmation, non-interruptible guard, unsaved changes, error details.
import { Scroll, signal, Text, View } from "nsh";
import { Application } from "nsh/desktop";
import { t } from "nsh/i18n";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  Checkbox,
} from "nsh-ui";
import type { TaskRecord } from "wsldesktop-native";
import { activeTasks, backend, patchSettings, settings } from "../store/appStore";
import { AppIcon } from "../ui/AppIcon";
import { closeAllTerminalTabs } from "../pages/TerminalDock";
import { toastError } from "../ui/Toast";
import {
  discardUnsaved,
  dismissUnsaved,
  saveAndContinueUnsaved,
  unsavedDialogOpen,
} from "../app/navigation";

/** Signals controlling global dialogs. */
export const closeDialogOpen = signal(false);
export const quitConfirmKind = signal<"none" | "activeTasks" | "keepalive" | "both">("none");
export const nonInterruptibleOpen = signal(false);

/** Resets dialog signals when the main window hides. */
function resetDialogs(): void {
  closeDialogOpen.set(false);
  quitConfirmKind.set("none");
  nonInterruptibleOpen.set(false);
}

/** Props for {@link GlobalDialogs}. */
export interface GlobalDialogsProps {
  onHideToTray: () => void;
  onQuitNow: () => void;
}

/** Renders close/quit and non-interruptible confirmation dialogs. */
export function GlobalDialogs(props: GlobalDialogsProps) {
  const remember = signal(false);
  const suppressKeepalive = signal(false);

  const handleCloseChoice = (action: "hide" | "quit") => {
    if (remember()) {
      const next = action === "hide" ? "minimizeToTray" : "quit";
      void patchSettings({ closeAction: next }).catch(() => {
        // Persisting the preference is best-effort.
      });
    }
    resetDialogs();
    if (action === "hide") {
      props.onHideToTray();
    } else {
      props.onQuitNow();
    }
  };

  const quitKind = () => quitConfirmKind();
  const activeList = (): TaskRecord[] => activeTasks();
  const keepaliveDistros = () => (settings()?.autostartWslDistros ?? []).join(", ");

  return (
    <>
      {/* Close button dialog: ask / hide to tray / quit */}
      <AlertDialog
        open={closeDialogOpen()}
        onOpenChange={({ open, reason }) => {
          if (!open && reason === "select") return;
          closeDialogOpen.set(open);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("shell.close_dialog_title")}</Text>
            </AlertDialogTitle>
          </AlertDialogHeader>
          <Scroll class="flex-auto min-h-0" contentClass="gap-3 py-1">
            <AlertDialogDescription>
              <Text class="text-sm text-muted-foreground">{t("shell.close_dialog_desc")}</Text>
            </AlertDialogDescription>
            <View class="py-2">
              <Checkbox
                checked={remember()}
                accessibilityLabel={t("shell.close_remember")}
                onChange={({ checked }) => remember.set(checked)}
              >
                <Text class="text-sm text-foreground">{t("shell.close_remember")}</Text>
              </Checkbox>
            </View>
          </Scroll>
          <AlertDialogFooter>
            <AlertDialogCancel>
              <Text>{t("common.cancel")}</Text>
            </AlertDialogCancel>
            <Button variant="outline" onPress={() => handleCloseChoice("hide")}>
              <Text>{t("shell.close_hide_tray")}</Text>
            </Button>
            <AlertDialogAction variant="destructive" onPress={() => handleCloseChoice("quit")}>
              <Text>{t("shell.close_quit")}</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* Non-interruptible guard */}
      <AlertDialog
        open={nonInterruptibleOpen()}
        onOpenChange={({ open, reason }) => {
          if (!open && reason === "select") return;
          nonInterruptibleOpen.set(open);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <View class="flex-row items-center gap-2">
              <View class="size-8 items-center justify-center rounded-lg bg-warning/15 text-warning">
                <AppIcon name="triangleAlert" size={16} class="text-warning" />
              </View>
              <AlertDialogTitle>
                <Text class="text-base font-semibold text-foreground">{t("shell.non_interruptible_title")}</Text>
              </AlertDialogTitle>
            </View>
          </AlertDialogHeader>
          <Scroll class="flex-auto min-h-0" contentClass="gap-2">
            <AlertDialogDescription>
              <Text class="text-sm text-muted-foreground">{t("shell.non_interruptible_desc")}</Text>
            </AlertDialogDescription>
          </Scroll>
          <AlertDialogFooter>
            <AlertDialogCancel>
              <Text>{t("common.cancel")}</Text>
            </AlertDialogCancel>
            <AlertDialogAction
              onPress={() => {
                resetDialogs();
                props.onHideToTray();
              }}
            >
              <Text>{t("shell.close_hide_tray")}</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* Quit confirmation for active tasks / keepalive */}
      <AlertDialog
        open={quitKind() !== "none"}
        onOpenChange={({ open, reason }) => {
          if (!open && reason !== "select") {
            quitConfirmKind.set("none");
            suppressKeepalive.set(false);
          }
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              <Text class="text-base font-semibold text-foreground">
                {quitKind() === "keepalive"
                  ? t("shell.quit_keepalive_title")
                  : t("shell.quit_active_tasks_title")}
              </Text>
            </AlertDialogTitle>
          </AlertDialogHeader>
          <Scroll class="flex-auto min-h-0" contentClass="gap-2">
            <AlertDialogDescription>
              <Text class="text-sm text-muted-foreground">
                {quitKind() === "activeTasks" || quitKind() === "both"
                  ? t("shell.quit_active_tasks_desc", { count: activeList().length })
                  : ""}
              </Text>
            </AlertDialogDescription>
            <If when={quitKind() === "keepalive" || quitKind() === "both"}>
              <AlertDialogDescription>
                <Text class="text-sm text-muted-foreground">
                  {t("shell.quit_keepalive_desc", { names: keepaliveDistros() })}
                </Text>
              </AlertDialogDescription>
              <View class="py-2">
                <Checkbox
                  checked={suppressKeepalive()}
                  accessibilityLabel={t("shell.quit_suppress_keepalive")}
                  onChange={({ checked }) => suppressKeepalive.set(checked)}
                >
                  <Text class="text-sm text-foreground">{t("shell.quit_suppress_keepalive")}</Text>
                </Checkbox>
              </View>
            </If>
          </Scroll>
          <AlertDialogFooter>
            <AlertDialogCancel>
              <Text>{t("common.cancel")}</Text>
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onPress={() => {
                const kind = quitKind();
                const suppressCheckboxChecked = suppressKeepalive();
                if (
                  (kind === "keepalive" || kind === "both") &&
                  suppressCheckboxChecked
                ) {
                  void patchSettings({ suppressKeepaliveExitPrompt: true }).catch(() => { });
                }
                resetDialogs();
                suppressKeepalive.set(false);
                props.onQuitNow();
              }}
            >
              <Text>{t("shell.close_quit")}</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog >

      {/* Unsaved configuration changes */}
      < AlertDialog
        open={unsavedDialogOpen()}
        onOpenChange={({ open, reason }) => {
          if (!open && reason === "select") return;
          if (!open) dismissUnsaved();
        }
        }
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("shell.unsaved_title")}</Text>
            </AlertDialogTitle>
          </AlertDialogHeader>
          <Scroll class="flex-auto min-h-0" contentClass="gap-2">
            <AlertDialogDescription>
              <Text class="text-sm text-muted-foreground">{t("shell.unsaved_desc")}</Text>
            </AlertDialogDescription>
          </Scroll>
          <AlertDialogFooter>
            <AlertDialogCancel>
              <Text>{t("common.cancel")}</Text>
            </AlertDialogCancel>
            <Button variant="outline" onPress={() => discardUnsaved()}>
              <Text>{t("common.discard")}</Text>
            </Button>
            <AlertDialogAction onPress={() => void saveAndContinueUnsaved()}>
              <Text>{t("shell.save_and_continue")}</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog >
    </>
  );
}

/** Executes the final quit sequence: close terminals, cancel tasks, quit app. */
export async function performQuit(): Promise<void> {
  closeAllTerminalTabs();
  try {
    const active = activeTasks();
    for (const task of active) {
      if (task.cancellation === "cancellable") {
        await backend.cancelTask(task.id).catch(() => { });
      }
    }
  } catch {
    // Quit must proceed even if cancellation fails.
  }
  try {
    Application.quit();
  } catch (err) {
    toastError(t("common.error"), err);
  }
}

/** Determines which quit confirmation is needed, if any. */
export function resolveQuitConfirmation(): "none" | "activeTasks" | "keepalive" | "both" {
  const active = activeTasks().filter((x) => x.cancellation === "cancellable");
  const keepalive = (settings()?.autostartWslDistros ?? []).length > 0 && !(settings()?.suppressKeepaliveExitPrompt ?? false);
  if (active.length > 0 && keepalive) return "both";
  if (active.length > 0) return "activeTasks";
  if (keepalive) return "keepalive";
  return "none";
}
