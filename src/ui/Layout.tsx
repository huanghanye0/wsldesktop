// Reusable page-level UI compositions built on nsh-ui and nsh/base.
import { Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { Badge, Button, Progress } from "nsh-ui";
import type { BadgeVariant } from "nsh-ui";
import { AppIcon, type AppIconName } from "./AppIcon";

/** Props for {@link PageHeader}. */
export interface PageHeaderProps {
  title: string;
  description?: string;
  onBack?: () => void;
  backLabel?: string;
  badge?: { label: string; variant?: BadgeVariant };
  actions?: JSX.Element;
}

/** Page heading row with optional back button, status badge, and action cluster. */
export function PageHeader(props: PageHeaderProps) {
  return (
    <View class="flex-row items-start justify-between gap-4">
      <View class="flex-row items-start gap-3 min-w-0 flex-1">
        <If when={props.onBack}>
          <Button
            variant="ghost"
            size="sm"
            iconOnly
            accessibilityLabel={props.backLabel ?? t("common.back")}
            onPress={() => props.onBack?.()}
          >
            <AppIcon name="arrowLeft" size={16} />
          </Button>
        </If>
        <View class="gap-1 min-w-0 flex-1">
          <View class="flex-row items-center gap-2 min-w-0">
            <Text class="text-xl font-semibold text-foreground truncate" role="header" accessibilityLevel={1}>
              {props.title}
            </Text>
            <If when={props.badge}>
              {(badge) => (
                <Badge variant={badge().variant ?? "secondary"}>{badge().label}</Badge>
              )}
            </If>
          </View>
          <If when={props.description}>
            <Text class="text-sm text-muted-foreground">{props.description ?? ""}</Text>
          </If>
        </View>
      </View>
      <If when={props.actions}>
        <View class="flex-row items-center gap-2 shrink-0">{props.actions}</View>
      </If>
    </View>
  );
}

/** Props for {@link PageSection}. */
export interface PageSectionProps {
  title: string;
  description?: string;
  action?: JSX.Element;
  children?: JSX.Element;
  class?: string;
}

/** Grouped section heading with optional trailing action. */
export function PageSection(props: PageSectionProps) {
  return (
    <View class={`gap-3 ${props.class ?? ""}`}>
      <View class="flex-row items-center justify-between gap-3">
        <View class="gap-0.5 min-w-0 flex-1">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
            {props.title}
          </Text>
          <If when={props.description}>
            <Text class="text-xs text-muted-foreground">{props.description ?? ""}</Text>
          </If>
        </View>
        <If when={props.action}>{props.action}</If>
      </View>
      <If when={props.children}>{props.children}</If>
    </View>
  );
}

/** Props for {@link StatCard}. */
export interface StatCardProps {
  title: string;
  value: string;
  subtitle?: string;
  icon?: AppIconName;
  progress?: number;
  progressTone?: "primary" | "success" | "warning" | "destructive";
  class?: string;
}

/** Compact KPI tile with an optional semantic progress bar. */
export function StatCard(props: StatCardProps) {
  const toneClass =
    props.progressTone === "success"
      ? "bg-success"
      : props.progressTone === "warning"
        ? "bg-warning"
        : props.progressTone === "destructive"
          ? "bg-destructive"
          : "bg-primary";
  return (
    <View class={`rounded-xl border border-border bg-card p-4 gap-2 ${props.class ?? ""}`}>
      <View class="flex-row items-center justify-between gap-2">
        <Text class="text-xs text-muted-foreground">{props.title}</Text>
        <If when={props.icon}>
          <AppIcon name={props.icon ?? "activity"} size={16} class="text-muted-foreground" />
        </If>
      </View>
      <Text class="text-2xl font-semibold text-foreground tabular-nums">{props.value}</Text>
      <If when={props.progress !== undefined}>
        <Progress
          value={props.progress ?? 0}
          trackClass="h-1.5 bg-muted"
          indicatorClass={toneClass}
        />
      </If>
      <If when={props.subtitle}>
        <Text class="text-xs text-muted-foreground">{props.subtitle ?? ""}</Text>
      </If>
    </View>
  );
}


/** Props for {@link LoadingState}. */
export interface LoadingStateProps {
  rows?: number;
  class?: string;
}

/** Skeleton placeholder rows for loading states. */
export function LoadingState(props: LoadingStateProps) {
  const rows = props.rows ?? 4;
  const items = Array.from({ length: rows }, (_, i) => i);
  return (
    <View class={`gap-3 ${props.class ?? ""}`} accessibilityState={{ busy: true }}>
      <Each of={items} key="index">
        {() => (
          <View class="gap-2 rounded-lg border border-border-subtle bg-card p-3">
            <View class="h-4 w-48 rounded bg-muted" />
            <View class="h-3 w-80 rounded bg-muted" />
          </View>
        )}
      </Each>
    </View>
  );
}

/** Props for {@link EmptyState}. */
export interface EmptyStateProps {
  icon?: AppIconName;
  title: string;
  description?: string;
  action?: JSX.Element;
  class?: string;
}

/** Empty state composition using nsh-ui Empty primitives. */
export function EmptyState(props: EmptyStateProps) {
  return (
    <View class={`rounded-xl border border-dashed border-border p-8 ${props.class ?? ""}`}>
      <View class="items-center gap-3">
        <If when={props.icon}>
          <View class="size-10 items-center justify-center rounded-lg bg-muted">
            <AppIcon name={props.icon ?? "info"} size={20} class="text-muted-foreground" />
          </View>
        </If>
        <Text class="text-sm font-medium text-foreground">{props.title}</Text>
        <If when={props.description}>
          <Text class="text-xs text-muted-foreground text-center">{props.description ?? ""}</Text>
        </If>
        <If when={props.action}>
          <View class="flex-row items-center gap-2 pt-1">{props.action}</View>
        </If>
      </View>
    </View>
  );
}
