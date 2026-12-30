<!-- Generated from docs/components/file-upload.md by `NSH_UI_WRITE=1 cargo test --test skill`: edit that file, not this one. -->

# FileUpload

## Usage

- An attachment field in a form: a dropzone, then the list of the files chosen with a remove button each.
- A few photos beside each other: their thumbnails (the app's) and a tile with a "+" and a count ("1/3").
- "Upload more" once files are chosen: a small dropzone, one row high, under the list.
- Search terms: file upload, file input, file picker, attachment, dropzone, drop area, drag and drop files, upload
  area, choose files, browse files, add photos.

## When not to use

| Need | Use instead |
|---|---|
| A file pasted into a text field (a screenshot) | `Input`'s or `Textarea`'s `onPaste` |
| A command that opens a picker from a menu or a toolbar | A `Button` or a menu item whose press calls NSH's `pickFiles` |
| A folder to open, a path to save to | NSH's `pickPaths`, `pickSavePath` |
| How far an upload has gone | `Progress`, beside the item (the app's) |
| An empty list with a call to add files, without picking or drops | `Empty` |

## API

| Component | TSX | Rust | Takes | Description |
|---|---|---|---|---|
| `FileUpload` | `<FileUpload>` | `file_upload()` | The props and event below, `children`, `class`, `style` | The root: options, state, `onFiles`; a column of its parts |
| `FileUploadDropzone` | `<FileUploadDropzone>` | `file_upload_dropzone()` | The prop below, `children`, `class`, `style` | The dashed area: press to pick, drop files on it |
| `FileUploadTitle` | `<FileUploadTitle>` | `file_upload_title()` | `children`, `class`, `style` | The dropzone's title |
| `FileUploadDescription` | `<FileUploadDescription>` | `file_upload_description()` | Same | The dropzone's description; hidden at `sm` |
| `FileUploadTrigger` | `<FileUploadTrigger>` | `file_upload_trigger()` | The prop below, `children`, `class`, `style` | The square tile with a "+": press to pick, drop files on it |
| `FileUploadList` | `<FileUploadList>` | `file_upload_list()` | `children`, `class`, `style` | The files chosen, announced as a list |
| `FileUploadItem` | `<FileUploadItem>` | `file_upload_item()` | The props and events below, `children`, `class`, `style` | A file chosen |

### `FileUpload` props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `accept` | `accept` | `FileUploadFilter[]` (`Vec<FileUploadFilter>`: `{ name, extensions }`) | `[]`: any file | The file types accepted: offered by the picker (shown by `name`), kept to on a drop by each file's extension ("Implementation"). `extensions` are without the dot (`"pdf"`, `".pdf"` and `"*.pdf"` also work), any case; a filter left without any (none given, or `"*"` alone) is left out |
| `multiple` | `multiple` | `boolean` | `false` | The user may choose several files at once; otherwise one |
| `limit` | `limit` | `number` | `0` | With `multiple`, at most this many at once (0: as many as NSH allows, 100) |
| `maxSize` | `max_size` | `number` \| `null` (`Option<u64>`) | `null`: NSH's limit (256 MiB) | Files larger than this many bytes are not read: `onFiles` gives them in `tooLarge`, without their bytes |
| `disabled` | `disabled` | `boolean` | `false` | No press, no drop; the dropzone and the tile are dimmed and announced as dimmed |
| `invalid` | `invalid` | `boolean` | `false` | The app's checks failed: the dropzone and the tile take a `destructive` edge (and the `ring-invalid` ring while focused) |
| `loading` | `loading` | `boolean` | `false` | The files are being handled: no press, no drop, not dimmed; a spinner in place of the icon; announced as busy |
| `children` | `.child(..)` | elements | | A `FileUploadDropzone` or a `FileUploadTrigger`, a `FileUploadList` |

### `FileUpload` events

| TSX | Rust (`FileUploadEvent`) | Payload | When |
|---|---|---|---|
| `onFiles` | `Files(FileUploadFiles)` / `.on_files(move \|e: &FileUploadFiles\| ..)` | `{ files, tooLarge, uris }` | The user chose files: picked them, or dropped them (what was kept: "Implementation"). `files`: files with their bytes (`{ name, type, size, data }`, `InputPastedFile`); `tooLarge`: files over `maxSize`, not read (`{ name, type, size }`, `InputUnreadFile`); `uris`: `file:` URLs of local files dropped on a desktop, which gives no bytes. Not for a cancelled pick or a drop of which nothing was kept |

`FileUploadFiles`, `InputPastedFile` and `InputUnreadFile` are `#[non_exhaustive]` (api-design.md X5): read their
fields. `FileUploadFilter` is too: make one with `FileUploadFilter::new("Images", ["png", "jpg"])`.

### `FileUploadDropzone` props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `size` | `size` | `"xs"` \| `"sm"` \| `"md"` \| `"lg"` (`Size`) | `"md"` | Its height: `sm` one row (to add more once files are chosen; the description hidden), `md` a box, `lg` a tall box; `xs` is drawn as `sm` (Sizes) |
| `children` | `.child(..)` | elements | | A `FileUploadTitle` and a `FileUploadDescription` |

### `FileUploadTitle`

`children` (its words: "Drop files or click to choose"), `class`, `style`.

### `FileUploadDescription`

`children` (its words: "PDF or images, up to 10 MB"), `class`, `style`. Hidden in a dropzone of size `sm` (and `xs`).

### `FileUploadTrigger` props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `accessibilityLabel` | `accessibility_label` | `string` \| `null` | `null` | What screen readers call the tile's button ("Add photos, 1 of 3"), in place of its caption: the tile shows only a "+" and its caption |
| `children` | `.child(..)` | string, elements | | A caption under the "+" ("0/3"), in the description's small, muted text, one line |

### `FileUploadList`

`children` (`FileUploadItem`s), `class`, `style`. A line between two items.

### `FileUploadItem` props

| TSX | Rust | Type | Default | Description |
|---|---|---|---|---|
| `openable` | `openable` | `boolean` | `false` | Its name is a press target reporting `onOpen` (to show the file); otherwise plain text. Read when the item is made |
| `removable` | `removable` | `boolean` | `false` | A remove button ("×") at its end reports `onRemove` |
| `removeAccessibilityLabel` | `remove_accessibility_label` | `string` \| `null` | `null`: "Remove" (`labels`) | What screen readers call the remove button: name the file ("Remove report.pdf") |
| `children` | `.child(..)` | string | | The file's name, cut to one line |

### `FileUploadItem` events

| TSX | Rust (`FileUploadItemEvent`) | Payload | When |
|---|---|---|---|
| `onOpen` | `Open` / `.on_open(move \|\| ..)` | — | Its name was pressed (with `openable`; a click, Return or Space): the app shows the file |
| `onRemove` | `Remove` / `.on_remove(move \|\| ..)` | — | Its remove button was pressed (with `removable`): the app takes the file out of its list |

No controlled values and no ref: the app owns the list of files and draws it.

### Parts

| Part | Element | Styled by |
|---|---|---|
| root | The column | `class` / `style` |
| `FileUploadDropzone`, `FileUploadTrigger` | The press target (`nsh/base`'s `Button`): edge, fill, layout | Their `class` / `style` |
| `FileUploadTitle`, `FileUploadDescription`, `FileUploadList`, `FileUploadItem` | Components of their own | Their `class` / `style` |

## Examples

```tsx
import { signal } from "nsh";
import { FileUpload, FileUploadDescription, FileUploadDropzone, FileUploadItem, FileUploadList, FileUploadTitle, FileUploadTrigger } from "nsh-ui";

type Chosen = { name: string; data?: Uint8Array; uri?: string };

const chosen = signal<Chosen[]>([]);

<FileUpload
  multiple
  limit={5}
  maxSize={10 * 1024 * 1024}
  accept={[{ name: "Documents", extensions: ["pdf", "docx"] }]}
  onFiles={(e) => {
    // Picked files, and files dropped on the web, come with their bytes.
    const read = e.files.map((f) => ({ name: f.name, data: f.data }));
    // Files dropped on a desktop come as `file:` URLs: the app reads them
    // itself (or uploads them from their path).
    const dropped = e.uris.map((uri) => ({ name: decodeURIComponent(uri.split("/").pop() ?? uri), uri }));
    // Files over `maxSize` were not read: tell the user.
    if (e.tooLarge.length) warn(`${e.tooLarge.length} files are over 10 MB`);
    chosen.set([...chosen(), ...read, ...dropped]);
  }}
>
  <FileUploadDropzone>
    <FileUploadTitle>Drop files or click to choose</FileUploadTitle>
    <FileUploadDescription>PDF or Word, up to 10 MB each</FileUploadDescription>
  </FileUploadDropzone>
  <FileUploadList>
    {chosen().map((file) => (
      <FileUploadItem
        removable
        removeAccessibilityLabel={`Remove ${file.name}`}
        onRemove={() => chosen.set(chosen().filter((f) => f !== file))}
      >
        {file.name}
      </FileUploadItem>
    ))}
  </FileUploadList>
</FileUpload>

// A tile beside the photos already chosen.
<FileUpload multiple limit={3} accept={[{ name: "Images", extensions: ["png", "jpg", "jpeg"] }]} onFiles={(e) => add(e)}>
  <FileUploadTrigger accessibilityLabel="Add photos">1/3</FileUploadTrigger>
</FileUpload>

// One row to add more once files are chosen; a failed check marks it.
<FileUpload invalid onFiles={(e) => add(e)}>
  <FileUploadDropzone size="sm">
    <FileUploadTitle>Upload more</FileUploadTitle>
  </FileUploadDropzone>
</FileUpload>
```

```rust
use nsh_ui::{
    FileUploadFiles, FileUploadFilter, file_upload, file_upload_description, file_upload_dropzone, file_upload_item,
    file_upload_list, file_upload_title,
};

let names = signal(Vec::<String>::new());
file_upload()
    .multiple(true)
    .limit(5)
    .max_size(Some(10 * 1024 * 1024))
    .accept(vec![FileUploadFilter::new("Documents", ["pdf", "docx"])])
    .on_files(move |e: &FileUploadFiles| {
        // `files` have their bytes; `uris` are files dropped on a desktop.
        names.update(|n| {
            n.extend(e.files.iter().map(|f| f.name.clone()));
            n.extend(e.uris.iter().cloned());
        });
    })
    .child(
        file_upload_dropzone()
            .child(file_upload_title().child("Drop files or click to choose"))
            .child(file_upload_description().child("PDF or Word, up to 10 MB each")),
    )
    .child(file_upload_list().child(each(
        move || names.get(),
        |name| name.clone(),
        move |name, _| {
            file_upload_item()
                .removable(true)
                .on_remove(move || {
                    let gone = name.get();
                    names.update(|n| n.retain(|x| *x != gone));
                })
                .child(move || name.get())
        },
    )))
```

## Tokens

What a theme file or a `ThemeScope` can set for it (types, derived defaults and values in the full spec; how tokens work in [Theming](theming.md)): `file-upload`, `file-upload-hover`, `file-upload-border`, `file-upload-dragging`, `file-upload-dragging-border`, `file-upload-border-focus`, `file-upload-border-invalid`, `file-upload-ring`, `file-upload-ring-invalid`, `file-upload-radius`, `file-upload-height-sm`, `file-upload-height-md`, `file-upload-height-lg`, `file-upload-padding`, `file-upload-gap`, `file-upload-content-gap`, `file-upload-trigger-size`, `file-upload-icon-size`, `file-upload-icon-foreground`, `file-upload-title-font-size`, `file-upload-title-foreground`, `file-upload-description-font-size`, `file-upload-description-foreground`, `file-upload-item-padding-y`, `file-upload-item-gap`, `file-upload-item-font-size`, `file-upload-item-foreground`, `file-upload-item-border`.

## Full spec

[docs/components/file-upload.md](https://github.com/native-shell/nsh-ui/blob/main/docs/components/file-upload.md) also has how it is built on `nsh/base`, its variants, sizes, states, accessibility, tokens, NSH gaps and design decisions.
