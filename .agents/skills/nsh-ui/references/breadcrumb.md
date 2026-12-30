<!-- Generated from docs/components/breadcrumb.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Breadcrumb

## Usage

- Deep hierarchies: settings sections, a file's folders, a document inside a project, a product inside its
  categories, above the page's title.
- Search terms: breadcrumb, breadcrumbs, trail, path, location, hierarchy, "you are here".

## When not to use

| Need | Use instead |
|---|---|
| Switching between views of one page | [Tabs](tabs.md) |
| Pages of one list | [Pagination](pagination.md) |
| Steps of a flow (a wizard) | A stepper of the app's own |
| A flat app with one or two levels | The page's title alone |
| The way back in a navigation stack (phones) | The platform's back button (`nsh`'s `NavStack`) |

## API

### Components

| Component | TSX | Rust | Description |
|---|---|---|---|
| `Breadcrumb` | `<Breadcrumb>` | `breadcrumb()` | The navigation landmark around the trail |
| `BreadcrumbList` | `<BreadcrumbList>` | `breadcrumb_list()` | The row of items and separators; wraps when too long |
| `BreadcrumbItem` | `<BreadcrumbItem>` | `breadcrumb_item()` | One level: a link, the page, an ellipsis, or one of them with a menu |
| `BreadcrumbLink` | `<BreadcrumbLink>` | `breadcrumb_link()` | A link to an ancestor level |
| `BreadcrumbPage` | `<BreadcrumbPage>` | `breadcrumb_page()` | The current page: not a press target, announced as the current page |
| `BreadcrumbSeparator` | `<BreadcrumbSeparator>` | `breadcrumb_separator()` | Between two items: a chevron, or its children |
| `BreadcrumbEllipsis` | `<BreadcrumbEllipsis>` | `breadcrumb_ellipsis()` | Levels left out; inside a `Button` in a `DropdownMenu`'s trigger, a menu of them |

Every part takes `class` and `style` (its root, merged last). No variants, no sizes, no controlled values.

### `Breadcrumb` props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `accessibilityLabel` | `accessibility_label` | `string` | "Breadcrumb" (`labels`) | What screen readers call the navigation landmark (`aria-label` on the web) |
| `children` | `.child(..)` | elements | — | A `BreadcrumbList` |

### `BreadcrumbList`, `BreadcrumbItem` props

`class`, `style` and `children`: the list's are `BreadcrumbItem`s and `BreadcrumbSeparator`s, in order; an item's a
`BreadcrumbLink`, a `BreadcrumbPage`, a `BreadcrumbEllipsis`, a `DropdownMenu`, an icon.

### `BreadcrumbLink` props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `href` | `href` | `string` | — | Where it goes: a path of the app's (reported in `onOpen`, the app routing there) or a URL with a scheme (opened outside the app); shown in the hint while the pointer rests on it |
| `hitSlop` | `hit_slop` | `number` \| `Partial<Edges>` \| `null` (`Option<EdgeInsets>`) | `null`: automatic | How far outside its bounds presses count. `null`: on touch screens up to `touch-target` (44) around a line (12 on each side), nothing with a pointer. Given: used as is |
| `children` | `.child(..)` | string, elements | — | Its words, an icon (a home icon with `accessibilityLabel="Home"`) |

`accessibilityLabel`, `accessibilityHint`, `testID` and the other host props reach the link (R1).

### `BreadcrumbLink` events

| TSX | Rust (`BreadcrumbLinkEvent`) | Payload | When |
|---|---|---|---|
| `onOpen` | `Open(SharedString)` | `{ href }` | It opens its `href` (a press, a click, Return or Space): the app routes to a path of its own here. `nsh/base`'s, passed on; not without `href` |
| `onPress` | `Press(PressEvent)` | `PressEvent` (`{ position, pagePosition, modifiers, clickCount, pointerType }`) | It was pressed, after `onOpen` (also without `href`) |

