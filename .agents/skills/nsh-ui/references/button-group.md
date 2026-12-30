<!-- Generated from docs/components/button-group.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# ButtonGroup

## Usage

- Related actions side by side as one control: Undo / Redo, Previous / Next, zoom out / 100% / zoom in, Archive /
  Report / Snooze.
- A split button: the main action and a chevron that opens a [DropdownMenu](dropdown-menu.md) of the other ones (Save
  ▾: Save as, Save a copy).
- A field and its action: a search field and its Search button, a URL and Copy, an amount and its currency `Select`.
- A `Select` beside the buttons it goes with (a sort order and its direction), or a label before it ("Sort by").
- A column of actions (`orientation="vertical"`), each as wide as the widest.
- Search terms: button group, split button, segmented buttons (actions), joined buttons, attached buttons, input with
  button, input addon button, combo button, menu button with default action, toolbar group.

## When not to use

| Need | Use instead |
|---|---|
| One option of a few, or several on or off (alignment, view mode, bold / italic) | [ToggleGroup](toggle-group.md): the items hold a value and the arrow keys move between them |
| Icons, words or small buttons inside one field's edge (a search icon, a clear "×", `https://`) | [InputGroup](input-group.md) |
| A row of separate buttons, each with its own corners (a dialog's footer) | A row (`flex-row gap-2`) of `Button`s |
| A toolbar: one Tab stop whose arrow keys move between its buttons | `nsh/base`'s `Toolbar` |
| The bulk actions of a selection | [SelectionBar](selection-bar.md) |

## API

### Components

| Component | TSX | Rust | What it is |
|---|---|---|---|
| `ButtonGroup` | `<ButtonGroup>` | `button_group()` | The row (or column) and its `group` role |
| `ButtonGroupSeparator` | `<ButtonGroupSeparator>` | `button_group_separator()` | A line between two items |
| `ButtonGroupText` | `<ButtonGroupText>` | `button_group_text()` | Words in a box joined to the items beside it |

### `ButtonGroup`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `orientation` | `orientation` | `"horizontal"` \| `"vertical"` (`nsh_core::geometry::Axis`) | `"horizontal"` | Which way the items run: a row, or a column as wide as its widest item (each item stretched to it) |
| `children` | `.child(..)` | elements | — | The items, direct children: `Button`, `DropdownMenu` with a `Button` trigger, `Input`, `Select`, `ButtonGroupText`, `ButtonGroupSeparator` |
| `accessibilityLabel` | `accessibility_label` | `string` | — | A host prop (api-design.md R1): what screen readers call the group ("Text formatting", "Pagination") |
| `class` / `style` | `class` / `style` | | | The root, merged last: a width (`w-80`, `w-full`) for a field in it to grow |

No events, no `size` and no `variant`: each item keeps its own, so a group can mix an `outline` field and a `default`
button; give the items of a group one `size` so they are one height. No `disabled`: disable the items.

### `ButtonGroupSeparator`

No props of its own; `class` / `style` reach the line. It runs across the group: a vertical line in a row, a
horizontal one in a column, as long as the group is thick (`self-stretch`).

### `ButtonGroupText`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `size` | `size` | `Size` | `"md"` | Its height, text, icon and padding, as a `Button` of the same size |
| `labelClass` / `labelStyle` | `label_class` / `label_style` | | | The text part each string child sits in |
| `children` | `.child(..)` | string, elements | — | A few words, an `Icon` before or after them |
| `class` / `style` | `class` / `style` | | | The box, merged last |

No events: it is not pressed or focused.

### Parts

| Part | What | Customize with |
|---|---|---|
| root | `ButtonGroup`'s row or column | `ButtonGroup`'s `class` / `style` |
| separator | `ButtonGroupSeparator`'s line | its `class` / `style` |
| text | `ButtonGroupText`'s box | its `class` / `style` |
| `label` | A text wrapping each string child of `ButtonGroupText` | `labelClass` / `labelStyle` |

The items are the app's components, styled by their own props.

## Examples

TSX:

```tsx
import { Icon } from "nsh-icon";
import { ChevronDown, ChevronLeft, ChevronRight, Search } from "nsh-icon-lucide";
import {
  Button,
  ButtonGroup,
  ButtonGroupSeparator,
  ButtonGroupText,
  DropdownMenu,
  DropdownMenuItem,
  Input,
  Select,
} from "nsh-ui";

// Related actions.
<ButtonGroup accessibilityLabel="Pagination">
  <Button variant="outline" iconOnly accessibilityLabel="Previous"><Icon icon={ChevronLeft} /></Button>
  <ButtonGroupText>3 of 12</ButtonGroupText>
  <Button variant="outline" iconOnly accessibilityLabel="Next"><Icon icon={ChevronRight} /></Button>
</ButtonGroup>

// A split button: a separator between the two fills.
<ButtonGroup accessibilityLabel="Save">
  <Button onPress={save}>Save</Button>
  <ButtonGroupSeparator />
  <DropdownMenu align="end" trigger={<Button iconOnly accessibilityLabel="More save options"><Icon icon={ChevronDown} /></Button>}>
    <DropdownMenuItem onSelect={saveAs}>Save as…</DropdownMenuItem>
    <DropdownMenuItem onSelect={saveCopy}>Save a copy</DropdownMenuItem>
  </DropdownMenu>
</ButtonGroup>

// A field and its action, as wide as the page allows.
<ButtonGroup class="w-full max-w-80" accessibilityLabel="Search">
  <Input placeholder="Search…" accessibilityLabel="Search" />
  <Button variant="outline" iconOnly accessibilityLabel="Search"><Icon icon={Search} /></Button>
</ButtonGroup>

// A label, a select and a button.
<ButtonGroup accessibilityLabel="Sort">
  <ButtonGroupText>Sort by</ButtonGroupText>
  <Select items={orders} value={order()} onChange={({ value }) => order.set(value)} accessibilityLabel="Sort by" />
  <Button variant="outline" onPress={apply}>Apply</Button>
</ButtonGroup>

// A column.
<ButtonGroup orientation="vertical" accessibilityLabel="Zoom">
  <Button variant="outline" iconOnly icon="plus" accessibilityLabel="Zoom in" />
  <Button variant="outline" iconOnly icon="minus" accessibilityLabel="Zoom out" />
</ButtonGroup>
```

Rust:

```rust
use nsh_core::prelude::*;
use nsh_ui::{
    ButtonVariant, IconName, button, button_group, button_group_separator, dropdown_menu,
    dropdown_menu_item,
};

button_group()
    .accessibility_label("Save")
    .child(button().on_press(move |_: &_| save()).child("Save"))
    .child(button_group_separator())
    .child(
        dropdown_menu()
            .trigger(
                button()
                    .icon_only(true)
                    .icon(IconName::ChevronDown)
                    .accessibility_label("More save options"),
            )
            .child(dropdown_menu_item().on_select(move || save_as()).child("Save as…")),
    )
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `button-group-text`, `button-group-text-foreground`, `button-group-separator`.

## Full spec

[docs/components/button-group.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/button-group.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
