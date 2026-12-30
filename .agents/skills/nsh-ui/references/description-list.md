<!-- Generated from docs/components/description-list.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# DescriptionList

## Usage

- The details of one object: an order (number, status, total, placed on), a profile (name, email, role), a file's or
  a record's metadata (size, created, modified, owner).
- A summary before a step is confirmed: what is about to be sent, booked or paid.
- A side panel or a card that shows the fields of the selected row of a list.
- Search terms: description list, definition list, key-value list, details list, data list, property list, metadata,
  label and value, `dl`, `dt`, `dd`.

## When not to use

| Need | Use instead |
|---|---|
| Rows that compare the same fields across many objects | `Table`, or `DataTable` for many rows, sorting and selection |
| Values the user edits | `Field` (a `horizontal` field has the same label-beside-value form) |
| A setting applied at once, with its name | A `Field` with a `Switch` |
| A notice about the object (read-only, overdue) | `Alert`, or a `Badge` in the details |

## API

### Components

| Component | TSX | Rust | Takes | Description |
|---|---|---|---|---|
| `DescriptionList` | `<DescriptionList>` | `description_list()` | The props below, `children`, `class`, `style` | The root: a grid of `DescriptionItem`s |
| `DescriptionItem` | `<DescriptionItem>` | `description_item()` | `children`, `class`, `style` | One pair: a `DescriptionTerm` and its `DescriptionDetails` |
| `DescriptionTerm` | `<DescriptionTerm>` | `description_term()` | Same | The term; string children are wrapped in a text |
| `DescriptionDetails` | `<DescriptionDetails>` | `description_details()` | Same | The details; string children are wrapped in a text, elements placed as they are |

### `DescriptionList`'s props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `orientation` | `orientation` | `"horizontal"` \| `"vertical"` (`Axis`) | `"horizontal"` | Each term beside its details (every term `description-list-term-width` wide) or above them |
| `columns` | `columns` | `number` (`u32`) | `1` | How many columns of items, of equal width, filled row by row; 0 is taken as 1 |
| `size` | `size` | `Size` | `"md"` | The text of every term and details, as a control's of that size (12 / 14 / 14 / 16), and the icons in them |
| `children` | `.child(..)` | elements | | Its `DescriptionItem`s, in order |
| `class` / `style` | `class` / `style` | | | The root, merged last |

`accessibilityLabel` is a host prop (R1): it names the list's group for screen readers ("Order details").

### The parts' props

| Component | TSX | Rust | Type | Description |
|---|---|---|---|---|
| `DescriptionItem` | `children` | `.child(..)` | elements | Its `DescriptionTerm` and `DescriptionDetails` |
| `DescriptionTerm` | `children` | `.child(..)` | string, elements | The term |
| `DescriptionDetails` | `children` | `.child(..)` | string, elements | The details: text, a `Badge`, a link, a `Button` |
| every part | `class` / `style` | `class` / `style` | | The part's root, merged last |

No events, no controlled values, no ref: the list has no behavior of its own.

### Parts

| Part | Element | Styled by |
|---|---|---|
| root | The grid | `class` / `style` |
| `DescriptionItem`, `DescriptionTerm`, `DescriptionDetails` | Components of their own | Their `class` / `style` |

## Examples

```tsx
import { Text, View } from "nsh";
import {
  Badge, Button, DescriptionDetails, DescriptionItem, DescriptionList, DescriptionTerm,
} from "nsh-ui";

<DescriptionList accessibilityLabel="Order details">
  <DescriptionItem>
    <DescriptionTerm>Order</DescriptionTerm>
    <DescriptionDetails>A-1024</DescriptionDetails>
  </DescriptionItem>
  <DescriptionItem>
    <DescriptionTerm>Status</DescriptionTerm>
    <DescriptionDetails>
      <Badge variant="secondary">Shipped</Badge>
    </DescriptionDetails>
  </DescriptionItem>
  <DescriptionItem>
    <DescriptionTerm>Tracking</DescriptionTerm>
    <DescriptionDetails>
      <View class="flex-row items-center gap-2">
        <Text>1Z 999 AA1 0123 4567 84</Text>
        <Button size="xs" variant="outline" accessibilityLabel="Copy tracking number">Copy</Button>
      </View>
    </DescriptionDetails>
  </DescriptionItem>
</DescriptionList>

// Terms above their details, in two columns; the address across both.
<DescriptionList orientation="vertical" columns={2} size="sm">
  <DescriptionItem>
    <DescriptionTerm>Name</DescriptionTerm>
    <DescriptionDetails>Ada Lovelace</DescriptionDetails>
  </DescriptionItem>
  <DescriptionItem>
    <DescriptionTerm>Email</DescriptionTerm>
    <DescriptionDetails>ada@example.com</DescriptionDetails>
  </DescriptionItem>
  <DescriptionItem class="col-span-2">
    <DescriptionTerm>Address</DescriptionTerm>
    <DescriptionDetails>12 St James's Square, London</DescriptionDetails>
  </DescriptionItem>
</DescriptionList>
```

```rust
use nsh_core::geometry::Axis;
use nsh_ui::{
    BadgeVariant, Size, badge, description_details, description_item, description_list, description_term,
};

description_list()
    .accessibility_label("Order details")
    .child(
        description_item()
            .child(description_term().child("Order"))
            .child(description_details().child("A-1024")),
    )
    .child(
        description_item()
            .child(description_term().child("Status"))
            .child(description_details().child(badge().variant(BadgeVariant::Secondary).child("Shipped"))),
    );

description_list()
    .orientation(Axis::Vertical)
    .columns(2u32)
    .size(Size::Sm)
    .child(
        description_item()
            .child(description_term().child("Name"))
            .child(description_details().child("Ada Lovelace")),
    );
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `description-list-term-foreground`, `description-list-details-foreground`, `description-list-term-width`, `description-list-horizontal-item-gap`, `description-list-vertical-item-gap`, `description-list-row-gap`, `description-list-column-gap`.

## Full spec

[docs/components/description-list.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/description-list.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
