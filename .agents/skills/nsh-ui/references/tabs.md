<!-- Generated from docs/components/tabs.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Tabs

## Usage

- The sections of a settings page, the views of one object (Overview, Activity, Settings), a chart's periods, the panes
  of a dialog.
- Files or results the user opens beside each other in one pane and closes (a preview pane's open files, a query
  editor's result sets): `enclosed` tabs, each with a `TabsClose`.
- Search terms: tabs, tab bar, tab list, segmented control, segmented tabs, underline tabs, folder tabs, enclosed tabs,
  card tabs, pill tabs, outline tabs, outlined tabs, closable tabs, close button on a tab.

## When not to use

| Need | Use instead |
|---|---|
| Navigating between pages or windows of the app | The app's navigation (`nsh/base`'s navigation, a sidebar) |
| A document workspace: tabs dragged between panes, split, pinned, kept across launches | A dock or tab area of the app's (gpui-kit's document tabs). Closable `enclosed` tabs cover a pane's few open items, not a workspace |
| Choosing a value a form submits | [RadioGroup](radio-group.md), [Select](select.md) |
| The system's segmented control on phones | `nsh/mobile`'s `SegmentedControl` (native on iOS and Android) |
| A bar at the bottom of a phone app | `nsh/mobile`'s `TabBar` |

## API

### Components

| Component | TSX | Rust | What it is |
|---|---|---|---|
| `Tabs` | `<Tabs>` | `tabs()` | The root: the value, the list and the panels |
| `TabsList` | `<TabsList>` | `tabs_list()` | The row (or column) of triggers |
| `TabsTrigger` | `<TabsTrigger>` | `tabs_trigger()` | One tab |
| `TabsClose` | `<TabsClose>` | `tabs_close()` | The "×" in a trigger: makes the tab closable |
| `TabsContent` | `<TabsContent>` | `tabs_content()` | The panel shown while its tab is selected |

TSX apps that also use `nsh/base`'s `Tabs` rename one (`import { Tabs as BaseTabs } from "nsh/base"`), as conventions
say.

### `Tabs`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `value` | `value` | `string` / `Prop<Option<SharedString>>` | Uncontrolled | The selected tab's value (controlled): the app sets it in `onChange`. A value it does not take is not kept: left out later, the tabs go back to `defaultValue` |
| `defaultValue` | `default_value` | `string` | — | The first value while uncontrolled |
| `orientation` | `orientation` | `"horizontal"` \| `"vertical"` (`Axis`) | `"horizontal"` | The list's direction and keys; the layout: the list above the panels (horizontal) or beside them (vertical). Read when made |
| `children` | `.child(..)` | `TabsList`, `TabsContent`, elements | — | |
| `class` / `style` | `class` / `style` | | | The root |

Event: `onChange({ value })` (`TabsEvent::Change(SharedString)`, `#[args(value)]`), when the user selects another tab
(a press, or an arrow, Home or End moving the focus to it). NSH's name (conventions), not `onValueChange`.

