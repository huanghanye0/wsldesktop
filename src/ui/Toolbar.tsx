// Toolbar composition: search input, filter select, refresh and primary actions.
import { View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { Button, Input, Select } from "nsh-ui";
import type { SelectItem } from "nsh-ui";
import { AppIcon } from "./AppIcon";

/** Props for {@link Toolbar}. */
export interface ToolbarProps {
  searchValue?: string;
  searchPlaceholder?: string;
  onSearchChange?: (value: string) => void;
  filters?: {
    value: string;
    items: SelectItem[];
    accessibilityLabel: string;
    onChange: (value: string) => void;
    widthClass?: string;
  }[];
  onRefresh?: () => void;
  refreshing?: boolean;
  actions?: JSX.Element;
}

/** Horizontal toolbar row with search, filters, refresh, and primary actions. */
export function Toolbar(props: ToolbarProps) {
  return (
    <View class="flex-row items-center gap-2 flex-wrap">
      <If when={props.onSearchChange}>
        <View class="min-w-[200px] flex-1">
          <Input
            size="sm"
            value={props.searchValue ?? ""}
            placeholder={props.searchPlaceholder ?? t("common.search")}
            accessibilityLabel={props.searchPlaceholder ?? t("common.search")}
            cleanable
            onChange={({ value }) => props.onSearchChange?.(value)}
          />
        </View>
      </If>
      <If when={props.filters && props.filters.length > 0}>
        <View class="flex-row items-center gap-2">
          <Each of={props.filters ?? []} key={(f) => f.accessibilityLabel}>
            {(filter) => (
              <View class={filter().widthClass ?? "w-36"}>
                <Select
                  size="sm"
                  items={filter().items}
                  value={filter().value}
                  accessibilityLabel={filter().accessibilityLabel}
                  onChange={({ value }) => {
                    if (value !== null) filter().onChange(value);
                  }}
                />
              </View>
            )}
          </Each>
        </View>
      </If>
      <If when={props.onRefresh}>
        <Button
          variant="outline"
          size="sm"
          iconOnly
          loading={props.refreshing ?? false}
          accessibilityLabel={t("common.refresh")}
          onPress={() => props.onRefresh?.()}
        >
          <AppIcon name="refresh" size={14} />
        </Button>
      </If>
      <If when={props.actions}>
        <View class="flex-row items-center gap-2">{props.actions}</View>
      </If>
    </View>
  );
}
