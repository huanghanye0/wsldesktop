<!-- Generated from docs/components/item.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Item

## Usage

- A settings row: an icon, what the setting is, a line about it, and a `Switch` or a `Button` at the end.
- A row of a list of people, files, devices or integrations: an avatar or an image, a name, a detail, and a button or
  a menu's trigger.
- A notice in a list ("Your profile has been verified", with "Review").
- A tile with an image across its top (`ItemHeader`) or a note below it (`ItemFooter`).
- Search terms: item, list item, list row, settings row, preference row, cell, list tile, media object, row with
  actions.

## When not to use

| Need | Use instead |
|---|---|
| A row the user presses or selects as a whole | A `Button` in `ItemActions`; rows with selection and keys: `Tree`, `DataTable`, `Select`, `Command` |
| Rows with columns, sorting or thousands of rows | `Table`, `DataTable` |
| A form control with its label, help and error | `Field` (its horizontal `FieldContent`, choice cards) |
| A surface with a title area, a body and a footer | `Card` |
| A notice that stands on its own in the page | `Alert` |
| Nothing to list yet | `Empty` |

## API

| Component | TSX | Rust | Takes | Description |
|---|---|---|---|---|
| `ItemGroup` | `<ItemGroup>` | `item_group()` | `children`, `class`, `style` | A column of items, announced as a list |
| `Item` | `<Item>` | `item()` | The props below, `children`, `class`, `style` | The row |
| `ItemMedia` | `<ItemMedia>` | `item_media()` | The prop below, `children`, `class`, `style` | An icon in a square, an image, or its content as is; decorative |
| `ItemContent` | `<ItemContent>` | `item_content()` | `children`, `class`, `style` | The title and the description |
| `ItemTitle` | `<ItemTitle>` | `item_title()` | Same | The title; string children are its words, elements (a badge) sit beside them |
| `ItemDescription` | `<ItemDescription>` | `item_description()` | Same | The description, cut after two lines; string children are wrapped in a text |
| `ItemActions` | `<ItemActions>` | `item_actions()` | Same | The actions at the end: buttons, a switch, a menu's trigger |
| `ItemHeader` | `<ItemHeader>` | `item_header()` | Same | A line across the top |
| `ItemFooter` | `<ItemFooter>` | `item_footer()` | Same | A line across the bottom |

### `Item`'s props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `variant` | `variant` | `"default"` \| `"outline"` \| `"muted"` (`ItemVariant`) | `"default"` | How it is drawn: `default` no edge and no fill; `outline` an edge; `muted` a faint fill (Variants) |
| `size` | `size` | `"xs"` \| `"sm"` \| `"md"` \| `"lg"` (`Size`) | `"md"` | Its padding, the gap between its parts, its text and its icons (Sizes) |
| `children` | `.child(..)` | element | | Its parts |
| `class` / `style` | `class` / `style` | | | The row |

### `ItemMedia`'s props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `variant` | `variant` | `"default"` \| `"icon"` \| `"image"` (`ItemMediaVariant`) | `"default"` | How the media is drawn: `default` its content as it is; `icon` an icon in a bordered, tinted square; `image` an image cut to a square (Variants) |
| `children` | `.child(..)` | element | | An `Icon`, an `Avatar`, an `Image` (with `class="size-full"`) |
| `class` / `style` | `class` / `style` | | | The media's box (the square with `icon` and `image`) |

No events, no controlled values, no ref. Every part is optional; the order is the children's order.

### Parts

| Part | Element | Styled by |
|---|---|---|
| root | The row | `class` / `style` |
| `ItemGroup`, `ItemMedia`, `ItemContent`, `ItemTitle`, `ItemDescription`, `ItemActions`, `ItemHeader`, `ItemFooter` | Components of their own | Their `class` / `style` |

## Examples

```tsx
import { signal } from "nsh";
import { Button, Icon, Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMedia, ItemTitle, Separator, Switch } from "nsh-ui";

const updates = signal(true);

<Item variant="outline">
  <ItemContent>
    <ItemTitle>Basic item</ItemTitle>
    <ItemDescription>A simple item with a title and a description.</ItemDescription>
  </ItemContent>
  <ItemActions>
    <Button variant="outline" size="sm">Action</Button>
  </ItemActions>
</Item>

// A settings list: an icon, the words, a switch.
<ItemGroup class="rounded-md border">
  <Item size="sm">
    <ItemMedia variant="icon">
      <Icon name="settings" />
    </ItemMedia>
    <ItemContent>
      <ItemTitle>Automatic updates</ItemTitle>
      <ItemDescription>Download and install updates when they are out.</ItemDescription>
    </ItemContent>
    <ItemActions>
      <Switch accessibilityLabel="Automatic updates" checked={updates()} onChange={({ checked }) => updates.set(checked)} />
    </ItemActions>
  </Item>
  <Separator />
  <Item size="sm">
    <ItemMedia variant="icon">
      <Icon name="eye" />
    </ItemMedia>
    <ItemContent>
      <ItemTitle>Show previews</ItemTitle>
    </ItemContent>
    <ItemActions>
      <Button variant="ghost" size="sm" icon="chevron-right" iconOnly accessibilityLabel="Show previews" />
    </ItemActions>
  </Item>
</ItemGroup>
```

```rust
use nsh_ui::{
    ButtonVariant, IconName, ItemMediaVariant, ItemVariant, Size, button, icon, item, item_actions, item_content,
    item_description, item_media, item_title,
};

item()
    .variant(ItemVariant::Outline)
    .child(item_media().variant(ItemMediaVariant::Icon).child(icon().name(IconName::User)))
    .child(
        item_content()
            .child(item_title().child("Profile verified"))
            .child(item_description().child("Your profile has been verified.")),
    )
    .child(
        item_actions().child(
            button().variant(ButtonVariant::Outline).size(Size::Sm).child("Review"),
        ),
    )
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `item-outline-border`, `item-muted`, `item-description-foreground`, `item-media`, `item-media-border`, `item-media-foreground`, `item-radius`, `item-padding-x-xs`, `item-padding-x-sm`, `item-padding-x-md`, `item-padding-x-lg`, `item-padding-y-xs`, `item-padding-y-sm`, `item-padding-y-md`, `item-padding-y-lg`, `item-gap-xs`, `item-gap-sm`, `item-gap-md`, `item-gap-lg`, `item-content-gap`, `item-title-gap`, `item-actions-gap`, `item-header-gap`, `item-footer-gap`, `item-media-size`, `item-media-icon-size`, `item-media-image-size`.

## Full spec

[docs/components/item.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/item.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
