<!-- Generated from docs/tokens.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Tokens

Tokens are the one source of the library's look. Components hold no color literals and no scattered sizes: every
color and every size someone may want to tune is a token. Fixed geometric relationships (the gap between an icon and
its label growing with `size`) are functions in `foundation`, and those functions read tokens too.

## What NSH provides (the constraints)

- An NSH token is a color (a light and a dark value), a number (points, or unitless) or a font family. Shadows,
  gradients and easing curves cannot be tokens. Where a style needs one, the component draws it from color tokens that
  are transparent by default (`button-default-highlight`).
- A theme file is a `cssVars` object (`theme`, `light` and `dark` sections). `nsh.json`'s `"theme"` names it, over
  `nsh-base`'s default (the `neutral` palette). A name the theme adds is one of the app's own tokens.
- A surface has one set of tokens, and reading one subscribes: after `setTheme` / `set_tokens`, the bindings that read
  it run again. The core has no per-subtree tokens; this library scopes them itself ("Scopes" below).
- Tailwind classes and TSX's `token()` see only the tokens a theme file has; this library's derived defaults apply in
  its own components only. An app that wants `bg-button-default` in its own classes writes that token into its theme
  file (copied from `themes/default.json`).

## Three tiers

Names follow Tailwind 4's variables: kebab-case, without the leading `--`; a text tier's line height adds
Tailwind 4's `--line-height` (`text-sm--line-height`).

### 1. Seeds: a few knobs that move everything

