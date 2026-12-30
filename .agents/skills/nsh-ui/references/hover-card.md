<!-- Generated from docs/components/hover-card.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# HoverCard

## Usage

- A profile behind a mention or a name (`@ada`: a picture, a name, a line about them, when they joined), a link's
  preview (its title, a summary, the site), a repository or an issue behind its number: more about something the
  user can already open or read, without leaving the page.
- Search terms: hover card, preview card, profile card, link preview, peek, user card.

## When not to use

| Need | Use instead |
|---|---|
| A line naming a control or repeating a label | `Tooltip` |
| Something the user acts on, or must reach from the keyboard or on a touch screen | `Popover`: a press opens it, the focus can go in |
| A list of actions | `DropdownMenu`, `ContextMenu` |
| The only copy of what it shows | Put it where the focus and a press reach it; the card repeats it ("Accessibility") |

## API

### Components

| Component | TSX | Rust | Description |
|---|---|---|---|
| `HoverCard` | `<HoverCard>` | `hover_card()` | The trigger, the card and its state; children are the content |

`nsh/base` exports a `HoverCard` too (`nsh_base::hover_card()`); an app using both renames one.

### Props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `trigger` | `trigger` | element (slot) | — | What it previews: resting the pointer on it opens the card (on touch screens, pressing it); the card is placed against it. It keeps its own role, presses and look |
| `open` | `open` | `boolean?` | uncontrolled | Controlled open state |
| `defaultOpen` | `default_open` | `boolean` | `false` | Open at first, while `open` is not set |
| `openDelay` | `open_delay` | `number` | `600` | Milliseconds the pointer rests on the trigger before it opens; `Infinity`: never by itself |
| `closeDelay` | `close_delay` | `number` | `300` | Milliseconds the pointer is away from the trigger and the card before it closes; `Infinity`: only Escape, a press outside or the app close it |
| `placement` | `placement` | `"top"` \| `"bottom"` \| `"left"` \| `"right"` (`Placement`) | `"bottom"` | The side of the trigger; flipped when only the other side has room |
| `align` | `align` | `"start"` \| `"center"` \| `"end"` (`Align`) | `"center"` | Alignment along that side; start / end follow the layout direction |
| `class` / `style` | `class` / `style` | | | The card (the panel inside the popup), merged after its own look (`w-80`, `p-0`, `{ width: 320 }`) |
| `children` | `.child(..)` | elements | — | The content, made on each opening |

### Events

All are `nsh/base`'s, passed on: `onOpenChange({ open, reason })` (`"hover"`, `"triggerPress"` on touch screens,
`"pressOutside"`, `"cancel"`; `"focus"` in a terminal), `onOpen`, `onClose` (after its exit, also when the app closed
it), `onPosition({ placement, bounds, available })`. Rust: `HoverCardEvent` with `OpenChange(bool,
OpenChangeReason)`, `Open`, `Close`, `Position(Placement, Bounds<Points>, Size<Points>)`. Each request is reported
once, before the state changes; a controlled card waits for the app's `open`.

### Parts

None: the card is styled by `HoverCard`'s `class` / `style`; its content is the app's views.

## Examples

TSX:

```tsx
import { Text, View } from "nsh";
import { Avatar, HoverCard } from "nsh-ui";

<HoverCard trigger={<Text class="text-sm font-medium underline">@ada</Text>}>
  <View class="flex-row gap-4">
    <Avatar name="Ada Lovelace" />
    <View class="flex-1 gap-1">
      <Text class="text-sm font-semibold">Ada Lovelace</Text>
      <Text class="text-sm">Wrote the first program for an engine that did not exist yet.</Text>
      <Text class="text-xs text-muted-foreground">Joined December 2021</Text>
    </View>
  </View>
</HoverCard>

// Above the trigger, aligned to its start, at once, wider.
<HoverCard placement="top" align="start" openDelay={0} class="w-80" trigger={<Text>example.com</Text>}>
  …
</HoverCard>
```

Rust:

```rust
use nsh_core::prelude::*;
use nsh_ui::{avatar, hover_card};

hover_card()
    .trigger(text("@ada"))
    .child(
        view()
            .flex_row()
            .gap(px(16.0))
            .child(avatar().name("Ada Lovelace"))
            .child(text("Ada Lovelace")),
    )
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `hover-card-width`.

## Full spec

[docs/components/hover-card.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/hover-card.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
