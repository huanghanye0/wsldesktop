// Form compositions: SettingsRow, FormField, and DialogBody built on nsh base and nsh-ui primitives.
import { Scroll, Text, View, type JSX } from "nsh";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldError,
  FieldLabel,
} from "nsh-ui";

/** Props for {@link SettingsRow}. */
export interface SettingsRowProps {
  label: string;
  description?: string;
  control: JSX.Element;
  disabled?: boolean;
  class?: string;
}

/** Horizontal settings row: label + description beside a control. */
export function SettingsRow(props: SettingsRowProps) {
  return (
    <Field
      orientation="horizontal"
      disabled={props.disabled ?? false}
      class={`py-3 ${props.class ?? ""}`}
    >
      <FieldContent>
        <FieldLabel>
          <Text class="text-sm font-medium text-foreground">{props.label}</Text>
        </FieldLabel>
        <If when={props.description}>
          <FieldDescription>
            <Text class="text-xs text-muted-foreground">{props.description ?? ""}</Text>
          </FieldDescription>
        </If>
      </FieldContent>
      <View class="shrink-0">{props.control}</View>
    </Field>
  );
}

/** Props for {@link FormField}. */
export interface FormFieldProps {
  label: string;
  description?: string;
  error?: string | null;
  required?: boolean;
  children: JSX.Element;
  class?: string;
}

/** Vertical form field with label, control, description, and inline error. */
export function FormField(props: FormFieldProps) {
  return (
    <Field invalid={!!props.error} class={props.class ?? ""}>
      <FieldLabel>
        <Text class="text-sm font-medium text-foreground">
          {props.label}
          {props.required ? " *" : ""}
        </Text>
      </FieldLabel>
      {props.children}
      <If when={props.description}>
        <FieldDescription>
          <Text class="text-xs text-muted-foreground">{props.description ?? ""}</Text>
        </FieldDescription>
      </If>
      <If when={props.error}>
        <FieldError>
          <Text class="text-xs text-destructive">{props.error ?? ""}</Text>
        </FieldError>
      </If>
    </Field>
  );
}

/** Props for {@link DialogBody}. */
export interface DialogBodyProps {
  children: JSX.Element;
  class?: string;
  testID?: string;
}

/**
 * Scrollable dialog body: fills the room left between the header and footer and scrolls vertically
 * when fields overflow the window height, keeping the footer buttons on screen.
 */
export function DialogBody(props: DialogBodyProps) {
  return (
    <Scroll testID={props.testID} class={`flex-auto min-h-0 ${props.class ?? ""}`} contentClass="gap-3 py-2">
      {props.children}
    </Scroll>
  );
}
