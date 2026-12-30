// InstallDialog: install from Microsoft's online catalog or import a local archive/VHDX.
import { effect, Scroll, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import { FileDialog } from "nsh/desktop";
import {
  Button,
  Checkbox,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  Select,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  type InputRef,
} from "nsh-ui";
import type { OnlineDistro } from "wsldesktop-native";
import { backend, settings } from "../store/appStore";
import { FormField, DialogBody } from "../ui/Form";
import { EmptyState, LoadingState } from "../ui/Layout";
import { AppIcon } from "../ui/AppIcon";
import { formatError } from "../lib/errors";
import { validateDistroName } from "../lib/validation";
import { toastInfo } from "../ui/Toast";

/** Props for {@link InstallDialog}. */
export interface InstallDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/** Install/import dialog with Online and Local tabs. */
export function InstallDialog(props: InstallDialogProps) {
  const tab = signal("online");
  const catalog = signal<OnlineDistro[]>([]);
  const catalogLoading = signal(false);
  const catalogError = signal<string | null>(null);
  const catalogQuery = signal("");
  const searchRef = signal<InputRef>();
  const selectedCatalog = signal<string>("");

  const sourceFile = signal("");
  const distroName = signal("");
  const location = signal("");
  const wslVersion = signal("2");
  const advancedOpen = signal(false);
  const vhdSizeGib = signal("64");
  const inPlace = signal(false);
  const inPlaceConsent = signal(false);
  const formError = signal<string | null>(null);
  const submitting = signal(false);

  let catalogSeq = 0;

  const loadCatalog = async (refresh: boolean) => {
    const seq = ++catalogSeq;
    catalogLoading.set(true);
    catalogError.set(null);
    try {
      const list = await backend.onlineCatalog(refresh);
      if (seq !== catalogSeq) return;
      catalog.set(list);
    } catch (err) {
      if (seq !== catalogSeq) return;
      catalogError.set(formatError(err));
    } finally {
      if (seq === catalogSeq) catalogLoading.set(false);
    }
  };

  const refreshCatalog = () => {
    if (!catalogLoading()) void loadCatalog(true);
  };

  // Load the online catalog as soon as the dialog opens: the parent flips `open` directly, so
  // the Dialog's onOpenChange never reports the opening.
  effect(() => {
    if (!props.open) return;
    untracked(() => {
      if (catalog().length === 0 && !catalogLoading()) void loadCatalog(false);
    });
  });

  const filteredCatalog = () => {
    const tokens = catalogQuery().trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (tokens.length === 0) return catalog();
    return catalog().filter((d) => {
      const haystack = `${d.name} ${d.friendlyName} ${d.packageKind}`.toLowerCase();
      return tokens.every((token) => haystack.includes(token));
    });
  };

  const catalogKey = (d: OnlineDistro) => `${d.name}::${d.packageKind}`;
  const selectedEntry = () =>
    catalog().find((d) => catalogKey(d) === selectedCatalog()) ?? null;

  const submitOnline = () => {
    const entry = selectedEntry();
    if (!entry) {
      formError.set(t("wsl.install_catalog_empty"));
      return;
    }
    formError.set(null);
    submitting.set(true);
    try {
      const ver = Number(wslVersion()) || 2;
      backend.wslAction({
        kind: "installOnline",
        name: entry.name,
        url: entry.url ?? null,
        sha256: entry.sha256 ?? null,
        packageKind: entry.packageKind,
        packageFamilyName: entry.packageFamilyName ?? null,
        version: ver,
        location: location().trim() || settings()?.defaultInstallLocation || null,
        vhdSizeGib: ver === 2 ? Number(vhdSizeGib()) || null : null,
      });
      toastInfo(t("wsl.action_submitted"));
      props.onOpenChange(false);
    } catch (err) {
      formError.set(formatError(err));
    } finally {
      submitting.set(false);
    }
  };

  const submitLocal = () => {
    const nameErr = validateDistroName(distroName().trim());
    if (nameErr) {
      formError.set(nameErr);
      return;
    }
    const file = sourceFile().trim();
    if (!file) {
      formError.set(t("wsl.install_source_file"));
      return;
    }
    const lower = file.toLowerCase();
    const isVhdx = lower.endsWith(".vhdx");
    if (!isVhdx && !lower.endsWith(".wsl") && !lower.endsWith(".tar") && !lower.endsWith(".tar.gz")) {
      formError.set(t("wsl.install_source_file"));
      return;
    }
    if (inPlace() && !isVhdx) {
      formError.set(t("wsl.install_in_place_confirm"));
      return;
    }
    if (inPlace() && !inPlaceConsent()) {
      formError.set(t("wsl.install_in_place_confirm"));
      return;
    }
    formError.set(null);
    submitting.set(true);
    try {
      const ver = Number(wslVersion()) || 2;
      backend.wslAction({
        kind: "import",
        name: distroName().trim(),
        sourcePath: file,
        location: location().trim() || settings()?.defaultInstallLocation || null,
        version: ver,
        vhdSizeGib: ver === 2 ? Number(vhdSizeGib()) || null : null,
        inPlace: isVhdx ? inPlace() : false,
      });
      toastInfo(t("wsl.action_submitted"));
      props.onOpenChange(false);
    } catch (err) {
      formError.set(formatError(err));
    } finally {
      submitting.set(false);
    }
  };

  const pickFile = async () => {
    const path = await FileDialog.openFile({
      title: t("wsl.install_source_file"),
      filters: [
        { name: "WSL / Archive / VHDX", extensions: ["wsl", "tar", "gz", "vhdx"] },
      ],
    });
    if (path) {
      sourceFile.set(path);
      if (!distroName().trim()) {
        const base = path.split(/[\\/]/).pop() ?? "";
        const stem = base.replace(/\.(wsl|tar\.gz|tar|vhdx)$/i, "");
        distroName.set(stem);
      }
    }
  };

  const pickLocation = async () => {
    const dir = await FileDialog.openFolder({
      title: t("wsl.install_location"),
      directory: location() || settings()?.defaultInstallLocation || null,
    });
    if (dir) location.set(dir);
  };

  return (
    <Dialog
      open={props.open}
      onOpenChange={({ open }) => props.onOpenChange(open)}
      onOpen={() => searchRef()?.focus()}
    >
      <DialogContent class="w-[640px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wsl.install_title")}</Text>
          </DialogTitle>
          <DialogDescription>
            <Text class="text-sm text-muted-foreground">{t("wsl.description")}</Text>
          </DialogDescription>
        </DialogHeader>

        <Tabs class="flex-1 min-h-0" value={tab()} onChange={({ value }) => tab.set(value)}>
          <TabsList variant="line" overflow="scroll">
            <TabsTrigger value="online">{t("wsl.install_tab_online")}</TabsTrigger>
            <TabsTrigger value="local">{t("wsl.install_tab_local")}</TabsTrigger>
          </TabsList>

          <TabsContent value="online" class="flex-1 min-h-0">
            <DialogBody class="pt-3">
              <View class="flex-row items-center gap-2">
                <View class="flex-1">
                  <Input
                    ref={searchRef}
                    size="sm"
                    value={catalogQuery()}
                    placeholder={t("wsl.install_catalog_search")}
                    accessibilityLabel={t("wsl.install_catalog_search")}
                    cleanable
                    submitBehavior="submit"
                    onChange={({ value }) => catalogQuery.set(value)}
                    onSubmit={() => refreshCatalog()}
                  />
                </View>
                <Button
                  variant="outline"
                  size="sm"
                  loading={catalogLoading()}
                  onPress={() => refreshCatalog()}
                >
                  <Text>{t("common.refresh")}</Text>
                </Button>
              </View>
              <If when={catalogError()}>
                <Text class="text-xs text-destructive">{catalogError() ?? ""}</Text>
              </If>
              <If when={catalogLoading() && catalog().length === 0}>
                <LoadingState rows={3} />
              </If>
              <If
                when={!catalogLoading() && filteredCatalog().length === 0}
                else={
                  <Scroll class="max-h-[260px] rounded-lg border border-border" contentClass="gap-1.5 p-1.5">
                    <Each of={filteredCatalog()} key={(d) => `${d.name}-${d.packageKind}`}>
                      {(entry) => (
                        <View
                          class={`hover:bg-accent flex-row items-center justify-between gap-3 rounded-lg border px-3 py-2 ${selectedCatalog() === catalogKey(entry())
                            ? "border-primary bg-accent-soft"
                            : "border-border bg-card"
                            }`}
                          role="button"
                          accessibilityLabel={entry().friendlyName}
                          accessibilityState={{ selected: selectedCatalog() === catalogKey(entry()) }}
                          onPress={() => selectedCatalog.set(catalogKey(entry()))}
                        >
                          <View class="gap-0.5 min-w-0 flex-1">
                            <Text class="text-sm font-medium text-foreground">{entry().friendlyName}</Text>
                            <Text class="text-xs text-muted-foreground">
                              {entry().name} · {entry().packageKind}
                            </Text>
                          </View>
                          <If when={entry().isDefault}>
                            <Text class="text-[11px] text-primary">{t("common.default")}</Text>
                          </If>
                        </View>
                      )}
                    </Each>
                  </Scroll>
                }
              >
                <EmptyState
                  icon="package"
                  title={
                    catalog().length > 0 && catalogQuery().trim().length > 0
                      ? t("wsl.install_catalog_no_match")
                      : t("wsl.install_catalog_empty")
                  }
                />
              </If>

              <View class="flex-row gap-3">
                <FormField label={t("wsl.install_location")} class="flex-1">
                  <View class="flex-row gap-2">
                    <View class="flex-1">
                      <Input
                        size="sm"
                        value={location()}
                        placeholder={settings()?.defaultInstallLocation ?? ""}
                        accessibilityLabel={t("wsl.install_location")}
                        onChange={({ value }) => location.set(value)}
                      />
                    </View>
                    <Button variant="outline" size="sm" onPress={() => void pickLocation()}>
                      <Text>{t("common.browse")}</Text>
                    </Button>
                  </View>
                </FormField>
                <View class="w-28">
                  <FormField label={t("wsl.install_version")}>
                    <Select
                      size="sm"
                      items={[
                        { value: "2", title: "WSL 2" },
                        { value: "1", title: "WSL 1" },
                      ]}
                      value={wslVersion()}
                      accessibilityLabel={t("wsl.install_version")}
                      onChange={({ value }) => {
                        if (value) wslVersion.set(value);
                      }}
                    />
                  </FormField>
                </View>
                <View class="w-28">
                  <If when={wslVersion() === "2"}>
                    <FormField label={t("wsl.install_vhd_size")}>
                      <Input
                        size="sm"
                        value={vhdSizeGib()}
                        accessibilityLabel={t("wsl.install_vhd_size")}
                        onChange={({ value }) => vhdSizeGib.set(value)}
                      />
                    </FormField>
                  </If>
                </View>
              </View>
            </DialogBody>
          </TabsContent>

          <TabsContent value="local" class="flex-1 min-h-0">
            <DialogBody class="pt-3">
              <FormField label={t("wsl.install_source_file")} required>
                <View class="flex-row gap-2">
                  <View class="flex-1">
                    <Input
                      size="sm"
                      value={sourceFile()}
                      placeholder=".wsl / .tar / .tar.gz / .vhdx"
                      accessibilityLabel={t("wsl.install_source_file")}
                      onChange={({ value }) => sourceFile.set(value)}
                    />
                  </View>
                  <Button variant="outline" size="sm" onPress={() => void pickFile()}>
                    <Text>{t("common.browse")}</Text>
                  </Button>
                </View>
              </FormField>
              <FormField
                label={t("wsl.install_distro_name")}
                required
                description={t("wsl.install_distro_name_hint")}
              >
                <Input
                  size="sm"
                  value={distroName()}
                  accessibilityLabel={t("wsl.install_distro_name")}
                  onChange={({ value }) => distroName.set(value)}
                />
              </FormField>
              <FormField label={t("wsl.install_location")}>
                <View class="flex-row gap-2">
                  <View class="flex-1">
                    <Input
                      size="sm"
                      value={location()}
                      placeholder={settings()?.defaultInstallLocation ?? ""}
                      accessibilityLabel={t("wsl.install_location")}
                      onChange={({ value }) => location.set(value)}
                    />
                  </View>
                  <Button variant="outline" size="sm" onPress={() => void pickLocation()}>
                    <Text>{t("common.browse")}</Text>
                  </Button>
                </View>
              </FormField>
              <View class="w-32">
                <FormField label={t("wsl.install_version")}>
                  <Select
                    size="sm"
                    items={[
                      { value: "2", title: "WSL 2" },
                      { value: "1", title: "WSL 1" },
                    ]}
                    value={wslVersion()}
                    accessibilityLabel={t("wsl.install_version")}
                    onChange={({ value }) => {
                      if (value) wslVersion.set(value);
                    }}
                  />
                </FormField>
              </View>

              <View class="rounded-lg border border-border-subtle p-3 gap-2">
                <View
                  class="flex-row items-center gap-2"
                  role="button"
                  accessibilityLabel={t("common.advanced")}
                  onPress={() => advancedOpen.set(!advancedOpen())}
                >
                  <AppIcon name={advancedOpen() ? "chevronDown" : "chevronRight"} size={14} />
                  <Text class="text-xs font-medium text-foreground">{t("common.advanced")}</Text>
                </View>
                <If when={advancedOpen()}>
                  <View class="gap-3 pt-1">
                    <FormField label={t("wsl.install_vhd_size")}>
                      <Input
                        size="sm"
                        value={vhdSizeGib()}
                        accessibilityLabel={t("wsl.install_vhd_size")}
                        onChange={({ value }) => vhdSizeGib.set(value)}
                      />
                    </FormField>
                    <Checkbox
                      checked={inPlace()}
                      accessibilityLabel={t("wsl.install_in_place")}
                      onChange={({ checked }) => {
                        inPlace.set(checked);
                        if (!checked) inPlaceConsent.set(false);
                      }}
                    >
                      <Text class="text-sm text-foreground">{t("wsl.install_in_place")}</Text>
                    </Checkbox>
                    <If when={inPlace()}>
                      <Checkbox
                        checked={inPlaceConsent()}
                        accessibilityLabel={t("wsl.install_in_place_confirm")}
                        onChange={({ checked }) => inPlaceConsent.set(checked)}
                      >
                        <Text class="text-xs text-muted-foreground">{t("wsl.install_in_place_confirm")}</Text>
                      </Checkbox>
                    </If>
                  </View>
                </If>
              </View>
              <Text class="text-xs text-muted-foreground">{t("wsl.install_non_interruptible_note")}</Text>
              <Text class="text-xs text-muted-foreground">{t("wsl.disk_space_warning")}</Text>
            </DialogBody>
          </TabsContent>
        </Tabs>

        <If when={formError()}>
          <Text class="text-xs text-destructive pt-2">{formError() ?? ""}</Text>
        </If>

        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            loading={submitting()}
            disabled={tab() === "online" ? !selectedCatalog() : !distroName().trim()}
            onPress={() => {
              if (tab() === "online") submitOnline();
              else submitLocal();
            }}
          >
            <Text>{t("common.install")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
