<!-- Generated from docs/components/scroll-area.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# ScrollArea

## Usage

- A fixed-height list or text inside a card, a popover, a side panel: tags, release notes, a log, a file list.
- A row wider than its container (cards, thumbnails, a long code line) that scrolls sideways.
- A large canvas or grid that scrolls both ways.
- Search terms: scroll area, scroll view, scroll container, scrollable, overflow, scroll bar, custom scrollbar.

## When not to use

| Need | Use instead |
|---|---|
| Thousands of rows | NSH's `List` (virtualized), or [DataTable](data-table.md) for a grid |
| The whole page or screen scrolling | The screen's own scroll view (`Scroll`): its bar is the platform's |
| A bar beside a fixed header, along two panes, or over a list | `nsh/base`'s `Scrollbar` placed by the app over the view it names |
| Every scroll view of the app in one look | `nsh/base`'s `Scrollbar.setTheme` (TS) / `set_scrollbar_theme` (Rust) |

## API

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `orientation` | `orientation` | `"vertical"` \| `"horizontal"` \| `"both"` (`ScrollAreaOrientation`) | `"vertical"` | Which ways the content scrolls, each with its bar; read when the area is made |
| `mode` | `mode` | `"scrolling"` \| `"hover"` \| `"always"` (`nsh/base`'s `ScrollbarMode`) | `"scrolling"` | When the bars show: while scrolling; also while the pointer is on a bar (a hidden bar then takes the pointer over its strip); always. Never while the content fits |
| `scrollbarClass` / `scrollbarStyle` | `scrollbar_class` / `scrollbar_style` | | — | Each bar, its track: width (`w-4`), fill, padding; after its look |
| `thumbClass` / `thumbStyle` | `thumb_class` / `thumb_style` | | — | Each thumb: fill (`bg-primary/40`), corners; after its look |
| `class` / `style` | `class` / `style` | | — | The root: its size (`h-72 w-48`), edge (`rounded-md border`); merged last |
| `children` | `.child(..)` | elements | — | The content that scrolls |

No events and no ref methods (Decisions 4). No `size` and no variants: the bars' sizes are tokens.

Coming from a web scroll area (`<ScrollArea className="h-72 w-48 rounded-md border">`): the same here with
`class`. Its `<ScrollBar orientation="horizontal" />` child is `orientation="horizontal"` (or `"both"`) here: an NSH
child component cannot place itself outside the scrolling content, nor find the area's scroll view.

### Parts

| Part | What | Customize with |
|---|---|---|
| root | The area: sizes it, clips the content to its corners | `class` / `style` |
| scrollbar | Each bar, its track: placed over the area's edge, takes presses where it shows | `scrollbarClass` / `scrollbarStyle` |
| thumb | Each bar's thumb, sized and placed along the track by `nsh/base` | `thumbClass` / `thumbStyle` |

## Examples

TSX:

```tsx
import { Text, View } from "nsh";
import { ScrollArea, Separator } from "nsh-ui";

const tags = Array.from({ length: 50 }, (_, i) => `v1.2.0-beta.${50 - i}`);

<ScrollArea class="h-72 w-48 rounded-md border">
  <View class="p-4">
    <Text class="mb-4 text-sm font-medium">Tags</Text>
    {tags.map((tag) => (
      <View>
        <Text class="text-sm">{tag}</Text>
        <Separator class="my-2" />
      </View>
    ))}
  </View>
</ScrollArea>

// Sideways.
<ScrollArea orientation="horizontal" class="w-96 rounded-md border">
  <View class="flex-row gap-4 p-4">{/* … */}</View>
</ScrollArea>

// Both ways, bars always shown.
<ScrollArea orientation="both" mode="always" class="h-64 w-80 rounded-md border">
  <View class="w-[800px] p-4">{/* … */}</View>
</ScrollArea>
```

Rust:

```rust
use nsh_core::prelude::*;
use nsh_ui::{ScrollAreaOrientation, scroll_area};

scroll_area()
    .app_class(Some("h-72 w-48 rounded-md border".into()))
    .child(view().p_4().child(text("Tags")))

scroll_area()
    .orientation(ScrollAreaOrientation::Horizontal)
    .app_class(Some("w-96 rounded-md border".into()))
    .child(view().flex_row().gap_4().p_4())
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `scrollbar`, `scrollbar-width`, `scrollbar-padding`, `scrollbar-thumb`, `scrollbar-thumb-hover`, `scrollbar-thumb-radius`.

## Full spec

[docs/components/scroll-area.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/scroll-area.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
