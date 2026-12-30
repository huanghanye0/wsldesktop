<!-- Generated from docs/components/empty.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Empty

## Usage

- A list, a table or a folder with nothing in it yet ("No projects yet", with "Create project").
- A search or a filter with no results ("No results for “acme”", with "Clear filters").
- A first-run page: what the area is for and the first step.
- A missing permission or a missing connection ("You don't have access", with "Request access"), a page with nothing
  to show.
- Search terms: empty state, blank state, zero state, no data, no results, nothing found, placeholder page, first run,
  onboarding hint.

## When not to use

| Need | Use instead |
|---|---|
| A notice beside content that is there (offline, read-only, a failed payment) | `Alert` |
| Content that is loading | `Skeleton`, `Spinner` |
| A list's own empty row (`Select`'s, `Combobox`'s, `Command`'s list) | That component's `empty` slot, which keeps the list's look |
| An error that must be answered before going on | `AlertDialog` |

## API

| Component | TSX | Rust | Takes | Description |
|---|---|---|---|---|
| `Empty` | `<Empty>` | `empty()` | `children`, `class`, `style` | The root: a centered column filling its parent's free room |
| `EmptyHeader` | `<EmptyHeader>` | `empty_header()` | Same | The media, the title and the description |
| `EmptyMedia` | `<EmptyMedia>` | `empty_media()` | The prop below, `children`, `class`, `style` | An icon in a tinted square, or an image or avatars as they are; decorative |
| `EmptyTitle` | `<EmptyTitle>` | `empty_title()` | `children`, `class`, `style` | The title, a heading; string children are wrapped in a text |
| `EmptyDescription` | `<EmptyDescription>` | `empty_description()` | Same | The description; string children are wrapped in a text |
| `EmptyContent` | `<EmptyContent>` | `empty_content()` | Same | What to do: buttons, a search field, a link |

### `EmptyMedia`'s props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `variant` | `variant` | `"default"` \| `"icon"` (`EmptyMediaVariant`) | `"default"` | How the media is drawn: `default` its content as it is; `icon` an icon in a tinted square (Variants) |
| `children` | `.child(..)` | element | | An `Icon`, an `Image`, an `AvatarGroup` |
| `class` / `style` | `class` / `style` | | | The media's box (the square with `icon`) |

No events, no controlled values, no ref. Every part is optional; the order is the children's order.

### Parts

| Part | Element | Styled by |
|---|---|---|
| root | The column | `class` / `style` |
| `EmptyHeader`, `EmptyMedia`, `EmptyTitle`, `EmptyDescription`, `EmptyContent` | Components of their own | Their `class` / `style` |

## Examples

```tsx
import { View } from "nsh";
import { Button, Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle, Icon } from "nsh-ui";

<Empty>
  <EmptyHeader>
    <EmptyMedia variant="icon">
      <Icon name="archive" />
    </EmptyMedia>
    <EmptyTitle>No projects yet</EmptyTitle>
    <EmptyDescription>You haven't created any projects yet. Get started by creating your first project.</EmptyDescription>
  </EmptyHeader>
  <EmptyContent>
    <View class="flex-row gap-2">
      <Button>Create project</Button>
      <Button variant="outline">Import project</Button>
    </View>
  </EmptyContent>
</Empty>

// A dashed box: the app's `border`.
<Empty class="border">
  <EmptyHeader>
    <EmptyMedia variant="icon">
      <Icon name="search" />
    </EmptyMedia>
    <EmptyTitle>No results</EmptyTitle>
    <EmptyDescription>Try another search term or clear the filters.</EmptyDescription>
  </EmptyHeader>
  <EmptyContent>
    <Button variant="outline" size="sm">Clear filters</Button>
  </EmptyContent>
</Empty>
```

```rust
use nsh_ui::{
    ButtonVariant, EmptyMediaVariant, IconName, button, empty, empty_content, empty_description, empty_header,
    empty_media, empty_title, icon,
};

empty()
    .child(
        empty_header()
            .child(empty_media().variant(EmptyMediaVariant::Icon).child(icon().name(IconName::Archive)))
            .child(empty_title().child("No projects yet"))
            .child(empty_description().child("Get started by creating your first project.")),
    )
    .child(empty_content().child(button().child("Create project")))
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `empty-border`, `empty-description-foreground`, `empty-media`, `empty-media-foreground`, `empty-radius`, `empty-padding`, `empty-gap`, `empty-header-gap`, `empty-content-gap`, `empty-max-width`, `empty-media-size`, `empty-media-icon-size`, `empty-title-font-size`, `empty-title-font-weight`, `empty-description-font-size`.

## Full spec

[docs/components/empty.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/empty.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