### `BreadcrumbPage` props

`class`, `style` and `children`: the page's name. Not pressable, not a focus stop.

### `BreadcrumbSeparator` props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `children` | `.child(..)` | string, elements | A `chevron-right` (`chevron-left` right to left) | What separates two items: `"/"`, another icon |

`class` and `style` lay it out. Hidden from screen readers.

### `BreadcrumbEllipsis` props

`class` and `style`. Hidden from screen readers: a `Button` around it names what it opens.

### Parts

| Part | What | Customize with |
|---|---|---|
| `Breadcrumb` | The landmark | its `class` / `style` |
| `BreadcrumbList` | The wrapping row: text color, size, gap | its `class` / `style` |
| `BreadcrumbItem` | A level's row | its `class` / `style` |
| `BreadcrumbLink` | A link: hover color, focus ring | its `class` / `style` (states with `hover:`, `focus-visible:`) |
| `BreadcrumbPage` | The current page's text | its `class` / `style` |
| `BreadcrumbSeparator` | The separator's box | its `class` / `style`; its children |
| `BreadcrumbEllipsis` | The ellipsis's square | its `class` / `style` |

## Examples

TSX:

```tsx
import { Text } from "nsh";
import {
  Breadcrumb, BreadcrumbEllipsis, BreadcrumbItem, BreadcrumbLink, BreadcrumbList, BreadcrumbPage,
  BreadcrumbSeparator, Button, DropdownMenu, DropdownMenuItem,
} from "nsh-ui";

<Breadcrumb>
  <BreadcrumbList>
    <BreadcrumbItem>
      <BreadcrumbLink href="/" onOpen={({ href }) => router.go(href)}>Home</BreadcrumbLink>
    </BreadcrumbItem>
    <BreadcrumbSeparator />
    <BreadcrumbItem>
      <DropdownMenu
        trigger={
          <Button variant="ghost" size="xs" iconOnly accessibilityLabel="Show more levels">
            <BreadcrumbEllipsis />
          </Button>
        }
      >
        <DropdownMenuItem onSelect={() => router.go("/docs")}>Documentation</DropdownMenuItem>
        <DropdownMenuItem onSelect={() => router.go("/docs/themes")}>Themes</DropdownMenuItem>
      </DropdownMenu>
    </BreadcrumbItem>
    <BreadcrumbSeparator />
    <BreadcrumbItem>
      <BreadcrumbLink href="/docs/components" onOpen={({ href }) => router.go(href)}>Components</BreadcrumbLink>
    </BreadcrumbItem>
    <BreadcrumbSeparator />
    <BreadcrumbItem>
      <BreadcrumbPage>Breadcrumb</BreadcrumbPage>
    </BreadcrumbItem>
  </BreadcrumbList>
</Breadcrumb>

// Another separator.
<BreadcrumbSeparator><Text>/</Text></BreadcrumbSeparator>
```

Rust:

```rust
use nsh_core::prelude::*;
use nsh_ui::{
    breadcrumb, breadcrumb_item, breadcrumb_link, breadcrumb_list, breadcrumb_page,
    breadcrumb_separator,
};

breadcrumb().child(
    breadcrumb_list()
        .child(breadcrumb_item().child(
            breadcrumb_link()
                .href("/")
                .on_open(move |href: &SharedString| router.go(href))
                .child("Home"),
        ))
        .child(breadcrumb_separator())
        .child(breadcrumb_item().child(breadcrumb_page().child("Settings"))),
)
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `breadcrumb-foreground`, `breadcrumb-link-hover-foreground`, `breadcrumb-link-ring`, `breadcrumb-link-border-focus`, `breadcrumb-page-foreground`, `breadcrumb-font-size`, `breadcrumb-gap`, `breadcrumb-item-gap`.

## Full spec

[docs/components/breadcrumb.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/breadcrumb.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
