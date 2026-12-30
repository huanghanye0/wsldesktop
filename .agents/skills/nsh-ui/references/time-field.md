<!-- Generated from docs/components/time-field.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# TimeField

## Usage

A time without a date, in a form or a settings row: an alarm, opening hours, a daily report's hour, a reminder, a
meeting's start on a day already chosen elsewhere.

## When not to use

| Need | Use instead |
|---|---|
| A date, or a date and its time | [DatePicker](date-picker.md) (`timePrecision` adds the time row) |
| A duration (1 h 30 min), a countdown | `nsh/base`'s `NumberInput`, or an [Input](input.md) with the app's own checks |
| A time from a short fixed list (every half hour) | [Select](select.md) |
| The system's own wheel or clock face | `nsh/mobile`'s `DateTimePicker` |

## API

### Props

| TSX | Rust (field / setter) | Type | Default | Notes |
|---|---|---|---|---|
| `value` | `value` | `string \| null` / `Prop<Option<TimeOfDay>>` | — | The time (controlled), `"HH:MM"` or `"HH:MM:SS"`, 24-hour: the app owns it and sets it in `onChange`. Left out, the field keeps its own. `nsh/base`'s |
| `defaultValue` | `default_value` | `string` / `TimeOfDay` | `"00:00"` | The time at first, while `value` is not set. `nsh/base`'s |
| `min` | `min` | `string \| null` / `Option<TimeOfDay>` | — | The earliest time: a step that would go before it lands on it, a typed time before it is held to it. Ignored with a `max` earlier than it. `nsh/base`'s |
| `max` | `max` | `string \| null` / `Option<TimeOfDay>` | — | The latest time, as `min` from above. `nsh/base`'s |
| `precision` | `precision` | `"minute" \| "second"` / `TimePrecision` | `"minute"` | The smallest unit it edits: `09:30` or `09:30:15`. `nsh/base`'s |
| `hourCycle` | `hour_cycle` | `"h23" \| "h12" \| null` / `Option<HourCycle>` | the user's | How it counts the hours: `"h23"` 00 to 23, `"h12"` 12 to 11 with an AM / PM segment; left out, `localeSettings()`'s (12-hour where the user's is), as DatePicker's |
| `size` | `size` | `"xs" \| "sm" \| "md" \| "lg"` / `Size` | `"md"` | Height, text and padding, as Input's: [Variants and sizes](https://github.com/native-shell/nsh-ui/blob/main/docs/components/time-field.md#variants-and-sizes) |
| `disabled` | `disabled` | `boolean` | `false` | No focus and no editing, at `opacity-disabled`; or'ed with an enclosing `Field`'s or `FieldSet`'s |
| `invalid` | `invalid` | `boolean` | `false` | The app's checks reject the time: a destructive edge, and the `input-ring-invalid` ring while focused; or'ed with an enclosing `Field`'s |
| `accessibilityLabel` | `accessibility_label` | `string \| null` | "Time" | What screen readers call the field, on the native field inside; the library's `time` label (translatable) when left out |
| `accessibilityDescribedBy` | `accessibility_described_by` | `ViewRef \| null` / `Option<ElementTarget>` | — | The element whose text describes the field (its help or error line), on the native field inside, not the root; over an enclosing `Field`'s description or error. `nsh/base`'s |
| `segmentClass` / `segmentStyle` | `segment_class` / `segment_style` | | | Each segment (hours, minutes, seconds, AM / PM), over the library's classes: `focus:` on the edited one while the field has the focus, `disabled:` with the field |
| `separatorClass` / `separatorStyle` | `separator_class` / `separator_style` | | | Each `:` between the numbers, over the library's classes |
| `class` | `class` | `string` | — | The field's Tailwind classes (the root), merged last, over the field look's: a width, a height, a fill, `ring-inset` |
| `style` | `style` | `Style` | — | The field's inline style, over the field look and its shadow |

`TimeOfDay`, `TimePrecision` and `HourCycle` are `nsh/base`'s, the types [DatePicker](date-picker.md) already exports
(one type per value, api-design.md X4).

### Events

| TSX | Rust (`TimeFieldEvent` variant / setter) | Data | Notes |
|---|---|---|---|
| `onChange` | `Change(TimeOfDay)` / `.on_change(move \|value: &TimeOfDay\| ..)` | `{ value }` | The user changed the time (a digit, a step, AM / PM, a reset, a typed time held to `min` / `max` as the field is left): `"HH:MM"`, or `"HH:MM:SS"` with seconds, 24-hour. A `value` the app sets is never reported. `nsh/base`'s |

No `onFocus` / `onBlur`: `nsh/base`'s field does not report them.

### Ref

None: `nsh/base`'s `TimeField` has no methods, and the native field inside cannot be reached from outside it (NSH
gaps 1). A `Label`'s or `FieldLabel`'s press does not focus it; a press on the field itself does.

