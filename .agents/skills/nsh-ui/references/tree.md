<!-- Generated from docs/components/tree.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# Tree

## Usage

- A hierarchy the user browses and picks one item from: files and folders, the sections and pages of a settings
  sidebar or a documentation site, an outline of a document, nested categories, an organization chart as a list.
- Hundreds or thousands of items: only the rows in view are made, and the children of a collapsed folder never are.
- Search terms: tree, tree view, file tree, file explorer, folder tree, outline, nested list, hierarchy, navigator,
  sidebar tree, expandable list, collapsible list, disclosure list.

## When not to use

| Need | Use instead |
|---|---|
| A flat list, or rows with columns (sizes, dates) | [DataTable](data-table.md), [Table](table.md) |
| A few sections of a page that expand and collapse | `nsh/base`'s `Accordion` / `Collapsible` |
| One value of a form from nested options | [Select](select.md) with groups, [Combobox](combobox.md) |
| Commands in submenus | [DropdownMenu](dropdown-menu.md) |
| Where the current page sits | `Breadcrumb` |
| Checking several items, reordering them by dragging | Not yet: checkboxes in rows and drag-to-reorder are out of this component's scope |

## API

### Props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `items` | `items` | `TreeItem[]` / `Vec<TreeItem>` | `[]` | The items at the top, each with the items under it: `{ id, label, children?, expandable?, disabled? }` (`nsh/base`'s type). `id` is the app's and unique in the tree |
| `expanded` | `expanded` | `string[] \| null` | Uncontrolled | The `id`s of the expanded items; the app sets them in `onExpandedChange` |
| `defaultExpanded` | `default_expanded` | `string[]` | `[]` | The expanded items at first, while uncontrolled |
| `selected` | `selected` | `string \| null` / `SelectValue` | Uncontrolled | The selected item's `id`, `null` for none; the app sets it in `onSelectedChange` |
| `defaultSelected` | `default_selected` | `string` | — | The selected item at first, while uncontrolled |
| `disabled` | `disabled` | `boolean` | `false` | No item takes presses or keys, the tree is no stop of the keyboard focus, every row is dimmed |
| `size` | `size` | `Size` | `"md"` | The rows' height, text, chevron and icons, and the indentation: see Variants and sizes |
| `guides` | `guides` | `boolean` | `true` | The indentation guides: a line down each level, from a folder to its last shown descendant |
| `renderItem` | `render_item` | `(entry: TreeEntry) => element` / `Renderer<TreeEntry>` | — | A row's content in place of its label (an icon and a label, a badge, a count); the library still draws the row, its indentation, guides and chevron. `entry` is what the item is (`id`, `label`, `depth`, `folder`, `disabled`), never its state. Return one row (`<View class="min-w-0 flex-1 flex-row items-center gap-2">`): it fills the room after the chevron. Give a text that truncates `min-w-0 flex-1` as well (NSH gaps 2). Read as each row's content is made: rows in view keep the content they were made with (NSH gaps 3) |
| `empty` | `empty` | element (slot) | — | What shows instead of the rows while none does (no items, a filter that left none) |
| `accessibilityLabel` | `accessibility_label` | `string` | — | What screen readers call the tree |
| `class` / `style` | `class` / `style` | | | The root: its size (a height, `flex-1`), so its rows scroll and only those in view are made |
| `listClass` / `listStyle` | `list_class` / `list_style` | | | The scroll view of the rows inside the root (`nsh/base`'s): its padding |
| `itemClass` / `itemStyle` | `item_class` / `item_style` | | | Each row: `itemClass` after the library's classes (its height, padding, corners, text and the `hover:`, `aria-selected:`, `focus-visible:`, `disabled:` states), so it overrides any of them; `itemStyle` (text styles too) is the row's inline style and wins over every class |

Not exposed, though `nsh/base` has them: `reveal` (a spring moving the rows after an expanded or collapsed folder;
the library's rows move at once, Decisions 4) and `header` (a slot above the rows, scrolling with them; nothing
here needs it yet, and it can be added without breaking anything).

### Events

| TSX | Rust (`TreeEvent`) | Payload | When |
|---|---|---|---|
| `onExpandedChange` | `ExpandedChange(Vec<SharedString>)` | `{ expanded: string[] }` | The user expanded or collapsed an item (a press, Return or Space, Right or Left, `revealItem`): the expanded ids as they would be |
| `onSelectedChange` | `SelectedChange(SharedString)` | `{ selected: string }` | The user selected another item (a press, the arrows, Home or End, typeahead) |
| `onExpand` / `onCollapse` | `Expand(SharedString)` / `Collapse(SharedString)` | `{ id: string }` | The user expanded / collapsed the item, after `onExpandedChange` |
| `onAction` | `Action(SharedString)` | `{ id: string }` | The user acted on the item: Return on a selected leaf, or a double press on any item. Open a file here, not in `onSelectedChange`, which the arrows report row by row |

`nsh/base`'s events, forwarded with their names and payloads (A1, E6).

### Ref

TSX: `ref={files}` gives a `TreeRef`; Rust: a `ComponentRef<Tree>`, whose `api::<TreeApi>()` has the methods.

| Method | Notes |
|---|---|
| `focus()` | Takes the keyboard focus, as Tab reaching the tree does |
| `revealItem(id)` | Expands the folders above the item (reported by `onExpandedChange` and `onExpand`) and scrolls its row into view; an unknown id does nothing and is logged |

### Types

`TreeItem` and `TreeEntry` are `nsh/base`'s, re-exported (`nsh_ui::TreeItem`; in TSX, `import { type TreeItem }
from "nsh-ui"`). `TreeItem::new(id, label)` with `.child(..)`, `.children(..)`, `.expandable(..)` and
`.disabled(..)` builds one in Rust.

### Parts

| Part | What | Customize with |
|---|---|---|
| root | `nsh/base`'s root: the `tree`, one stop of the keyboard focus | `class` / `style` |
| list | The scroll view of the rows | `listClass` / `listStyle` |
| item | Each row: its fill, text, corners and focus ring; its content (lanes, chevron, label) | `itemClass` / `itemStyle`, `renderItem` |

The chevron and the guides take no class or style of their own: their colors are tokens (`tree-item-chevron-foreground`,
`tree-guide`, a `ThemeScope` for one tree), and `guides={false}` removes the guides.

## Examples

```tsx
import { signal, Text, View } from "nsh";
import { Icon, Tree, type TreeItem } from "nsh-ui";

const files: TreeItem[] = [
  {
    id: "src",
    label: "src",
    children: [
      { id: "src/main.rs", label: "main.rs" },
      { id: "src/ui", label: "ui", children: [{ id: "src/ui/tree.rs", label: "tree.rs" }] },
    ],
  },
  { id: "README.md", label: "README.md" },
];

const open = signal<string[]>(["src"]);
const file = signal<string | null>("src/main.rs");

<Tree
  class="h-[320px] w-[240px]"
  size="sm"
  items={files}
  expanded={open()}
  onExpandedChange={({ expanded }) => open.set(expanded)}
  selected={file()}
  onSelectedChange={({ selected }) => file.set(selected)}
  onAction={({ id }) => openFile(id)}
  renderItem={(entry) => (
    <View class="min-w-0 flex-1 flex-row items-center gap-2">
      <Icon name={entry.folder ? "folder" : "file"} />
      <Text class="min-w-0 flex-1 truncate">{entry.label}</Text>
    </View>
  )}
  accessibilityLabel="Files"
/>

// Uncontrolled, without guides: a settings sidebar.
<Tree class="w-[220px]" items={sections} defaultExpanded={["account"]} defaultSelected="profile" guides={false} accessibilityLabel="Settings" />
```

```rust
use nsh_core::prelude::*;
use nsh_ui::{Size, TreeItem, tree};

let file = signal(Some(SharedString::from("src/main.rs")));

tree()
    .app_class(Some("h-[320px] w-[240px]".into()))
    .size(Size::Sm)
    .items(vec![
        TreeItem::new("src", "src")
            .child(TreeItem::new("src/main.rs", "main.rs"))
            .child(TreeItem::new("src/ui", "ui").child(TreeItem::new("src/ui/tree.rs", "tree.rs"))),
        TreeItem::new("README.md", "README.md"),
    ])
    .default_expanded(vec![SharedString::from("src")])
    .selected(move || file.get())
    .on_selected_change(move |id: &SharedString| file.set(Some(id.clone())))
    .accessibility_label("Files");
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `tree-item-height-xs`, `tree-item-height-sm`, `tree-item-height-md`, `tree-item-height-lg`, `tree-item-padding-x`, `tree-item-gap`, `tree-item-radius`, `tree-item-hover`, `tree-item-selected`, `tree-item-selected-foreground`, `tree-item-chevron-foreground`, `tree-item-ring`, `tree-guide`.

## Full spec

[docs/components/tree.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/tree.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