| Token | Default | Derives |
|---|---|---|
| `radius` | 10 (0.625rem) | `radius-sm/md/lg/xl` |
| `spacing` | 4 | Paddings and gaps (Tailwind 4's `--spacing`) |
| `text-control` | 14 | The controls' `text-control-xs/sm/md/lg` and `icon-size-*` |
| `control-height` | 32 | `control-height-xs/sm/md/lg` with a pointer |
| `control-height-touch` | 40 | The same on a touch screen |
| `duration` | 150 (ms) | `duration-fast/slow` |
| `font-sans` / `font-mono` | The system's | Text |

`radius: 0` squares the whole library; `control-height: 28` makes it compact.

### 2. Semantic: roles

- **Colors**: the full set (`background`, `foreground`, `card`, `popover`, `primary`, `secondary`, `muted`,
  `accent`, each with its `-foreground`, `destructive`, `border`, `input`, `ring`, `chart-1..5`, `sidebar-*`), and
  this library's additions: `destructive-foreground`, `success` / `warning` / `info` with their `-foreground`,
  `overlay` (behind a modal) and `shadow` (the color of drop shadows).
- **Radii**: `radius-xs` = max(radius − 8, 0), `radius-sm` = radius − 4, `radius-md` = radius − 2, `radius-lg` =
  radius, `radius-xl` = radius + 4 (`radius-xs` is Tailwind's `rounded-xs`, for the smallest parts).
- **Control heights**: `control-height-xs/sm/md/lg` = control-height − 8 / − 4 / ± 0 / + 4 (24 / 28 / 32 / 36);
  `control-height-touch-xs/sm/md/lg` = control-height-touch − 8 / − 4 / ± 0 / + 8 (32 / 36 / 40 / 48).
  `touch-target` (44) is the smallest target on a touch screen: a smaller control gets a hit slop, not a larger look.
- **Type**: controls use `text-control-xs/sm/md/lg` = text-control − 2 / ± 0 / ± 0 / + 2 (12 / 14 / 14 / 16,
  by the control's `size`). `font-weight-medium` 500, `font-weight-semibold` 600. Other text takes a tier ("Text
  tiers" below).
- **Text tiers**: Tailwind's names and sizes, so they agree with NSH's Tailwind classes, one tier below them, and two
  roles. Each has its line height, named as Tailwind 4 names it (`<tier>--line-height`):

  | Tier | Size | Line height (`<tier>--line-height`) | For |
  |---|---|---|---|
  | `text-2xs` | 10 | size × 7/5 (14) | Badges' counts, tiny figures |
  | `text-xs` | 12 | size × 4/3 (16) | Captions, timestamps, hints |
  | `text-sm` | 14 | size × 10/7 (20) | |
  | `text-base` | 16 | size × 3/2 (24) | Small titles (with a weight) |
  | `text-lg` | 18 | size × 14/9 (28) | |
  | `text-xl` | 20 | size × 7/5 (28) | |
  | `text-2xl` | 24 | size × 4/3 (32) | Content titles |
  | `text-3xl` | 30 | size × 6/5 (36) | |
  | `text-body` | `text-sm` (14) | `text-sm--line-height` (20) | Body text |
  | `text-article` | `text-base` (16) | size × 7/4 (28) | The body of a long read: an article, a post |

  - The sizes have no seed: a design system whose scale differs sets each tier it changes. `text-2xs` is the one tier
    below Tailwind's scale.
  - A line height is the tier's size times Tailwind 4's ratio for it, so a tier whose size alone changes keeps
    Tailwind's proportion; a design system that pairs them otherwise sets the line height too. Line heights are
    lengths (`"text-sm--line-height": "22px"`), not Tailwind's unitless multiples.
  - `text-body` and `text-article` name a role, not a size: design systems put body text and long reads on different
    tiers (body text 14 in one, 16 in another; a long read's size off the scale), so content writes the role and a
    theme points it at a size. Body text follows `text-sm`, its line height included; a long read is `text-base`
    with a reading line height, 1.75 times its size as Tailwind Typography's `prose`.
  - This library's components pair their text's line height with its size through `foundation`'s
    `line_height(size)`, as Tailwind does (12→16, 13→18, 14→20, 16→24, 18→28); the tiers' line-height tokens are
    for an app's own text.
  - From NSH 0.10.0 the `text-*` and `rounded-*` steps' classes read the theme's tokens of their names: `text-sm` takes
    its size from `text-sm` and its line height from `text-sm--line-height`, `rounded-md` its radius from `radius-md`
    ([longbridge/nsh#5823](https://github.com/longbridge/nsh/pull/5823),
    [longbridge/nsh#5885](https://github.com/longbridge/nsh/pull/5885)); `text-sm/6` and `leading-*` still replace the
    line height; typed methods (`.text_sm()`) keep Tailwind's steps. NSH 0.9.0's steps are `nsh.json` `"tailwind"`'s or
    Tailwind's (`text-sm` 14 with its own line height, `rounded-md` 6), so there an app's own text names the tokens:
    `text-(length:--text-sm) leading-(--text-sm--line-height)`, `rounded-(--radius-md)`, or
    `token("text-sm--line-height")` in TSX.
- **Icons**: an icon in a control is paired with its type, `icon-size-xs/sm/md/lg` = text-control − 2 / ± 0 / + 2 /
  + 2 (12 / 14 / 16 / 16, by the control's `size`, buttons included). An icon without a size takes its control's; its
  color is its text's.
- **Lines and focus**: `border-width` 1, `ring-width` 3, `ring-opacity` 0.5 (`focus-visible:ring-ring/50
  ring-[3px]`).
- **Invalid**: `ring-invalid` = `destructive` at 20% (40% in dark): the ring of a focused invalid field.
- **States**: `opacity-disabled` 0.5. The press's sink is a scale: `scale-active` 0.97 for a control (a button, a
  toggle), `scale-active-sm` = 1 − (1 − scale-active) × 10/3 (0.9) for a small one (a checkbox, a radio, a tab's or a
  dialog's close button, a field's buttons). `-sm` names the small controls, not `size="sm"`: a small `Button` reads
  `scale-active`. `scale-active-sm` is kept between 0.8 and 1, so a deeper `scale-active` does not halve a checkbox,
  and one above 1 (a press that grows) leaves the small controls still; set `scale-active-sm` itself for either.
  `scale-active: 1` draws no sink anywhere, for a design system whose controls do not move when pressed; a held
  `Switch`'s thumb still stretches (its own motion, `switch.md`, not a sink).
- **Links**: `link-cursor` and `link-hover-underline`, 1 by default: the pointing hand over a link and its underline
  under the pointer, which a host turns off with 0 ("Host conventions" below).
- **Motion**: `duration-fast` = duration × 2/3, `duration-slow` = duration × 5/3; derived durations are whole
  milliseconds (rounded). Easing curves are fixed in `foundation`; with reduced motion a press does not scale and
  transitions take no time.
- **Shadows**: the geometry of each tier is fixed in `foundation` (`xs`, `sm`, `md`, `lg`, as Tailwind's), colored
  with the `shadow` token. A component picks a tier with its number token `<component>-shadow`: 0 none, 1 `xs`,
  2 `sm`, 3 `md`, 4 `lg`.

### 3. Component tokens: one kind of component

Names: `<component>[-<variant>][-<part>]-<property>[-<state>]`. Colors follow one rule: a fill is the bare name, the
text on it `-foreground`, an edge `-border`. The only state suffixes are `-hover`, `-active`, `-focus`, `-invalid` and
`-disabled`.

- A control's form (`checked`, `indeterminate`, `open`) goes where a variant goes, not in a state suffix:
  `checkbox-checked-border`, `switch-checked-thumb`.
- The control itself (a box, a track, a ring) has the bare name; a secondary part adds its name (`switch-thumb`,
  `radio-group-item-dot`).
- Where a bare name is a semantic token: if it means the same, the component uses the semantic token and declares
  none (`card`, `card-foreground`; declaring it would refer to itself); if not, it adds `-background` (`input` is
  the semantic edge color of fields, so a field's fill is `input-background`).
- Focus tokens are `<component>-border-focus` (the edge while focused), `<component>-ring` (the ring) and
  `<component>-ring-invalid` (`ring-invalid` by default).
- Kinds: colors; lengths (type sizes, radii, sizes, gaps, in points); numbers (milliseconds, tiers, opacities,
  scales).

For example:

```
button-radius              = radius-md
button-height-sm           = control-height-sm (control-height-touch-sm on a touch screen)
button-default             = primary
button-default-foreground  = primary-foreground
button-default-hover       = button-default at 90%
button-outline-border      = border (input in dark)
input-border               = input
card-radius                = radius-xl
card-shadow                = 2 (sm)
```

Families share one set of tokens instead of each declaring its own: fields read `input-*` (`foundation::field`),
popup surfaces read `popover-*` (`foundation::popup`), menu-like lists read `menu-*` (`foundation::menu`), the
library's scroll bars read `scrollbar-*` (`foundation::scrollbar`). The family's owner declares them; a member adds
tokens only for what it alone has (`select-trigger-hover`).

Each component's tokens are listed in its spec (`docs/components/<component>.md`) in a block generated from its
`tokens!` (`<!-- tokens:<component> -->`), with the columns `| Token | Type | Derived default | Value |`: the derived
default as an expression (`light_dark(a, b)`, `pointer_touch(a, b)`, `a × 90%`, `color-mix(in oklab, var(--a) 60%, var(--b))`, `spacing × 2`, `max(a, b)`,
`min(a, b)`), the value as it
resolves on `nsh-base`'s default theme, with its touch value. Notes go in a paragraph under the table. A test keeps
the block and the code the same.

## Scopes

```tsx
<ThemeScope tokens={{ primary: "#2563eb", "button-radius": "0px" }} appearance="dark">
  {/* this library's components in here use these values, in dark */}
</ThemeScope>
```

- `tokens`: CSS values (colors, `px` / `rem`, numbers); one that does not parse is ignored with a warning. Scopes
  nest, the inner one winning.
- `fallback`: values written as `tokens`, read after the app's instead of before them (3 of
  [Resolution](https://github.com/native-shell/nsh-ui/blob/main/docs/tokens.md#resolution)): what a scope's `tokens` or the app's theme sets wins, and the fallback takes the place
  of the derived default alone. An app built with a preset of its own and run in several hosts puts the preset here,
  so a host whose theme sets `button-radius` is followed and one whose theme does not gets the preset's. Fallbacks
  nest as `tokens` do, the inner one winning, and every scope's `tokens` go over every fallback. An app value equal
  to the token's derived default is the default copied (as in Resolution) and gives way to the fallback. A token with
  no derived default (a seed such as `radius`, a base color such as `primary`) is set by NSH's own theme in every app,
  so a fallback for it is never read: a preset in `fallback` sets component tokens. On a touch screen a fallback's
  `<name>-touch` wins over its `<name>`, and neither over a `<name>` the app sets. A fallback's value counts as set
  where a component tells a set value from its default (`checkbox-radius`).
- `surface`: paints the scope with `background` and its text with `foreground`, so a part forced to dark is not left
  on the app's light page.
- `appearance`: `"light"`, `"dark"`, or unset (the app's). When set, this library takes both values of a color from
  that appearance. What this library does not draw (the app's own Tailwind classes, NSH's native controls) is not
  affected.
- A `ThemeScope` is a plain view the app's `class` and `style` lay out. Its scope reaches what is made inside it,
  however deep, overlays opened from inside it included.

### A scope without a view (Rust)

A Rust component that wraps this library's components (another component library's button built on `Button`) would
need a `ThemeScope` around every instance: a layout node of its own, the instance's size constraints moved onto it.
It provides the scope in its own body instead:

```rust
use std::sync::LazyLock;
use nsh_ui::{ButtonVariant, ScopeTokens, button, provide_theme_scope};

/// One table for every instance: parsed once, shared by all of them.
static TOOLBAR: LazyLock<ScopeTokens> =
    LazyLock::new(|| ScopeTokens::new().set("button-radius", "0px").set("control-height", 28));

#[component]
fn ToolbarButton(props: ToolbarButtonProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    provide_theme_scope(TOOLBAR.clone());
    button().variant(ButtonVariant::Ghost).child(props.children)
}
```

- `provide_theme_scope(tokens)` provides the scope to what the current component makes after the call, however deep,
  and returns its [`Theme`](https://github.com/native-shell/nsh-ui/blob/main/docs/tokens.md#resolution). It adds no view. `provide_theme_scope_with(tokens, appearance)` also forces
  an appearance (`ThemeAppearance::Dark`; `None` keeps the one around it), the option as an argument of a `_with`
  function as NSH's Rust functions take theirs. `ThemeScope` is `provide_theme_scope_with` and a view.
- The rules are `ThemeScope`'s: the same resolution order; scopes nest with `ThemeScope`s and with each other, the
  inner one winning and the outer one's other values kept; defaults derived inside it follow it (`button-default`
  follows its `primary`, an app value equal to a default too); overlays opened from inside it read it.
- Each argument takes what `ThemeScope`'s setter of the same name takes (NSH's `IntoProp`, as every component's prop
  setter): a value, a signal, memo or prop of it (`props.tokens` of a wrapper passed on), or a closure returning one;
  a change reaches what read it.
- It paints nothing. A wrapper that wants `surface`'s look paints its own root with the returned `Theme`
  (`t.color(BACKGROUND)`).
- It takes no fallback: a fallback is a preset under a whole app or region, one `ThemeScope`, not a look every
  instance of a wrapper carries.
- **Cost.** A `ScopeTokens` is parsed once, when it is first read, and its clones share that parse: one table kept by
  the wrapper (a `static`, a value made once) is parsed once however many instances read it. Each instance adds at most
  one small node pointing at the shared values and at the scope around it; nothing is copied. A changed table (`set`, a
  new value) is parsed again, once.
- **Rust only.** A TSX component provides a native component's context only by making an element, so a TSX app keeps
  `ThemeScope`: one around a whole list or region scopes every instance in it with a single view and a single parse,
  and one instance's look goes through `class` and `style`. A `tokens` object passed to many `ThemeScope`s is
  converted, and parsed, once per `ThemeScope`.

## Theme files

- `themes/default.json`: every token at its default, with references. Both a reference and a starting point.
  Derived lengths are written as `calc(...)`, even a single reference (`calc(var(--x))`), derived colors as `var()`
  and `color-mix()`. NSH reads every entry, so `setTheme` takes the file whole and an app's Tailwind classes see
  every token in it. No number token is named `font-*` (`font-weight-*` aside): NSH reads such a name in a theme
  file as a font family, so the controls' type is `text-control`, in Tailwind 4's `--text-*` namespace.
- The items of the [style registry](https://github.com/native-shell/nsh-ui/blob/main/docs/tokens.md#style-registry): the library's styles and color themes, each a theme file ready to
  use as it is.
- An app points `nsh.json`'s `"theme"` at its own file and writes only the tokens it changes; to use this library's
  tokens in its Tailwind classes, it copies their entries too.

## Host conventions

An app built once runs in several hosts: a desktop app, a web page, a phone app. Some of what differs between them is
not a value but whether a part is drawn at all, or how a component behaves: whether a menu row leads with an icon,
whether a link underlines under the pointer. These are tokens too, so a host sets them once in the theme it gives its
apps, and neither the app nor a component checks which platform it runs on. Each is a number: a switch (1 on, 0 off)
or a choice coded as 0, 1, 2. The default is the look before the token, so a theme that sets none sees no change.

A token of this kind is made only where the platforms' own guidelines (Apple's Human Interface Guidelines for macOS and
iOS, Material 3, Fluent, and on the web WAI-ARIA's patterns and shadcn/ui) do the same thing differently. What they all
do alike, what the system decides (the scroll bars' showing, reduced motion), what the input decides (no hover on a
touch screen), what a screen chooses (a variant, a dialog that must not close on the overlay) and what accessibility
requires (a visible focus) are not tokens of this kind.

They are named as other tokens are (`<component>[-<variant>][-<part>]-<property>[-<state>]`), the property being what
they switch, so none reads as a color: whether a part is drawn at all ends in **`-visible`**
(`menu-item-icon-visible`, beside `menu-item-icon-foreground`, the icon's color); a look shown in a state ends in what
it shows (`link-hover-underline`, `accordion-trigger-hover-underline`); a choice of cursor is `-cursor`.

<!-- host-conventions -->
| Switch | Default | 0 (`Off`) | 1 (`On`) | Read by |
|---|---|---|---|---|
| `menu-item-icon-visible` | 1 | No leading icon, leading element or `inset` blank in a menu row | A menu row's leading icon, leading element and `inset` blank | `DropdownMenu`, `ContextMenu` |
| `menu-group-separator-visible` | 1 | No line, and no space, between a menu's groups | A line between a menu's groups | `DropdownMenu`, `ContextMenu`, `Command` |
| `menu-shortcut-visible` | 1 | No keyboard shortcut at a row's end | A row's keyboard shortcut at its end | `DropdownMenu`, `ContextMenu`, `Command` |
| `link-cursor` | 1 | The arrow over a link | The pointing hand over a link | `Button`, `BreadcrumbLink` |
| `link-hover-underline` | 1 | No underline on a link under the pointer | A link underlines under the pointer | `Button` |
| `accordion-trigger-hover-underline` | 1 | No underline on an accordion's title under the pointer | An accordion's title underlines under the pointer | `AccordionTrigger` |
| `dialog-close-button-visible` | 1 | No "×", whatever `closeButton` says | The "×" at the top right | `DialogContent` |
| `sheet-close-button-visible` | 1 | No "×", whatever `closeButton` says | The "×" at the top right | `SheetContent` |
| `dialog-close-tooltip-visible` | 0 | No tooltip on the "×" | "Close" in a tooltip over the "×" under the pointer | `DialogContent` |
| `sheet-close-tooltip-visible` | 0 | No tooltip on the "×" | "Close" in a tooltip over the "×" under the pointer | `SheetContent`, `DatePicker` |
| `table-row-stripe-visible` | 0 | No row filled; lines divide the rows | Every other body row filled with `table-row-stripe` | `TableRow`, `DataTable` |
| `input-clear-button-visible` | 0 | No clear button (when `cleanable` is left out) | A button at the field's end that clears its text, while it holds some | `Input` |
| `menu-sheet-header-visible` | 0 | No header row in a list's sheet | A header row at the top of a list's sheet: its title, and the "×" if shown | `DatePicker` |
| `menu-sheet-close-button-visible` | 0 | No "×" in a list's sheet's header | A "×" at the end of a list's sheet's header, closing it without a choice | `DatePicker` |
| `menu-sheet-grabber-visible` | 0 | No grabber on a list's sheet | A grabber at the top of a list's sheet | `DatePicker` |
| `tabs-list-fill` | 0 | A segmented list is as wide as its tabs | A segmented list is as wide as its parent, its tabs sharing the width equally | `TabsList` |
| `sheet-safe-area-overlap` | 0 | A bottom sheet's bottom padding comes after the bottom safe area | A bottom sheet's bottom padding and the bottom safe area overlap: the larger is the room under its buttons | `SheetFooter`, `DialogContent`, `AlertDialogContent` |

#### `dialog-header-align`

Rust `DialogHeaderAlign`; read by `DialogHeader`, `AlertDialogHeader`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Auto` | Centered on a window narrower than 640, start-aligned from 640 and in a bottom sheet | ✓ |
| 1 | `Start` | Start-aligned |  |
| 2 | `Center` | Centered |  |

#### `dialog-footer-layout`

Rust `DialogFooterLayout`; read by `DialogFooter`, `AlertDialogFooter`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Auto` | A column on a window narrower than 640, a row at the end from 640 | ✓ |
| 1 | `Row` | A row at the end |  |
| 2 | `Fill` | A row of buttons sharing the panel's width |  |
| 3 | `Column` | A column, each button as wide as the panel |  |

#### `dialog-footer-order`

Rust `DialogFooterOrder`; read by `DialogFooter`, `AlertDialogFooter`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `AsWritten` | As written: the confirming button at a row's end, a column's top | ✓ |
| 1 | `Reversed` | Reversed: the confirming button at a row's start, a column's bottom |  |

#### `dialog-presentation`

Rust `DialogPresentation`; read by `DialogContent`, `AlertDialogContent`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Center` | A centered panel, on every device | ✓ |
| 1 | `Sheet` | A bottom sheet, on every device |  |
| 2 | `Auto` | A bottom sheet on a touch screen in a compact width (a phone), a centered panel on the desktops and in a regular width (a tablet) |  |

#### `sheet-footer-layout`

Rust `SheetFooterLayout`; read by `SheetFooter`, `DialogFooter`, `AlertDialogFooter`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Auto` | A column on a window narrower than 640, a row at the end from 640 |  |
| 1 | `Row` | A row at the end |  |
| 2 | `Fill` | A row of buttons sharing the panel's width |  |
| 3 | `Column` | A column, each button as wide as the panel, the first on top | ✓ |

#### `toast-placement`

Rust `ToastPlacement`; read by `Toaster`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `TopLeft` | The top left corner |  |
| 1 | `TopCenter` | The middle of the top edge |  |
| 2 | `TopRight` | The top right corner |  |
| 3 | `BottomLeft` | The bottom left corner |  |
| 4 | `BottomCenter` | The middle of the bottom edge |  |
| 5 | `BottomRight` | The bottom right corner | ✓ |

#### `toast-close-button-visible`

Rust `ToastCloseButton`; read by `Toaster`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Hidden` | No "×" | ✓ |
| 1 | `Shown` | A "×" |  |
| 2 | `OnHover` | A "×" shown while the pointer is on the toast or the keyboard focus on it (shown on touch screens) |  |

#### `toast-motion`

Rust `ToastEntrance`; read by `Toaster`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Slide` | In from the stack's edge with a fade | ✓ |
| 1 | `Drop` | Down from above, growing from 80 % on a spring |  |

#### `menu-item-icon-side`

Rust `MenuItemIconSide`; read by `DropdownMenu`, `ContextMenu`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Start` | A row's `icon` before its label | ✓ |
| 1 | `End` | A row's `icon` after its label and shortcut |  |

#### `menu-item-check-side`

Rust `MenuItemCheckSide`; read by `DropdownMenu`, `ContextMenu`, `Select`, `Combobox`, `Command`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `End` | A row's check at its end | ✓ |
| 1 | `Start` | A row's check before its label |  |

#### `menu-presentation`

Rust `MenuPresentation`; read by `DropdownMenu`, `ContextMenu`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Auto` | A sheet at the bottom of a phone, a popup elsewhere | ✓ |
| 1 | `Popover` | Always a popup |  |
| 2 | `Sheet` | Always a sheet |  |

#### `menu-list-presentation`

Rust `ListPresentation`; read by `Select`, `Combobox`, `DatePicker`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Auto` | A sheet on every touch screen, a popup on a desktop | ✓ |
| 1 | `Popover` | Always a popup |  |
| 2 | `Sheet` | Always a sheet |  |

#### `select-cover`

Rust `SelectCover`; read by `Select`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Auto` | The platform's way: over the trigger on macOS, below it elsewhere | ✓ |
| 1 | `Over` | Over the trigger, the chosen row on it |  |
| 2 | `Below` | Below the trigger (above it where there is no room) |  |

#### `select-trigger-icon`

Rust `SelectTriggerIcon`; read by `Select`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `ChevronDown` | A chevron down | ✓ |
| 1 | `ChevronsUpDown` | Chevrons up and down |  |

#### `date-picker-icon-side`

Rust `DatePickerIconSide`; read by `DatePicker`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Start` | The calendar icon before the value | ✓ |
| 1 | `End` | The calendar icon after the value |  |

#### `number-input-controls`

Rust `NumberInputControls`; read by `NumberInput`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Ends` | A minus before the field and a plus after it | ✓ |
| 1 | `Right` | A column after the field, a chevron up over a chevron down |  |

#### `accordion-trigger-icon-side`

Rust `AccordionTriggerIconSide`; read by `AccordionTrigger`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `End` | At the title's end, a chevron down that turns up while open | ✓ |
| 1 | `Start` | Before the title, a chevron right that turns down while open |  |

#### `tabs-list-overflow`

Rust `TabsListOverflow`; read by `TabsList`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Visible` | Every tab stays in the row, past its parent's end, for the app's scroll view | ✓ |
| 1 | `Menu` | The tabs that do not fit go to a "More" menu at the row's end |  |
| 2 | `Scroll` | The row scrolls in the list's own scroll view, a picked tab going to its middle |  |

#### `radio-group-item-indicator`

Rust `RadioGroupItemIndicator`; read by `RadioGroupItem`.

| Value | Name | Draws | Default |
|---|---|---|---|
| 0 | `Circle` | A circle, with a dot in it while checked | ✓ |
| 1 | `Check` | A check while checked, and no circle (no edge, fill or shadow) |  |
<!-- /host-conventions -->

- Where a component has a prop for what a token here decides, the prop is one of two kinds (api-design.md D6), by
  whether a screen has a good reason to turn the part on, or to pick a value, whatever the host's convention:
  - A platform's convention only (`DialogContent`'s, `SheetContent`'s, `Toaster`'s and a toast's `closeButton`): the
    prop can only take the part away. `false` leaves it out, and `true`, its default, leaves it to the token. Where
    toasts stack (`toast-placement`) has no prop; a screen that needs another value sets the token in a `ThemeScope`.
  - A screen's choice (`NumberInput`'s `controlsRight`, a compact control in a table cell; `DataTable`'s `stripe`,
    a table that wants its rows told apart; `Input`'s `cleanable`, a search or filter field; `TabsList`'s
    `overflow`, a list whose tabs must all stay in sight): the prop is optional. Left out, the token decides; given,
    the prop wins.
- They are read in bindings: a theme or a `ThemeScope` that changes one changes what is on screen, an open menu
  included. `number-input-controls` and `input-clear-button-visible` change which elements a field is made of, and
  `tabs-list-overflow` whether a list measures its tabs for a menu, so they are read when the field or the list is
  made.
- `link-cursor` and `link-hover-underline` are about real links only: `Button`'s `link` variant and a
  `BreadcrumbLink`. An app's own pressable text or card is the app's to draw.
- A host that sets `link-hover-underline` to 0 tells links apart from the text around them some other way (a color
  with enough contrast, a weight): WCAG 1.4.1 asks that a link in running text not be told apart by color alone.
  `Button`'s `link` variant and a breadcrumb's links stand apart from running text, so the token takes away only
  their hover underline.

### Setting them from a host

A host writes a convention by its name, not as a bare number. The tables above and
[`docs/host-conventions.json`](https://raw.githubusercontent.com/native-shell/nsh-ui/main/docs/host-conventions.json),
a machine-readable list of the same, are generated from the code (`NSH_UI_WRITE=1 cargo test --test
host_conventions` regenerates them; the test fails while they are out of date). The file is an object with a `name` (the
list's title, `"nsh-ui host conventions"`) and `tokens`, an entry per token: its `name`, its `kind` (`switch` or
`choice`), the Rust `enum` of a choice, its `doc`, its `values` (each a `value`, an UpperCamelCase `name`, the Rust
variant's, `Off` and `On` for a switch, and a `doc`), its `default` and the components that read it (`read_by`). It has
no version of its own: it is the library's at the commit or release tag it is read at, and what it holds only grows
within a release line, `0.2.x` (the numbers below), so a host that pins a release reads the file at that release's tag.

A choice's numbers are its Rust enum's discriminants, written out (`TopLeft = 0`). Where a prop chooses the same
thing, the enum is that prop's own, so the token's numbers are the prop's values in order. The numbers are public API:
a value is never renumbered or reordered, and a new one takes the next number. A theme's value is the number as a
string (`"1"`).

- **Rust**: `HostConventions` (at the crate root) has a field for each convention, an `Option` that is `None` by
  default, and a setter of the same name. `to_tokens()` gives the ones set as a theme's `(name, value)` pairs, for the
  theme the host gives its apps; `scope_tokens()` gives them as a `ThemeScope`'s; `defaults()` sets each to its
  default. A switch is a `bool`. A choice is an enum that implements `HostConvention`: `TOKEN` (the token's name),
  `to_token_value()` and `from_token_value()`. The trait is sealed: the library's enums alone implement it.

  ```rust
  let tokens = HostConventions::default()
      .menu_shortcut_visible(false)
      .link_cursor(false)
      .to_tokens(); // [("menu-shortcut-visible", "0"), ("link-cursor", "0")]
  ```

- **Other languages** (a TSX package, a Swift or Kotlin host): write the numbers the tables give. The library ships
  no constants for them (NSH's registry exports no constants to TypeScript either); a host that wants named
  constants generates them from [`docs/host-conventions.json`](https://raw.githubusercontent.com/native-shell/nsh-ui/main/docs/host-conventions.json).

How a read resolves and how the library declares its tokens: [docs/tokens.md](https://github.com/native-shell/nsh-ui/blob/main/docs/tokens.md).
