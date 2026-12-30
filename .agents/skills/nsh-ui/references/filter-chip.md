<!-- Generated from docs/components/filter-chip.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# FilterChip

## Usage

- The filters of a list or a table, each its own chip in a row above it: status, owner, created date, amount. The app
  shows the choices in the chip's popover and passes back the value in words.
- Search terms: filter chip, filter pill, filter button, filter bar, facet, query chip, token filter.

## When not to use

| Need | Use instead |
|---|---|
| An option on or off, with no value to pick (Only mine, Unread) | [Toggle](toggle.md) `variant="outline"` |
| One of a few views of a page (All, Open, Closed) | [Tabs](tabs.md), [ToggleGroup](toggle-group.md) |
| A value in a form, submitted with it | [Select](select.md), [Combobox](combobox.md), [DatePicker](date-picker.md) |
| A status mark that is not pressed | [Badge](badge.md) |
| An entered keyword with an "×" | A `Button` `size="xs"` with the icon at its end |

## API

### Props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `label` | `label` | `string` | `""` | The filter's name: "Status", "Created" |
| `valueText` | `value_text` | `string \| null` | — | The filter's value in words ("Approved", "3 selected", "Last 30 days"). Given: applied, shown after the label on the applied look; left out: not applied |
| `cleanable` | `cleanable` | `boolean` | `true` | An applied chip has a clear button (`onClear`) in its chevron's place |
| `size` | `size` | `Size` | `"md"` | Height, type, icons and padding together |
| `disabled` | `disabled` | `boolean` | `false` | No presses, no hover, at `opacity-disabled` |
| `accessibilityLabel` | `accessibility_label` | `string` | label and value | What screen readers say for the main button (R1) |
| `clearButtonAccessibilityLabel` | `clear_button_accessibility_label` | `string \| null` | translated "Clear" | The clear button's name, such as "Clear status" (A1, R3) |
| `class` / `style` | `class` / `style` | | | The root (the pill), merged last |
| `labelClass` / `labelStyle` | `label_class` / `label_style` | | | The `label` part |
| `valueClass` / `valueStyle` | `value_class` / `value_style` | | | The `value` part |
| `iconClass` / `iconStyle` | `icon_class` / `icon_style` | string / Style | — | The trailing icon (P2, P4) |
| `clearButtonClass` / `clearButtonStyle` | `clear_button_class` / `clear_button_style` | string / Style | — | The clear button (P2, P4) |

`valueText` is words, not a value: the filter's value is the app's, in its own types (a status, a date range), and
only the app knows how to say it ("3 selected", "Mar 1 – 31"). It is named after ARIA's `aria-valuetext`, the
words for a value. It is not `value`, which C1 pairs with `onChange`.

`cleanable` is `nsh/base`'s name for a combobox's clear button (A1), `true` by default as a part's visibility (D3).

### Events

| TSX | Rust | When |
|---|---|---|
| `onPress(e)` | `FilterChipEvent::Press(PressEvent)`; `.on_press(move \|e: &PressEvent\| ..)` | The main button was pressed, with [Button](button.md)'s `PressEvent`. In an overlay's `trigger` slot the press also opens or closes the overlay |
| `onClear` | `FilterChipEvent::Clear`; `.on_clear(..)` | The clear button was pressed: the app clears the filter and leaves out `valueText` |

The open state is the overlay's (`open` / `onOpenChange` on the `Popover` or `DropdownMenu`). The chip has none of
its own.

### Parts

| Part | What | Customize with |
|---|---|---|
| root | The pill: a row with the edge, the fill and the focus ring | `class` / `style` |
| `label` | The filter's name | `labelClass` / `labelStyle` |
| `value` | The value, while applied | `valueClass` / `valueStyle` |
| `icon` | The chevron or cross | `iconClass` / `iconStyle` |
| `clearButton` | The separate clear action | `clearButtonClass` / `clearButtonStyle` |

The chevron and cross use `filter-chip-icon-foreground`. An applied, cleanable chip keeps the clear button
in the tab order. Only its icon changes on hover or focus. Clearing from the keyboard returns focus to the
main button.

## Examples

```tsx
import { DropdownMenu, DropdownMenuItem, FilterChip, Popover } from "nsh-ui";

<View class="flex-row flex-wrap gap-2">
  <Popover align="start" trigger={<FilterChip label="Status" valueText={label(status)} onClear={() => setStatus(null)} />}>
    {/* a list of statuses */}
  </Popover>
  <DropdownMenu trigger={<FilterChip label="Owner" />}>
    <DropdownMenuItem onSelect={() => setOwner("me")}>Me</DropdownMenuItem>
  </DropdownMenu>
</View>;
```

```rust
use nsh_ui::*;

popover()
    .align(Align::Start)
    .trigger(
        filter_chip()
            .label("Status")
            .value_text(move || status.get().map(|s| SharedString::from(s.label())))
            .on_clear(move || status.set(None)),
    )
    .child(status_list());
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `filter-chip-radius`, `filter-chip-height-xs`, `filter-chip-height-sm`, `filter-chip-height-md`, `filter-chip-height-lg`, `filter-chip-padding-x-xs`, `filter-chip-padding-x-sm`, `filter-chip-padding-x-md`, `filter-chip-padding-x-lg`, `filter-chip-gap`, `filter-chip`, `filter-chip-border`, `filter-chip-foreground`, `filter-chip-hover`, `filter-chip-applied`, `filter-chip-applied-border`, `filter-chip-value-foreground`, `filter-chip-icon-foreground`, `filter-chip-border-focus`, `filter-chip-ring`.

## Full spec

[docs/components/filter-chip.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/filter-chip.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
