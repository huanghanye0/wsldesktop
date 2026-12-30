// Read-only detail displays: KeyValueList, CodeBlock, DiffBlock, DetailSheet.
import { Clipboard, effect, Scroll, signal, Text, View, type JSX, type ScrollRef } from "nsh";
import { t } from "nsh/i18n";
import { Button, Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle, toast } from "nsh-ui";
import { AppIcon } from "./AppIcon";
import { TITLE_BAR_HEIGHT } from "../lib/constants";

/** Props for {@link KeyValueList}. */
export interface KeyValueListProps {
  items: { label: string; value: string; mono?: boolean }[];
  class?: string;
}

/** Read-only key/value metadata list. */
export function KeyValueList(props: KeyValueListProps) {
  return (
    <View class={`gap-2 ${props.class ?? ""}`}>
      <Each of={props.items} key={(item) => item.label}>
        {(item) => (
          <View class="flex-row items-start justify-between gap-4 py-1">
            <Text class="text-xs text-muted-foreground w-40 shrink-0">{item().label}</Text>
            <View selectable class="flex-1">
              <Text
                class={`text-xs text-foreground text-right ${item().mono ? "font-mono" : ""
                  }`}
              >
                {item().value}
              </Text>
            </View>
          </View>
        )}
      </Each>
    </View>
  );
}

/** Copies text to the clipboard and shows a confirmation toast. */
export async function copyToClipboard(text: string): Promise<void> {
  await Clipboard.writeText(text);
  toast(t("common.copied"), { kind: "success", duration: 1800 });
}

/** Props for {@link CodeBlock}. */
export interface CodeBlockProps {
  code: string;
  title?: string;
  maxHeight?: number;
  copyable?: boolean;
  /** When true the block grows to fill its flex parent and the scroll area fills the block. */
  fill?: boolean;
  /** Shown in place of the code when `code` is empty. */
  emptyText?: string;
  /** Keeps the view scrolled to the newest content as `code` grows. */
  follow?: boolean;
  testID?: string;
  class?: string;
}

/** Monospace read-only code/JSON block with a copy button. */
export function CodeBlock(props: CodeBlockProps) {
  const scrollRef = signal<ScrollRef | null>(null);
  const isEmpty = () => props.code.length === 0;
  const showHeader = () => !!props.title || (props.copyable ?? true);

  effect(() => {
    const content = props.code;
    const follow = props.follow;
    if (!follow || !content) return;
    const timer = setTimeout(() => {
      scrollRef()?.scrollToEnd({ animated: false });
    }, 0);
    return () => clearTimeout(timer);
  });
  return (
    <View testID={props.testID} class={`rounded-lg border border-border bg-surface-sunken overflow-hidden ${props.fill ? "flex-1 min-h-0 flex-col" : ""} ${props.class ?? ""}`}>
      <If when={showHeader()}>
        <View class="flex-row items-center justify-between px-3 h-8 shrink-0 border-b border-border-subtle">
          <Text class="text-xs text-muted-foreground font-mono truncate">{props.title ?? ""}</Text>
          <If when={props.copyable ?? true}>
            <Button
              variant="ghost"
              size="xs"
              iconOnly
              disabled={isEmpty()}
              accessibilityLabel={t("common.copy")}
              onPress={() => void copyToClipboard(props.code)}
            >
              <AppIcon name="copy" size={14} />
            </Button>
          </If>
        </View>
      </If>
      <Scroll
        ref={(node) => scrollRef.set(node)}
        class={`p-3 ${props.fill ? "flex-1 min-h-0" : ""}`}
        style={props.fill ? undefined : { maxHeight: props.maxHeight ?? 320 }}
        contentClass={isEmpty() && props.emptyText ? "grow justify-center items-center" : "gap-0"}
      >
        <If
          when={!isEmpty()}
          else={
            <If when={props.emptyText}>
              <Text class="text-sm text-muted-foreground">{props.emptyText ?? ""}</Text>
            </If>
          }
        >
          <View selectable>
            <Text class="text-xs font-mono text-foreground">{props.code}</Text>
          </View>
        </If>
      </Scroll>
    </View>
  );
}

/** A single line in a diff view. */
export interface DiffLine {
  kind: "same" | "add" | "remove";
  text: string;
}

/** Computes a simple line-level diff between two texts. */
export function computeDiffLines(before: string, after: string): DiffLine[] {
  const a = before.split(/\r?\n/);
  const b = after.split(/\r?\n/);
  const n = a.length;
  const m = b.length;
  if (n * m > 250_000) {
    const out: DiffLine[] = [];
    for (const line of a) out.push({ kind: "remove", text: line });
    for (const line of b) out.push({ kind: "add", text: line });
    return out;
  }
  const dp: number[][] = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      out.push({ kind: "same", text: a[i] });
      i++;
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      out.push({ kind: "remove", text: a[i] });
      i++;
    } else {
      out.push({ kind: "add", text: b[j] });
      j++;
    }
  }
  while (i < n) {
    out.push({ kind: "remove", text: a[i++] });
  }
  while (j < m) {
    out.push({ kind: "add", text: b[j++] });
  }
  return out;
}

/** Props for {@link DiffBlock}. */
export interface DiffBlockProps {
  before: string;
  after: string;
  class?: string;
}

/** Line-level diff viewer with semantic add/remove tinting. */
export function DiffBlock(props: DiffBlockProps) {
  const lines = computeDiffLines(props.before, props.after);
  return (
    <Scroll class={`rounded-lg border border-border bg-surface-sunken p-3 ${props.class ?? ""}`} style={{ maxHeight: 320 }}>
      <View class="gap-0.5">
        <Each of={lines} key="index">
          {(line) => (
            <View
              class={`px-2 py-0.5 rounded ${line().kind === "add"
                ? "bg-success/15"
                : line().kind === "remove"
                  ? "bg-destructive/15"
                  : ""
                }`}
            >
              <Text
                class={`text-xs font-mono ${line().kind === "add"
                  ? "text-success"
                  : line().kind === "remove"
                    ? "text-destructive"
                    : "text-muted-foreground"
                  }`}
              >
                {`${line().kind === "add" ? "+" : line().kind === "remove" ? "-" : " "} ${line().text}`}
              </Text>
            </View>
          )}
        </Each>
      </View>
    </Scroll>
  );
}

/** Props for {@link DetailSheet}. */
export interface DetailSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  widthClass?: string;
  footer?: JSX.Element;
  testID?: string;
  children?: JSX.Element;
}

/** Right-side sheet container for inspectors and drawers. */
export function DetailSheet(props: DetailSheetProps) {
  return (
    <Sheet open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      {/* Offset below the custom title bar so the sheet close button never collides with the native caption buttons. */}
      <SheetContent side="right" style={{ top: TITLE_BAR_HEIGHT }} class={props.widthClass ?? "w-[560px]"}>
        <SheetHeader>
          <SheetTitle>
            <Text class="text-base font-semibold text-foreground">{props.title}</Text>
          </SheetTitle>
          <If when={props.description}>
            <SheetDescription>
              <Text class="text-xs text-muted-foreground">{props.description ?? ""}</Text>
            </SheetDescription>
          </If>
        </SheetHeader>
        <View testID={props.testID} class="flex-1 min-h-0 flex-col px-4 pb-4">{props.children}</View>
        <If when={props.footer}>
          <View class="flex-row items-center justify-end gap-2 px-4 pb-4 border-t border-border-subtle">
            {props.footer}
          </View>
        </If>
      </SheetContent>
    </Sheet>
  );
}
