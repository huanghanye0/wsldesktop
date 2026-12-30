<!-- Generated from docs/components/accordion.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Accordion

## Usage

- The questions of an FAQ, the groups of a long settings page, the details of an order under a summary, a filter
  panel's groups.
- `multiple`: sections the user compares or keeps open together (a filter panel); without it, opening one closes the
  one that was open (an FAQ), and an open one closes again when its title is pressed.
- Search terms: accordion, collapsible sections, expandable sections, expander, disclosure, FAQ, show / hide details,
  expand / collapse.

## When not to use

| Need | Use instead |
|---|---|
| Switching between views of one page, one shown at a time and none hidden away | [Tabs](tabs.md) |
| One region the app shows and hides under its own trigger ("Show more") | `nsh/base`'s `Collapsible` |
| A tree of nested items (files, folders) | A tree view |
| Content that must be seen to act (a required field, a warning) | Keep it on the page |

## API

### Components

| Component | TSX | Rust | What it is |
|---|---|---|---|
| `Accordion` | `<Accordion>` | `accordion()` | The stack and its value |
| `AccordionItem` | `<AccordionItem>` | `accordion_item()` | One section: a trigger and a panel |
| `AccordionTrigger` | `<AccordionTrigger>` | `accordion_trigger()` | The section's title row, which opens and closes it |
| `AccordionPanel` | `<AccordionPanel>` | `accordion_panel()` | The section's content, shown while it is open |

`nsh/base` exports components of the same names; an app using both renames one
(`import { Accordion as BaseAccordion } from "nsh/base"`).

### `Accordion`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `value` | `value` | `string[]` / `Prop<Vec<SharedString>>` | `[]` | The open items' values. The app owns them (`nsh/base`'s accordion is controlled only): it sets them in `onChange` |
| `multiple` | `multiple` | `boolean` | `false` | Several items open at once; without it opening one closes the one open |
| `disabled` | `disabled` | `boolean` | `false` | Every item disabled |
| `children` | `.child(..)` | `AccordionItem`s | — | The items, direct children (the last one has no divider) |
| `class` / `style` | | | | The root, a column, merged last |

Event: `onChange({ value })` (`AccordionEvent::Change(Vec<SharedString>)`, `#[args(value)]`), `nsh/base`'s, when a
trigger is pressed: the open items' values as they would be, before anything changes.

### `AccordionItem`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `value` | `value` | `string` | required | What identifies it in the accordion's `value`: the app's, not its title |
| `disabled` | `disabled` | `boolean` | `false` | Its trigger takes no presses; it stays open or closed as `value` says |
| `children` | `.child(..)` | an `AccordionTrigger` and an `AccordionPanel` | — | |
| `class` / `style` | | | | The item, merged last (`border-b-0` removes its divider) |

### `AccordionTrigger`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `class` | `class` | `string` | — | Tailwind classes of the trigger (the pressable row inside the heading), after its own look |
| `style` | `style` | `Style` | — | The inline style of the trigger, after its own look and classes |
| `testID` | `test_id` | `string` | — | The id UI tests find the trigger by: declared to go to the pressable row, not the heading (R1). Read when made |
| `accessibilityLabel` | `accessibility_label` | `string` | — | What screen readers call the trigger when its title has no text that says it: declared to go to the pressable row, not the heading (R1) |
| `labelClass` / `labelStyle` | `label_class` / `label_style` | `string` / `TextPartStyle` | — | The `label` part: the text around each string child |
| `iconClass` / `iconStyle` | `icon_class` / `icon_style` | `string` / `Style` | — | The chevron (`hidden` hides it) |
| `children` | `.child(..)` | string, elements | — | The title; an element (an icon, a badge) is placed as it is, beside it |

No events: the accordion reports `onChange`. The other host props go to the heading around the trigger.

### `AccordionPanel`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `class` | `class` | `string` | — | Tailwind classes of the content's box (inside the region that clips it), after its own look: `gap-4`, `pb-6` |
| `style` | `style` | `Style` | — | The inline style of the content's box |
| `children` | `.child(..)` | elements, string | — | The content: made as the item opens, released once it has closed. A string child is set in a text, in the content's text style |

### Parts

| Part | What | Customize with |
|---|---|---|
| root | `nsh/base`'s accordion: a column | `Accordion`'s `class` / `style` |
| item | `nsh/base`'s item, with its divider | `AccordionItem`'s `class` / `style` |
| heading | `nsh/base`'s header around the trigger | Host props of `AccordionTrigger` but `class`, `style`, `testID` and `accessibilityLabel` |
| trigger | `nsh/base`'s trigger: the title row | `AccordionTrigger`'s `class` / `style` |
| `label` | A text around each string child of the trigger | `labelClass` / `labelStyle` |
| `icon` | The chevron at the trigger's end | `iconClass` / `iconStyle` |
| region | `nsh/base`'s panel: clips the content while its height moves, not once open | Not exposed |
| content | The content's box, its padding and text | `AccordionPanel`'s `class` / `style` |

## Examples

TSX:

```tsx
import { signal } from "nsh";
import { Accordion, AccordionItem, AccordionPanel, AccordionTrigger } from "nsh-ui";

const open = signal<string[]>(["shipping"]);

<Accordion value={open()} onChange={({ value }) => open.set(value)} class="w-full max-w-md">
  <AccordionItem value="shipping">
    <AccordionTrigger>What are your shipping options?</AccordionTrigger>
    <AccordionPanel>Standard (5–7 days), express (2–3 days) and overnight.</AccordionPanel>
  </AccordionItem>
  <AccordionItem value="returns">
    <AccordionTrigger>What is your return policy?</AccordionTrigger>
    <AccordionPanel>Returns within 30 days, in the original packaging.</AccordionPanel>
  </AccordionItem>
  <AccordionItem value="support" disabled>
    <AccordionTrigger>How do I reach support?</AccordionTrigger>
    <AccordionPanel>Write to us from the Help menu.</AccordionPanel>
  </AccordionItem>
</Accordion>

// Several open at once.
<Accordion multiple value={filters()} onChange={({ value }) => filters.set(value)}>
  {/* items */}
</Accordion>
```

Rust:

```rust
use nsh_core::prelude::*;
use nsh_ui::{accordion, accordion_item, accordion_panel, accordion_trigger};

let open = signal(vec![SharedString::from("shipping")]);

accordion()
    .value(move || open.get())
    .on_change(move |value: &Vec<SharedString>| open.set(value.clone()))
    .child(
        accordion_item()
            .value("shipping")
            .child(accordion_trigger().child("What are your shipping options?"))
            .child(accordion_panel().child("Standard (5–7 days), express (2–3 days) and overnight.")),
    )
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `accordion-border`, `accordion-trigger-padding-y`, `accordion-trigger-radius`, `accordion-trigger-font-size`, `accordion-trigger-ring`, `accordion-trigger-icon-foreground`, `accordion-panel-font-size`, `accordion-panel-padding-bottom`, `accordion-duration`, `accordion-animate`, `accordion-trigger-hover-underline`, `accordion-trigger-icon-side`.

## Full spec

[docs/components/accordion.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/accordion.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
