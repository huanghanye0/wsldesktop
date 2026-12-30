<!-- Generated from docs/components/resizable.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Resizable

## Usage

- A layout the user divides: a sidebar beside the content, a list beside its details, an editor above its output,
  an inspector at the side. Groups nest: a vertical group inside a panel of a horizontal one.
- The sizes the user drags to are reported when a drag ends; an app that keeps them across launches saves them and
  passes them back as each panel's `preferredSize`.
- Search terms: resizable, resizable panels, split view, split pane, splitter, divider, panel group, drag to resize,
  sidebar width.

## When not to use

| Need | Use instead |
|---|---|
| A line between sections that is not dragged | [Separator](separator.md) |
| A panel that slides in over the page | [Sheet](sheet.md) |
| Columns of a table the user resizes | [DataTable](data-table.md) (its own column handles) |
| The edge of a container that is not one of a group's panels (a dock's edge) | `nsh/base`'s `ResizeHandle` (Rust) |
| Views of one page, one at a time | [Tabs](tabs.md) |

## API

### Components

| TSX | Rust builder | What |
|---|---|---|
| `ResizablePanelGroup` | `resizable_panel_group()` | The group: lays out its panels and places a handle on each boundary |
| `ResizablePanel` | `resizable_panel()` | A panel, a direct child of the group |

### `ResizablePanelGroup`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `axis` | `axis` | `"horizontal"` \| `"vertical"` (`Axis`) | `"horizontal"` | Side by side (dragged left and right) or stacked (dragged up and down) |
| `disabled` | `disabled` | `boolean` | `false` | No drags: the handles stay where they are (a locked layout); the default cursor, no indicator, the grip dimmed |
| `handleThumb` | `handle_thumb` | `boolean` | `false` | The library's grip on each handle's line (the handle's thumb), showing that it can be dragged, in place of the indicator (Decisions 4, 6) |
| `handleAccessibilityLabel` | `handle_accessibility_label` | `string` | — | What screen readers say for each handle: what it resizes ("Sidebar width") |
| `handleClass` / `handleStyle` | `handle_class` / `handle_style` | | — | Each handle's line: thickness (`w-[3px]`), color; after its look |
| `handleThumbClass` / `handleThumbStyle` | `handle_thumb_class` / `handle_thumb_style` | | — | Each handle's thumb (`nsh/base`'s): given, a thumb shows even without `handleThumb` (the app's alone, in place of the indicator); with it, after the library's grip. Drawn upright and turned a quarter on a vertical group, so one class fits both; `group-hover:` / `group-active:` restyle and transition it |
| `class` / `style` | `class` / `style` | | — | The group, which fills its parent (`size-full`) unless its class says otherwise |
| `children` | `.child(..)` | `ResizablePanel`s | — | The panels, its direct children |

| Event | Rust | Payload | When |
|---|---|---|---|
| `onResize` | `on_resize` | `{ sizes: number[] }` | A drag of a handle (or a screen reader's step) ended and moved it: every panel's size along the axis, in the order they are laid out |

### `ResizablePanel`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `preferredSize` | `preferred_size` | `number \| null` | — | The size it wants along the group's axis, in points, within its range: it shrinks while the group is too small and comes back when there is room. Left out, it shares what the panels with a size leave. A drag gives it the user's size until the app passes a new value; pass back what `onResize` reports to keep it |
| `minSize` | `min_size` | `number` | `100` | The smallest it gets |
| `maxSize` | `max_size` | `number \| null` | — (no limit) | The largest it gets |
| `fixed` | `fixed` | `boolean` | `false` | It keeps its size when the group grows or shrinks (a sidebar, an inspector); its own handle still resizes it. It takes a `preferredSize`, and one panel of the group should not be fixed |
| `class` / `style` | `class` / `style` | | — | The panel: its fill, padding (its size along the axis is the group's) |
| `children` | `.child(..)` | elements | — | The content; a nested `ResizablePanelGroup` fills it |

| Event | Rust | Payload | When |
|---|---|---|---|
| `onResize` | `on_resize` | `{ size: number }` | A drag of one of the group's handles ended and changed its size: the new one, to pass back as `preferredSize` |

No `size` and no variants: a group has one look; the line's thickness, the indicator's and the grip's size are tokens.

### Parts

| Part | What | Customize with |
|---|---|---|
| root | The group | `class` / `style` |
| `handle` | The line on each boundary, in the middle of the handle's band | `handleClass` / `handleStyle` |
| `handleThumb` | What rides on each line: the indicator by default, the library's grip while `handleThumb`, the app's thumb with only its classes or style | `handleThumbClass` / `handleThumbStyle` |
| panel | Each `ResizablePanel` | its `class` / `style` |

`handleClass` reaches `nsh/base`'s band as a group: `group-hover:` restyles the line while the pointer is over the
band, `group-active:` while it is pressed or dragged.

## Examples

TSX:

```tsx
import { signal, Text, View } from "nsh";
import { ResizablePanel, ResizablePanelGroup } from "nsh-ui";

const sidebar = signal(240);

<View class="h-80 rounded-lg border border-border">
  <ResizablePanelGroup handleThumb handleAccessibilityLabel="Sidebar width">
    <ResizablePanel
      preferredSize={sidebar()}
      minSize={160}
      maxSize={480}
      onResize={({ size }) => sidebar.set(size)}
    >
      <Text>Sidebar</Text>
    </ResizablePanel>
    <ResizablePanel>
      <ResizablePanelGroup axis="vertical">
        <ResizablePanel>
          <Text>Editor</Text>
        </ResizablePanel>
        <ResizablePanel preferredSize={120} minSize={60}>
          <Text>Output</Text>
        </ResizablePanel>
      </ResizablePanelGroup>
    </ResizablePanel>
  </ResizablePanelGroup>
</View>
```

Rust:

```rust
use nsh_core::{geometry::Axis, prelude::*};
use nsh_ui::{resizable_panel, resizable_panel_group};

let sidebar = signal(px(240.0));

resizable_panel_group()
    .handle_thumb(true)
    .handle_accessibility_label("Sidebar width")
    .child(
        resizable_panel()
            .preferred_size(move || Some(sidebar.get()))
            .min_size(px(160.0))
            .max_size(Some(px(480.0)))
            .on_resize(move |size: &Points| sidebar.set(*size))
            .child(text("Sidebar")),
    )
    .child(
        resizable_panel().child(
            resizable_panel_group()
                .axis(Axis::Vertical)
                .child(resizable_panel().child(text("Editor")))
                .child(resizable_panel().preferred_size(Some(px(120.0))).min_size(px(60.0)).child(text("Output"))),
        ),
    )
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `resizable-handle`, `resizable-handle-active`, `resizable-handle-thickness`, `resizable-handle-thumb`, `resizable-handle-thumb-foreground`, `resizable-handle-thumb-width`, `resizable-handle-thumb-height`, `resizable-handle-thumb-radius`, `resizable-handle-thumb-dot-size`, `resizable-handle-indicator`, `resizable-handle-indicator-thickness`, `resizable-handle-indicator-length-hover`, `resizable-handle-indicator-length-active`, `resizable-handle-indicator-opacity-hover`, `resizable-handle-indicator-opacity-active`.

## Full spec

[docs/components/resizable.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/resizable.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