### Parts

| Part | Class / Style | What it is |
|---|---|---|
| root | `class` / `style` | The field: the edge, fill, padding and text, a row of the segments |
| `segment` | `segmentClass` / `segmentStyle` | Each of the hours, minutes, seconds and AM / PM |
| `separator` | `separatorClass` / `separatorStyle` | Each `:` between the numbers |

What the app overrides, and with what:

| Look | `class` / `<part>Class` | `style` / `<part>Style` |
|---|---|---|
| The root's height, padding, corners, edge (width, color, and the focus, invalid and disabled states), fill, text color and size, line height, ring, transition | yes | yes |
| The root's shadow | no: an inline style (conventions.md, "Drawing") | yes (`boxShadow`) |
| A segment's padding, corners, tabular figures, the edited one's highlight | yes (`segmentClass`; `focus:` for the highlight) | yes, but a state's look only through the class |
| A segment's text color and size | yes, on the root (`class`, which the segments inherit) or `segmentClass` | yes |
| The `:`'s color | yes (`separatorClass`) | yes |
| The native field under the segments (transparent, no caret) | no | no: `nsh/base`'s, with no class or style of its own (NSH gaps 5) |

## Examples

TSX:

```tsx
import { signal } from "nsh";
import { Field, FieldDescription, FieldError, FieldLabel, TimeField } from "nsh-ui";

const alarm = signal("07:30");

<TimeField value={alarm()} onChange={({ value }) => alarm.set(value)} accessibilityLabel="Alarm" />

// Seconds, 24-hour whatever the user's settings, small.
<TimeField size="sm" precision="second" hourCycle="h23" defaultValue="00:05:00" accessibilityLabel="Interval" />

// Opening hours within the day, in a Field: its error describes it and makes it invalid.
const opens = signal("09:00");
<Field invalid={opens() < "08:00"}>
  <FieldLabel>Opens at</FieldLabel>
  <TimeField
    value={opens()}
    min="06:00"
    max="12:00"
    onChange={({ value }) => opens.set(value)}
    accessibilityLabel="Opens at"
  />
  <FieldDescription>Between 6 and 12 in the morning.</FieldDescription>
  <FieldError>Not before 8.</FieldError>
</Field>
```

Rust:

```rust
use nsh_ui::{HourCycle, Size, TimeOfDay, TimePrecision, chrono::NaiveTime, time_field};

let alarm = signal(TimeOfDay(NaiveTime::from_hms_opt(7, 30, 0).unwrap()));

time_field()
    .value(move || Some(alarm.get()))
    .on_change(move |value: &TimeOfDay| alarm.set(*value))
    .accessibility_label("Alarm");

time_field()
    .size(Size::Sm)
    .precision(TimePrecision::Second)
    .hour_cycle(Some(HourCycle::H23))
    .accessibility_label("Interval");
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `time-field-segment-focus`, `time-field-segment-focus-foreground`.

## Full spec

[docs/components/time-field.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/time-field.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
