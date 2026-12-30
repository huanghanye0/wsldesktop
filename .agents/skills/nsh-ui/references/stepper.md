<!-- Generated from docs/components/stepper.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Stepper

## Usage

- A flow in a few steps on one page or in a dialog: a sign-up, a checkout, an import, a setup wizard. The app shows
  the current step's content below (or beside) the stepper and moves `step` with its own Back / Next buttons.
- A progress summary that is read rather than used: an order's shipping stages, a review's stages.
- Search terms: stepper, steps, wizard, progress steps, step indicator, multi-step form, checkout steps, timeline of
  steps.

## When not to use

| Need | Use instead |
|---|---|
| Switching between views the user may visit in any order | [Tabs](tabs.md) |
| The pages of a long list | [Pagination](pagination.md) |
| How much of a task is done, as a share | [Progress](progress.md) |
| A history of events with dates (an activity feed) | A list of the app's own |
| Moving between pages of the app (a breadcrumb) | Links in a row |

## API

| Component | TSX | Rust | Takes | Description |
|---|---|---|---|---|
| `Stepper` | `<Stepper>` | `stepper()` | The props below, `children`, `class`, `style` | The row (or column) of steps |
| `StepperItem` | `<StepperItem>` | `stepper_item()` | The props below, `children`, `class`, `style` | One step: its indicator, label, description and the connector to the next |

### `Stepper`'s props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `step` | `step` | `number` | — | The current step, from 1 (controlled: the app sets it, in its Next / Back buttons and in `onChange`). The steps below it are done; one past the last step shows every step done |
| `orientation` | `orientation` | `"horizontal"` \| `"vertical"` (`Axis`) | `"horizontal"` | The steps in a row, or in a column (a narrow window, a side panel, steps with long descriptions). It may change while shown: a stepper turns to a column in a narrow window |
| `selectable` | `selectable` | `boolean` | `false` | The done steps can be pressed (and focused) to go back to them, reported by `onChange`; the current step is focusable too, the upcoming ones never. Left out, no step takes a press or the focus |
| `children` | `.child(..)` | `StepperItem`s | — | The steps, in their order |
| `class` / `style` | `class` / `style` | | | The root: as wide as its parent (`w-full`, a class the app's `class` goes over) |

`accessibilityLabel` and the other host props reach the root (R1): name the flow ("Checkout steps").

### `Stepper`'s events

| TSX | Rust (`StepperEvent`) | Payload | When |
|---|---|---|---|
| `onChange` | `Change(u32)` | `{ step }` | The user pressed a done step of a `selectable` stepper: the step to go back to, which the app makes `step` (or not, to refuse it). Never for the current or an upcoming step, never for the app's own `step` changes (E6) |

### `StepperItem`'s props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `step` | `step` | `number` | — | Its number: the steps of a stepper are 1 to n, each once, in order. Shown in its indicator and compared with the stepper's `step`; the highest is the count screen readers hear and the last step |
| `icon` | `icon` | `IconName \| null` | — | An icon in place of its number while it is current or upcoming (the library's names: `"user"`, `"settings"`, …); a done step shows a check and an `invalid` one a cross either way |
| `description` | `description` | `string \| null` | — | A line under its label (what the step asks, a summary of what was entered) |
| `invalid` | `invalid` | `boolean` | `false` | The step has an error (the app's checks of its fields failed): a cross in the destructive color, announced as invalid |
| `indicatorClass` / `indicatorStyle` | `indicator_class` / `indicator_style` | `string` / `StyleProp<ViewStyle>` | — | The `indicator` part: the circle with the number or the icon |
| `labelClass` / `labelStyle` | `label_class` / `label_style` | `string` / `StyleProp<TextStyle>` | — | The `label` part: the text a string child is in |
| `descriptionClass` / `descriptionStyle` | `description_class` / `description_style` | `string` / `StyleProp<TextStyle>` | — | The `description` part |
| `children` | `.child(..)` | string, elements | — | Its label: a string (or a `Text`) in the `label` part; any other element placed as it is |
| `class` / `style` | `class` / `style` | | | The root: the trigger and the connector |

No events of its own: a press is the stepper's `onChange`. No ref.

### Parts

| Part | Element | Styled by |
|---|---|---|
| root | `StepperItem`'s view: the trigger and the connector | `class` / `style` |
| `indicator` | The circle: the number, the icon, the check or the cross | `indicatorClass` / `indicatorStyle` |
| `label` | The text a string child is in | `labelClass` / `labelStyle` |
| `description` | The text of `description` | `descriptionClass` / `descriptionStyle` |

The connector has no part of its own: its color and width are tokens (`stepper-connector`, `stepper-done-connector`,
`stepper-connector-width`), which a `ThemeScope` sets for one stepper.

## Examples

TSX:

```tsx
import { signal, Text, View } from "nsh";
import { Button, Stepper, StepperItem } from "nsh-ui";

const step = signal(2);

<Stepper step={step()} selectable onChange={({ step: to }) => step.set(to)} accessibilityLabel="Checkout steps">
  <StepperItem step={1} description="Your details">Account</StepperItem>
  <StepperItem step={2} description="Where to send it">Shipping</StepperItem>
  <StepperItem step={3} description="How to pay">Payment</StepperItem>
</Stepper>

<View class="flex-row justify-end gap-2">
  <Button variant="outline" disabled={step() === 1} onPress={() => step.set(step() - 1)}>Back</Button>
  <Button onPress={() => step.set(step() + 1)}>{step() === 3 ? "Place order" : "Next"}</Button>
</View>

// A column with icons, the second step failing its checks.
<Stepper step={3} orientation="vertical" accessibilityLabel="Import">
  <StepperItem step={1} icon="download">Upload</StepperItem>
  <StepperItem step={2} icon="settings" invalid description="3 rows have no email">Map columns</StepperItem>
  <StepperItem step={3} icon="circle-check">Review</StepperItem>
</Stepper>
```

Rust:

```rust
use nsh_core::prelude::*;
use nsh_ui::{stepper, stepper_item};

let step = signal(2u32);

stepper()
    .step(move || step.get())
    .selectable(true)
    .on_change(move |to: &u32| step.set(*to))
    .accessibility_label("Checkout steps")
    .child(stepper_item().step(1).description(Some("Your details".into())).child("Account"))
    .child(stepper_item().step(2).description(Some("Where to send it".into())).child("Shipping"))
    .child(stepper_item().step(3).description(Some("How to pay".into())).child("Payment"))
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `stepper-indicator-size`, `stepper-indicator`, `stepper-indicator-border`, `stepper-indicator-border-width`, `stepper-indicator-foreground`, `stepper-current-indicator`, `stepper-current-indicator-border`, `stepper-current-indicator-border-width`, `stepper-current-indicator-foreground`, `stepper-done-indicator`, `stepper-done-indicator-border`, `stepper-done-indicator-foreground`, `stepper-done-indicator-hover`, `stepper-indicator-invalid`, `stepper-indicator-invalid-foreground`, `stepper-connector`, `stepper-done-connector`, `stepper-connector-width`, `stepper-gap`, `stepper-item-gap`, `stepper-label-foreground`, `stepper-description-foreground`, `stepper-ring`.

## Full spec

[docs/components/stepper.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/stepper.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
