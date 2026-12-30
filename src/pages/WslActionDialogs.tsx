// WslActionDialogs: export, clone, move, compact, unregister, shutdown, simple confirm.
import { effect, Scroll, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import { FileDialog } from "nsh/desktop";
import type { MoveSpacePlan } from "wsldesktop-native";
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
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  Select,
} from "nsh-ui";
import { backend, wsl } from "../store/appStore";
import { FormField, DialogBody } from "../ui/Form";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { formatError } from "../lib/errors";
import { formatBytes } from "../lib/format";
import { validateDistroName } from "../lib/validation";
import { toastError, toastInfo } from "../ui/Toast";

interface BaseDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/** Props for {@link ExportDialog}. */
export interface ExportDialogProps extends BaseDialogProps {
  distroName: string;
}

/** Export distribution to vhd/tar/tar.gz. */
export function ExportDialog(props: ExportDialogProps) {
  const format = signal("tar");
  const destination = signal("");
  const error = signal<string | null>(null);

  const pickDestination = async () => {
    const ext = format() === "vhd" ? "vhdx" : format() === "tarGz" ? "tar.gz" : "tar";
    const path = await FileDialog.saveFile({
      title: t("wsl.export_title"),
      fileName: `${props.distroName}.${ext}`,
      filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
    });
    if (path) destination.set(path);
  };

  const submit = () => {
    if (!destination().trim()) {
      error.set(t("wsl.export_destination"));
      return;
    }
    error.set(null);
    try {
      backend.wslAction({
        kind: "export",
        name: props.distroName,
        format: format(),
        location: destination().trim(),
      });
      toastInfo(t("wsl.action_submitted"));
      props.onOpenChange(false);
    } catch (err) {
      error.set(formatError(err));
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[520px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wsl.export_title")}</Text>
          </DialogTitle>
          <DialogDescription>
            <Text class="text-sm text-muted-foreground">{props.distroName}</Text>
          </DialogDescription>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("wsl.export_format")}>
            <Select
              size="sm"
              items={[
                { value: "tar", title: "Tar" },
                { value: "tarGz", title: "Tar.gz" },
                { value: "vhd", title: "VHDX" },
              ]}
              value={format()}
              accessibilityLabel={t("wsl.export_format")}
              onChange={({ value }) => {
                if (value) format.set(value);
              }}
            />
          </FormField>
          <FormField label={t("wsl.export_destination")} required>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input
                  size="sm"
                  value={destination()}
                  accessibilityLabel={t("wsl.export_destination")}
                  onChange={({ value }) => destination.set(value)}
                />
              </View>
              <Button variant="outline" size="sm" onPress={() => void pickDestination()}>
                <Text>{t("common.browse")}</Text>
              </Button>
            </View>
          </FormField>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button variant="default" onPress={submit}>
            <Text>{t("common.export")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link CloneDialog}. */
export interface CloneDialogProps extends BaseDialogProps {
  distroName: string;
}

/** Clone a distribution to a new name and empty directory. */
export function CloneDialog(props: CloneDialogProps) {
  const newName = signal("");
  const targetDir = signal("");
  const error = signal<string | null>(null);

  const pickDir = async () => {
    const dir = await FileDialog.openFolder({ title: t("wsl.clone_target_dir") });
    if (dir) targetDir.set(dir);
  };

  const submit = () => {
    const nameErr = validateDistroName(newName().trim());
    if (nameErr) {
      error.set(nameErr);
      return;
    }
    if (!targetDir().trim()) {
      error.set(t("wsl.clone_target_dir"));
      return;
    }
    error.set(null);
    try {
      backend.wslAction({
        kind: "clone",
        name: props.distroName,
        targetName: newName().trim(),
        location: targetDir().trim(),
      });
      toastInfo(t("wsl.action_submitted"));
      props.onOpenChange(false);
    } catch (err) {
      error.set(formatError(err));
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[520px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wsl.clone_title")}</Text>
          </DialogTitle>
          <DialogDescription>
            <Text class="text-sm text-muted-foreground">{props.distroName}</Text>
          </DialogDescription>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("wsl.clone_new_name")} required>
            <Input
              size="sm"
              value={newName()}
              accessibilityLabel={t("wsl.clone_new_name")}
              onChange={({ value }) => newName.set(value)}
            />
          </FormField>
          <FormField label={t("wsl.clone_target_dir")} required>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input
                  size="sm"
                  value={targetDir()}
                  accessibilityLabel={t("wsl.clone_target_dir")}
                  onChange={({ value }) => targetDir.set(value)}
                />
              </View>
              <Button variant="outline" size="sm" onPress={() => void pickDir()}>
                <Text>{t("common.browse")}</Text>
              </Button>
            </View>
          </FormField>
          <Text class="text-xs text-muted-foreground">{t("wsl.clone_note")}</Text>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button variant="default" onPress={submit}>
            <Text>{t("wsl.action_clone")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link MoveDialog}. */
export interface MoveDialogProps extends BaseDialogProps {
  distroName: string;
}

/** Move/migrate a distribution with native or export-import strategy. */
export function MoveDialog(props: MoveDialogProps) {
  const targetDir = signal("");
  const stagingDir = signal("");
  const error = signal<string | null>(null);
  const plan = signal<MoveSpacePlan | null>(null);

  effect(() => {
    const open = props.open;
    const target = targetDir().trim();
    const staging = stagingDir().trim();
    if (!open || !target) {
      untracked(() => plan.set(null));
      return;
    }
    let disposed = false;
    void backend
      .planMove(props.distroName, target, staging || null)
      .then((next) => {
        if (!disposed) plan.set(next);
      })
      .catch(() => {
        if (!disposed) plan.set(null);
      });
    return () => {
      disposed = true;
    };
  });

  const pickTarget = async () => {
    const dir = await FileDialog.openFolder({ title: t("wsl.move_target_dir") });
    if (dir) targetDir.set(dir);
  };
  const pickStaging = async () => {
    const dir = await FileDialog.openFolder({ title: t("wsl.move_staging_dir") });
    if (dir) stagingDir.set(dir);
  };

  const submit = () => {
    if (!targetDir().trim()) {
      error.set(t("wsl.move_target_dir"));
      return;
    }
    if (plan() && !plan()?.sufficient) {
      error.set(t("wsl.move_space_insufficient"));
      return;
    }
    error.set(null);
    try {
      backend.wslAction({
        kind: "move",
        name: props.distroName,
        location: targetDir().trim(),
        stagingDir: stagingDir().trim() || null,
      });
      toastInfo(t("wsl.action_submitted"));
      props.onOpenChange(false);
    } catch (err) {
      error.set(formatError(err));
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[520px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wsl.move_title")}</Text>
          </DialogTitle>
          <DialogDescription>
            <Text class="text-sm text-muted-foreground">{props.distroName}</Text>
          </DialogDescription>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("wsl.move_target_dir")} required>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input
                  size="sm"
                  value={targetDir()}
                  accessibilityLabel={t("wsl.move_target_dir")}
                  onChange={({ value }) => targetDir.set(value)}
                />
              </View>
              <Button variant="outline" size="sm" onPress={() => void pickTarget()}>
                <Text>{t("common.browse")}</Text>
              </Button>
            </View>
          </FormField>
          <FormField label={t("wsl.move_staging_dir")}>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input
                  size="sm"
                  value={stagingDir()}
                  accessibilityLabel={t("wsl.move_staging_dir")}
                  onChange={({ value }) => stagingDir.set(value)}
                />
              </View>
              <Button variant="outline" size="sm" onPress={() => void pickStaging()}>
                <Text>{t("common.browse")}</Text>
              </Button>
            </View>
          </FormField>
          <View class="gap-1 rounded-lg border border-border-subtle p-3">
            <Text class="text-xs text-muted-foreground">{t("wsl.move_strategy_native")}</Text>
            <Text class="text-xs text-muted-foreground">{t("wsl.move_strategy_export")}</Text>
            <If when={plan()}>
              <Text class="text-xs text-muted-foreground">
                {plan()?.strategy === "native"
                  ? t("wsl.move_plan_native")
                  : t("wsl.move_space_plan", {
                    need: formatBytes(plan()?.targetNeededBytes ?? 0),
                    free: formatBytes(plan()?.freeBytes ?? 0),
                  })}
              </Text>
              <If when={(plan()?.stagingNeededBytes ?? 0) > 0}>
                <Text class="text-xs text-muted-foreground">
                  {t("wsl.move_space_staging", {
                    need: formatBytes(plan()?.stagingNeededBytes ?? 0),
                  })}
                </Text>
              </If>
              <If when={!plan()?.sufficient}>
                <Text class="text-xs text-destructive">{t("wsl.move_space_insufficient")}</Text>
              </If>
            </If>
          </View>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            disabled={(plan()?.sufficient ?? true) === false}
            onPress={submit}
          >
            <Text>{t("wsl.action_move")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link CompactDialog}. */
export interface CompactDialogProps extends BaseDialogProps {
  distroName: string;
}

/** Confirm compacting a distribution's VHDX. */
export function CompactDialog(props: CompactDialogProps) {
  return (
    <ConfirmDialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      title={t("wsl.compact_title")}
      description={`${props.distroName} — ${t("wsl.compact_desc")}`}
      extra={<Text class="text-xs text-muted-foreground">{t("wsl.compact_legacy_note")}</Text>}
      confirmLabel={t("wsl.action_compact")}
      onConfirm={() => {
        try {
          backend.wslAction({ kind: "compact", name: props.distroName });
          toastInfo(t("wsl.action_submitted"));
        } catch (err) {
          toastError(t("common.error"), err);
        }
        props.onOpenChange(false);
      }}
    />
  );
}

/** Props for {@link UnregisterDialog}. */
export interface UnregisterDialogProps extends BaseDialogProps {
  distroName: string;
}

/** Unregister confirmation requiring the exact distro name. */
export function UnregisterDialog(props: UnregisterDialogProps) {
  return (
    <ConfirmDialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      title={t("wsl.unregister_title")}
      description={t("wsl.unregister_desc", { name: props.distroName })}
      confirmLabel={t("wsl.action_unregister")}
      danger
      confirmText={props.distroName}
      confirmInputLabel={t("wsl.unregister_confirm_label")}
      onConfirm={() => {
        try {
          backend.wslAction({ kind: "unregister", name: props.distroName });
          toastInfo(t("wsl.action_submitted"));
        } catch (err) {
          toastError(t("common.error"), err);
        }
        props.onOpenChange(false);
      }}
    />
  );
}

/** Props for {@link ShutdownDialog}. */
export interface ShutdownDialogProps extends BaseDialogProps { }

/** Confirm shutting down all running WSL distros. */
export function ShutdownDialog(props: ShutdownDialogProps) {
  const running = () => (wsl()?.distros ?? []).filter((d) => d.state.toLowerCase() === "running");
  const names = () => running().map((d) => d.name).join(", ");
  return (
    <ConfirmDialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      title={t("wsl.shutdown_title")}
      description={t("wsl.shutdown_desc", { names: names() || "—" })}
      confirmLabel={t("wsl.action_shutdown_all")}
      danger
      onConfirm={() => {
        try {
          backend.wslAction({ kind: "shutdown" });
          toastInfo(t("wsl.action_submitted"));
        } catch (err) {
          toastError(t("common.error"), err);
        }
        props.onOpenChange(false);
      }}
    />
  );
}

/** Props for {@link SimpleConfirmDialog}. */
export interface SimpleConfirmDialogProps extends BaseDialogProps {
  title: string;
  description: string;
  confirmLabel: string;
  onConfirm: () => void;
}

/** Generic confirmation dialog. */
export function SimpleConfirmDialog(props: SimpleConfirmDialogProps) {
  return (
    <AlertDialog
      open={props.open}
      onOpenChange={({ open, reason }) => {
        if (!open && reason === "select") return;
        props.onOpenChange(open);
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            <Text class="text-base font-semibold text-foreground">{props.title}</Text>
          </AlertDialogTitle>
        </AlertDialogHeader>
        <Scroll class="flex-auto min-h-0" contentClass="gap-2">
          <AlertDialogDescription>
            <Text class="text-sm text-muted-foreground">{props.description}</Text>
          </AlertDialogDescription>
        </Scroll>
        <AlertDialogFooter>
          <AlertDialogCancel>
            <Text>{t("common.cancel")}</Text>
          </AlertDialogCancel>
          <AlertDialogAction
            onPress={() => {
              props.onConfirm();
              props.onOpenChange(false);
            }}
          >
            <Text>{props.confirmLabel}</Text>
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
