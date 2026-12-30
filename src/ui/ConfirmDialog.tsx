// ConfirmDialog: unified AlertDialog wrapper with optional typed-name confirmation and consent checkbox.
import { Scroll, Text, View, type JSX } from "nsh";
import { signal } from "nsh";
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
  Checkbox,
  Input,
} from "nsh-ui";
import { AppIcon, type AppIconName } from "./AppIcon";

/** Props for {@link ConfirmDialog}. */
export interface ConfirmDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
  icon?: AppIconName;
  /** When set, the confirm action requires typing this exact text. */
  confirmText?: string;
  confirmInputLabel?: string;
  /** Optional consent checkbox text. */
  consentLabel?: string;
  consentChecked?: boolean;
  onConsentChange?: (checked: boolean) => void;
  loading?: boolean;
  disabled?: boolean;
  extra?: JSX.Element;
  onConfirm: () => void | Promise<void>;
}

/** Confirmation alert dialog with optional typed-name and checkbox guards. */
export function ConfirmDialog(props: ConfirmDialogProps) {
  const typed = signal("");
  const internalConsent = signal(false);
  const consentValue = () => props.consentChecked ?? internalConsent();

  const resetInputs = () => {
    typed.set("");
    internalConsent.set(false);
  };

  const canConfirm = () =>
    !props.disabled &&
    !props.loading &&
    (!props.confirmText || typed() === props.confirmText) &&
    (!props.consentLabel || consentValue());
  const handleConfirm = () => {
    if (!canConfirm()) return;
    resetInputs();
    void props.onConfirm();
  };
  return (
    <AlertDialog
      open={props.open}
      onOpenChange={({ open, reason }) => {
        // An action press reports `select` before its own onPress runs; close here only for
        // cancel/dismiss so the confirm callback is never lost to an immediate unmount.
        if (!open && reason === "select") return;
        if (!open) resetInputs();
        props.onOpenChange(open);
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <View class="flex-row items-center gap-2">
            <If when={props.icon || props.danger}>
              <View
                class={`size-8 items-center justify-center rounded-lg ${props.danger ? "bg-destructive/10 text-destructive" : "bg-muted text-muted-foreground"
                  }`}
              >
                <AppIcon
                  name={props.icon ?? "triangleAlert"}
                  size={16}
                  class={props.danger ? "text-destructive" : "text-muted-foreground"}
                />
              </View>
            </If>
            <AlertDialogTitle>
              <Text class="text-base font-semibold text-foreground">{props.title}</Text>
            </AlertDialogTitle>
          </View>
        </AlertDialogHeader>
        {/* Scroll the body so long descriptions, typed-name guards, extras, and consent text never clip. */}
        <Scroll class="flex-auto min-h-0" contentClass="gap-3 py-1">
          <AlertDialogDescription>
            <Text class="text-sm text-muted-foreground">{props.description}</Text>
          </AlertDialogDescription>
          <If when={props.extra}>
            <View class="py-2">{props.extra}</View>
          </If>
          <If when={props.confirmText}>
            <View class="gap-1.5 py-2">
              <Text class="text-xs text-muted-foreground">
                {props.confirmInputLabel ?? t("wsl.unregister_confirm_label")}
              </Text>
              <Input
                value={typed()}
                placeholder={props.confirmText ?? ""}
                accessibilityLabel={props.confirmInputLabel ?? t("wsl.unregister_confirm_label")}
                onChange={({ value }) => typed.set(value)}
              />
            </View>
          </If>
          <If when={props.consentLabel}>
            <View class="py-2">
              <Checkbox
                checked={consentValue()}
                accessibilityLabel={props.consentLabel ?? ""}
                onChange={({ checked }) => {
                  if (props.onConsentChange) props.onConsentChange(checked);
                  else internalConsent.set(checked);
                }}
              >
                <Text class="text-sm text-foreground">{props.consentLabel ?? ""}</Text>
              </Checkbox>
            </View>
          </If>
        </Scroll>
        <AlertDialogFooter>
          <AlertDialogCancel disabled={props.loading}>
            <Text>{props.cancelLabel ?? t("common.cancel")}</Text>
          </AlertDialogCancel>
          <AlertDialogAction
            variant={props.danger ? "destructive" : "default"}
            disabled={!canConfirm()}
            loading={props.loading ?? false}
            onPress={handleConfirm}
          >
            <Text>{props.confirmLabel ?? t("common.confirm")}</Text>
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
