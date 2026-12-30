<!-- Generated from docs/components/number-input.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# NumberInput

## Usage

- A number the user types exactly or nudges by a step: a quantity in a cart (− 1 +), a font size, a timeout in
  seconds, a price with its currency, a percentage, a limit in a settings form.
- Search terms: number input, numeric input, number field, stepper, spin button, spinner, spinbox, quantity input,
  increment / decrement buttons, plus / minus buttons, numeric up-down.

## When not to use

| Need | Use instead |
|---|---|
| A value where the position matters more than the exact number (volume, zoom), a range | [Slider](slider.md) |
| Digits that are no quantity: a phone number, a card number, a postal code, an account number | An [Input](input.md) (`keyboardType`), whose text keeps leading zeros and spaces |
| A verification code, one character per cell | `nsh/base`'s `OtpInput` |
| A few named steps (small, medium, large) | [ToggleGroup](toggle-group.md), [Select](select.md) |
| A date or a time | [DatePicker](date-picker.md) |
| An icon, a button or a key hint around a number field beyond a prefix and a suffix | Not offered: an `InputGroup` holds the library's `Input` and `Textarea` only (Decisions 4) |

## API

### Props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `value` | `value` | `number \| null` / `Prop<Option<f64>>` | Uncontrolled | The value (controlled): a number, `null` for an empty field. The app sets the one `onChange` reports. The input is controlled from the first number given; until then it keeps its own value |
| `defaultValue` | `default_value` | `number \| null` / `Prop<Option<f64>>` | — (empty) | The first value while uncontrolled |
| `min` | `min` | `number \| null` / `Prop<Option<f64>>` | — | The smallest value: steps stop at it, a typed value below it is held to it when the field is left or Return pressed |
| `max` | `max` | `number \| null` / `Prop<Option<f64>>` | — | The largest value (one below `min` is `min`); as `min`, from above |
| `step` | `step` | `number` / `f64` | `1` | How far a button, Up / Down and a screen reader's increment go; Page Up / Down go ten steps |
| `size` | `size` | `Size` | `"md"` | The field's height, text, padding, buttons and icons, together: Input's sizes |
| `disabled` | `disabled` | `boolean` | `false` | No typing, steps or focus; dimmed. Or'ed with an enclosing `Field`'s or `FieldSet`'s |
| `readonly` | `readonly` | `boolean` | `false` | The number can be focused, selected and copied, not changed; the buttons are disabled |
| `invalid` | `invalid` | `boolean` | `false` | The app's checks reject the value: the field look's red edge, and its red ring while focused. Or'ed with an enclosing `Field`'s |
| `placeholder` | `placeholder` | `string` | — | Shown while the field is empty (the app's words) |
| `controlsRight` | `controls_right` | `boolean` | `number-input-controls` (0: `false`) | Both buttons in a column after the field, a chevron up over a chevron down, instead of a minus before it and a plus after it. Left out, the host's convention; given, it wins (Decisions 7). Read when made; a boolean as `nsh/base`'s (Decisions 5) |
| `prefix` | `prefix` | element (slot) | — | Before the number, inside the buttons: a currency sign, an icon. Muted, at the field's text and icon size |
| `suffix` | `suffix` | element (slot) | — | After the number, inside the buttons: a unit (`kg`, `%`, `px`). As `prefix` |
| `accessibilityLabel` | `accessibility_label` | `string` | — | What screen readers call the field. Set it even beside a visible label ([Input's G1](https://github.com/native-shell/nsh-ui/blob/main/docs/components/input.md#nsh-gaps)) |
| `class` / `style` | `class` / `style` | | | The root (the field's row): its width (`w-32`) and layout, merged last |
| `inputClass` / `inputStyle` | `input_class` / `input_style` | | | The text field: its alignment (`text-right`), its text; `inputStyle` takes `placeholderColor` |
| `decrementButtonClass` / `decrementButtonStyle` | `decrement_button_class` / `decrement_button_style` | | | The decrement button (`hover:`, `active:`, `disabled:` at `min`) |
| `incrementButtonClass` / `incrementButtonStyle` | `increment_button_class` / `increment_button_style` | | | The increment button (`disabled:` at `max`) |
| `controlsClass` / `controlsStyle` | `controls_class` / `controls_style` | | | The column of both buttons, with `controlsRight` |

### Events

| TSX | Rust (`NumberInputEvent`) | Payload | When |
|---|---|---|---|
| `onChange` | `Change(Option<f64>)` / `.on_change(move \|value: &Option<f64>\| ..)` | `{ value }` | The number changed: typing, a button, a key, a screen reader's step, a typed value held to `min` / `max` as the field is left. `null` while the field reads as no number (empty, `-`). While the user types it may be outside the range |
| `onSubmit` | `Submit(Option<f64>)` | `{ value }` | Return in the field: its value, held to `min` and `max` |
| `onFocus` | `Focus` | — | The field took the keyboard focus |
| `onBlur` | `Blur` | — | The field lost it (its value held to the range first) |

`nsh/base`'s events, forwarded with their names, payloads and timing.

### Ref

TSX: `ref={quantity}` gives a `NumberInputRef`; Rust: a `ComponentRef<NumberInput>`, whose `api::<NumberInputApi>()`
has the method. A [Label](label.md)'s `htmlFor` takes it (a signal, when the label comes first: Label's API).

| Method | Notes |
|---|---|
| `focus()` | Takes the keyboard focus into the field (showing the software keyboard): a form moving to a field it found invalid. Nothing while disabled |

### Parts

| Part | What | Customize with |
|---|---|---|
| root | The field: `nsh/base`'s row, with the field look | `class` / `style` |
| input | The text field | `inputClass` / `inputStyle` |
| decrementButton | The minus (the chevron down with `controlsRight`) | `decrementButtonClass` / `decrementButtonStyle` |
| incrementButton | The plus (the chevron up with `controlsRight`) | `incrementButtonClass` / `incrementButtonStyle` |
| controls | The column of both buttons (`controlsRight` only) | `controlsClass` / `controlsStyle` |

The prefix and suffix are the app's content, styled by the app; the library sets their text's color and size.

## Examples

TSX:

```tsx
import { signal, Text } from "nsh";
import { Field, FieldDescription, FieldLabel, NumberInput } from "nsh-ui";

function Quantity() {
  const quantity = signal<number | null>(1);
  return (
    <NumberInput
      class="w-32"
      value={quantity()}
      onChange={({ value }) => quantity.set(value)}
      min={1}
      max={99}
      accessibilityLabel="Quantity"
    />
  );
}

// A price with its currency, a field of a form
<Field>
  <FieldLabel>Price</FieldLabel>
  <NumberInput
    controlsRight
    defaultValue={9.99}
    step={0.01}
    min={0}
    prefix={<Text>$</Text>}
    accessibilityLabel="Price"
  />
  <FieldDescription>Charged per month.</FieldDescription>
</Field>

// A percentage, small; read-only; disabled
<NumberInput size="sm" defaultValue={50} min={0} max={100} step={5} suffix={<Text>%</Text>} />
<NumberInput readonly value={12} accessibilityLabel="Seats" />
<NumberInput disabled value={3} accessibilityLabel="Copies" />
```

A slot's content is an element.

Rust:

```rust
use nsh_core::prelude::*;
use nsh_ui::number_input;

fn quantity() -> impl IntoElement {
    let quantity = signal(Some(1.0));
    number_input()
        .app_class(Some("w-32".into()))
        .value(move || quantity.get())
        .on_change(move |value: &Option<f64>| quantity.set(*value))
        .min(1.0)
        .max(99.0)
        .accessibility_label("Quantity")
}

// A price, with the controls at the end
number_input()
    .controls_right(true)
    .default_value(9.99)
    .step(0.01)
    .min(0.0)
    .prefix(text("$"))
    .accessibility_label("Price")
```

`nsh/base` exports a `NumberInput` too; an app using both renames one
(`import { NumberInput as BaseNumberInput } from "nsh/base"`; in Rust, do not glob-import both `number_input`s).

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `number-input-icon-foreground`, `number-input-controls`.

## Full spec

[docs/components/number-input.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/number-input.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