### `TabsList`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `variant` | `variant` | `"default"` \| `"line"` \| `"enclosed"` \| `"metric"` \| `"outline"` (`TabsVariant`) | `"default"` | `default`: a segmented list; `line`: underlined tabs on no fill; `enclosed`: folder tabs on a line along the panels, the selected one joined to its panel; `metric`: figures to compare, each a label over its `count`, in equal framed columns; `outline`: a row of pills, each framed, the selected one's frame and text in the primary color (see Variants) |
| `size` | `size` | `Size` | `"md"` | The list's height and the triggers' type, icon and padding. In `metric`, only the label and icon scale |
| `accessibilityLabel` | `accessibility_label` | `string` | — | What screen readers call the list ("Sections") |
| `role` | `role` | `AccessibilityRole \| null` | `null` (a tab list) | The list's role. `"radiogroup"`: a radio group and its triggers radios, for a list that filters or sets what the page shows rather than switching between panels; see Accessibility. Other roles are not taken (a debug build warns). Read when made |
| `overflow` | `overflow` | `"visible"` \| `"menu"` \| `"scroll"` (`TabsListOverflow`) \| `null` | `null` (`tabs-list-overflow`: `"visible"`) | What a horizontal list does with tabs its parent has no room for: `"visible"` keeps them in the row, for the app's scroll view; `"scroll"` scrolls the row in a scroll view of the list's own, the tab the user picks going to its middle; `"menu"` moves those that do not fit to a "More" menu at its end ([Many tabs](#many-tabs)). Left out, the host's convention decides. Read when made; a vertical list and a `metric` list keep every tab |
| `children` | `.child(..)` | `TabsTrigger`s, elements | — | The triggers, or views around them (a badge beside one); with a "More" menu, what goes with a trigger goes inside it ([Many tabs](#many-tabs)) |
| `class` / `style` | `class` / `style` | | | The list, with the "More" menu too |

### `TabsTrigger`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `value` | `value` | `string` | — | Its value, unique in its `Tabs` |
| `children` | `.child(..)` | text, elements | — | Its label, in a `label` part; an element (an icon) as it is, beside it |
| `icon` | `icon` | `IconName` | — | An icon before the label |
| `count` | `count` | `string \| null` | — | A count or figure for the tab ("12", "1.2k", "$3,400"): muted after the label, or in a `metric` list large under it. Tabular digits |
| `disabled` | `disabled` | `boolean` | `false` | No presses, passed over by the keys, dimmed |
| `accessibilityLabel` | `accessibility_label` | `string` | — | Its name, when its children have no text (an icon-only tab) |
| `textValue` | `text_value` | `string` | its `accessibilityLabel`, else its `value` | Its label as text, which a list's "More" menu shows for it while it does not fit: the menu cannot show the children. Give it in a list with `overflow="menu"` |
| `accessibilityDescription` | `accessibility_description` | `string` | — | Read after the name |
| `hitSlop` | `hit_slop` | `number` \| `Partial<Edges>` (`EdgeInsets`) | 0 | How far outside its bounds presses still count (`nsh/base`'s): for triggers that stand apart; in a list they touch. No `null`, unlike `Button`'s (see Decisions) |
| `class` / `style` | `class` / `style` | | | The tab |
| `labelClass` / `labelStyle`, `iconClass` / `iconStyle` | `label_class` …, `icon_class` … | | | The `label` and `icon` parts |
| `countClass` / `countStyle` | `count_class` / `count_style` | | | The `count` part |

Selecting is the root's `onChange`. A trigger's own events (`TabsTriggerEvent`) are for what a press does besides
selecting (pressing the selected tab again scrolls its view to the top) and for the focus:

| TSX | Rust | When |
|---|---|---|
| `onPress(e)` | `Press(PressEvent)`; `.on_press(move \|e: &PressEvent\| ..)` | Pressed (never while `disabled`), selected already or not, with [Button](button.md)'s `PressEvent`; after the root's `onChange` when the press selected it. Not for a tab the arrows reach |
| `onFocus` / `onBlur` | `Focus` / `Blur`; `.on_focus(..)` / `.on_blur(..)` | It took the keyboard focus (Tab, or an arrow in its list) / lost it |
| `onClose` | `Close`; `.on_close(..)` | The user asked to close it: its `TabsClose` was pressed, the middle mouse button was released over it, or Delete or Backspace while it has the keyboard focus. Only a tab with a `TabsClose` in it, never while `disabled`. The app removes the tab, and selects another if it was the selected one |

A trigger with a `TabsClose` in it is closable: Delete and Backspace close it while it has the keyboard focus, the
middle mouse button anywhere on it (as a browser's and an editor's tabs), and its
`accessibilityDescription`, when left out, is "Press Delete to close" (`close-tab-hint`, translatable). A trigger the
app removes while it has the keyboard focus gives the focus to the tab selected once the update has rendered, the one
the app selected in `onClose`, so the keyboard stays in the list and Delete again closes that one. Select the next tab,
else the one before, as tab strips do.

`onPress`, `onFocus` and `onBlur` are heard on the root, as Button's (button.md, NSH gaps G4): `nsh/base`'s `Tab`
reports its press without the data, and also when the arrows reach it. A trigger's state
is its `Tabs`' value, and `nsh/base`'s `Tab` is a tab for screen readers: no `selected`, `expanded` or `role` prop.

### `TabsClose`

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `accessibilityLabel` | `accessibility_label` | `string` | "Close" (`close`, translatable) | What screen readers call it; put the tab's name in it ("Close Report.pdf") |
| `hitSlop` | `hit_slop` | `number` \| `Partial<Edges>` (`EdgeInsets`) | 0 | How far outside its bounds presses still count, closing the tab (`nsh/base`'s type, as the trigger's): a larger target than its 16 points without a larger look. Around it, in its tab, a press selects the tab, so the slop takes those presses (see Decisions) |
| `iconClass` / `iconStyle` | `icon_class` / `icon_style` | | | The "×" |
| `class` / `style` | `class` / `style` | | | The button (visibility on hover, its place) |

Written in a `TabsTrigger`'s children, after its label. Being there makes the tab closable; a press on it reports the
trigger's `onClose` and does not select the tab. It is not a stop of Tab (the focused tab's Delete is the keyboard's
way); it is a button for screen readers, disabled with its tab. Outside a trigger it closes nothing (a debug build
warns). No events of its own: closing is the trigger's (`onClose`), where the tab's value is known.

### `TabsContent`

| TSX | Rust | Type | Description |
|---|---|---|---|
| `value` | `value` | `string` | The tab it belongs to |
| `accessibilityLabel` | `accessibility_label` | `string` | What screen readers call the panel, when its first heading does not name it (Accessibility) |
| `children` | `.child(..)` | elements | Made while selected, released otherwise |
| `class` / `style` | `class` / `style` | | The panel (`flex: 1`) |

A panel is a stop of Tab after its list (not beside a `role="radiogroup"` list, where it is no tab panel): see
Accessibility.

A `forceMount` (keeping a hidden panel's state) is not offered in P2: an app that must keep a panel's state keeps
it in its own signals, or shows and hides its own views with the value.

### Many tabs

By default a horizontal list is as long as its tabs, past its parent's end: the app puts it in a horizontal scroll view.
With `overflow="scroll"` (or `tabs-list-overflow` set to 2) the list scrolls the row itself, in a scroll view of its
own, no wider than its parent, without a scrollbar: the tab the user picks (a press, or an arrow reaching it) goes to
the middle of that view, so the tabs on both sides of it show; one near an end of the row goes as far as the view
scrolls. Only that view moves, not the scroll views around the list. A `value` the app sets does not scroll the row
(Decisions 18). `class` / `style` stay on the list, the row inside the scroll view; a `default` list does not fill its
parent there (`tabs-list-fill`).
With `overflow="menu"` (or, left out, `tabs-list-overflow` set to 1 by the host, as Material's and many desktop apps'
tab strips do), the tabs that do not fit leave the row for a "More" menu at its end:

- The list is no wider than its parent, and as wide while tabs are in the menu; `class` / `style` stay on the list,
  as without the menu (an app's `w-full` widens it, its `px-4` narrows the room). The room is inside the list's
  padding and border, the app's too, taken as wide at the end as before the first trigger. A `Tabs` in a parent
  that sizes to its content gives it no limit, so every tab fits.
- The triggers keep their own widths in the row (in the `default` look too, whose segments otherwise share it). A
  `metric` list keeps every tab: its tabs are equal columns sharing its width, so none is left out for want of room.
- As many tabs as fit stay, from the start, in the row's order (a tab made later, behind a condition, keeps its
  place); the selected one always does, in place of the last ones it needs room for. Each trigger is measured while
  it is in the row, and it alone: a view around it (a badge beside it) is not measured and stays in the row when
  the trigger goes to the menu, so with a menu what goes with a trigger goes inside it, as a child element (an
  icon, a badge) or its `count`.
- The "More" button has a trigger's look: "More" (`more-tabs`, translatable) and a chevron. Its menu lists the other
  tabs, by their `textValue` (else their `accessibilityLabel`, else their `value`), disabled ones disabled. Choosing
  one selects it, which brings it into the row.
- The arrows move between the tabs in the row; one in the menu is out of their reach until it is chosen.
- A vertical list, or a terminal, keeps every tab.

### Parts

| Part | What | Customize with |
|---|---|---|
| list | `nsh/base`'s tab list | `TabsList`'s `class` / `style` |
| trigger | `nsh/base`'s tab | `TabsTrigger`'s `class` / `style` |
| `label` | The text wrapping each string child of a trigger | `labelClass` / `labelStyle` |
| `icon` | A trigger's icon | `iconClass` / `iconStyle` |
| `count` | A trigger's `count` | `countClass` / `countStyle` |
| close | A trigger's `TabsClose` | `TabsClose`'s `class` / `style`, its "×" `iconClass` / `iconStyle` |
| content | A panel | `TabsContent`'s `class` / `style` |

## Examples

```tsx
import { signal } from "nsh";
import { Card, CardContent, Tabs, TabsContent, TabsList, TabsTrigger } from "nsh-ui";

const tab = signal("account");

<Tabs value={tab()} onChange={({ value }) => tab.set(value)} class="w-[400px]">
  <TabsList accessibilityLabel="Settings">
    <TabsTrigger value="account">Account</TabsTrigger>
    <TabsTrigger value="password">Password</TabsTrigger>
    <TabsTrigger value="billing" disabled>Billing</TabsTrigger>
  </TabsList>
  <TabsContent value="account">
    <Card><CardContent>{/* account form */}</CardContent></Card>
  </TabsContent>
  <TabsContent value="password">
    <Card><CardContent>{/* password form */}</CardContent></Card>
  </TabsContent>
</Tabs>

// Underlined, uncontrolled, small, with icons.
<Tabs defaultValue="overview">
  <TabsList variant="line" size="sm" accessibilityLabel="Views">
    <TabsTrigger value="overview" icon="layout-dashboard">Overview</TabsTrigger>
    <TabsTrigger value="activity" icon="activity">Activity</TabsTrigger>
  </TabsList>
  <TabsContent value="overview">{/* … */}</TabsContent>
  <TabsContent value="activity">{/* … */}</TabsContent>
</Tabs>

// Outlined pills, the tabs that do not fit in a "More" menu.
<Tabs defaultValue="all">
  <TabsList variant="outline" overflow="menu" accessibilityLabel="Kinds" class="w-full">
    <TabsTrigger value="all" textValue="All">All</TabsTrigger>
    <TabsTrigger value="documents" textValue="Documents">Documents</TabsTrigger>
    <TabsTrigger value="images" textValue="Images">Images</TabsTrigger>
  </TabsList>
</Tabs>

// Folder tabs the user closes.
<Tabs value={file()} onChange={({ value }) => file.set(value)}>
  <TabsList variant="enclosed" accessibilityLabel="Open files" class="w-full">
    {files().map((f) => (
      <TabsTrigger value={f.id} onClose={() => closeFile(f.id)}>
        {f.name}
        <TabsClose accessibilityLabel={`Close ${f.name}`} />
      </TabsTrigger>
    ))}
  </TabsList>
  {files().map((f) => <TabsContent value={f.id} class="border border-t-0">{/* … */}</TabsContent>)}
</Tabs>

// Vertical.
<Tabs defaultValue="general" orientation="vertical">
  <TabsList accessibilityLabel="Preferences">
    <TabsTrigger value="general">General</TabsTrigger>
    <TabsTrigger value="appearance">Appearance</TabsTrigger>
  </TabsList>
  <TabsContent value="general">{/* … */}</TabsContent>
  <TabsContent value="appearance">{/* … */}</TabsContent>
</Tabs>
```

```tsx
// Each tab shows a label above its count.
const queue = signal("pending");
<Tabs value={queue()} onChange={(e) => queue.set(e.value)}>
  <TabsList variant="metric" accessibilityLabel="Queues">
    <TabsTrigger value="pending" count="128"><Text>Pending</Text></TabsTrigger>
    <TabsTrigger value="today" count="56"><Text>Resolved today</Text></TabsTrigger>
    <TabsTrigger value="overdue" count="3"><Text>Overdue</Text></TabsTrigger>
  </TabsList>
</Tabs>
```

The icons named here are lucide names the library adds to `IconName` as needed.

```rust
use nsh_core::prelude::*;
use nsh_ui::{tabs, tabs_content, tabs_list, tabs_trigger, Size, TabsVariant};

let tab = signal(SharedString::from("account"));

tabs()
    .value(move || Some(tab.get()))
    .on_change(move |value: &SharedString| tab.set(value.clone()))
    .child(
        tabs_list()
            .variant(TabsVariant::Line)
            .size(Size::Sm)
            .accessibility_label("Settings")
            .child(tabs_trigger().value("account").child("Account"))
            .child(tabs_trigger().value("password").child("Password")),
    )
    .child(tabs_content().value("account").child(account_form()))
    .child(tabs_content().value("password").child(password_form()))
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `tabs-gap`, `tabs-list`, `tabs-list-border`, `tabs-list-radius`, `tabs-list-padding`, `tabs-list-height-xs`, `tabs-list-height-sm`, `tabs-list-height-md`, `tabs-list-height-lg`, `tabs-trigger-radius`, `tabs-trigger-padding-x`, `tabs-trigger-foreground`, `tabs-trigger-font-weight`, `tabs-trigger-selected-font-weight`, `tabs-trigger-hover-foreground`, `tabs-trigger-selected`, `tabs-trigger-selected-foreground`, `tabs-trigger-selected-border`, `tabs-trigger-selected-shadow`, `tabs-trigger-border-focus`, `tabs-trigger-ring`, `tabs-line-gap`, `tabs-line-border`, `tabs-line-indicator`, `tabs-line-indicator-width`, `tabs-line-selected`, `tabs-line-selected-foreground`, `tabs-enclosed-selected`, `tabs-enclosed-border`, `tabs-count-foreground`, `tabs-metric-border`, `tabs-metric-radius`, `tabs-metric-padding-x`, `tabs-metric-padding-y`, `tabs-metric-gap`, `tabs-metric-foreground`, `tabs-metric-count-foreground`, `tabs-metric-count-font-size`, `tabs-metric-hover`, `tabs-metric-selected-foreground`, `tabs-metric-indicator`, `tabs-metric-indicator-width`, `tabs-outline-gap`, `tabs-outline-radius`, `tabs-outline-padding-x-xs`, `tabs-outline-padding-x-sm`, `tabs-outline-padding-x-md`, `tabs-outline-padding-x-lg`, `tabs-outline-border`, `tabs-outline-hover`, `tabs-outline-selected-border`, `tabs-outline-selected-foreground`, `tabs-close-radius`, `tabs-close-hover`, `tabs-list-overflow`, `tabs-list-fill`.

## Full spec

[docs/components/tabs.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/tabs.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
