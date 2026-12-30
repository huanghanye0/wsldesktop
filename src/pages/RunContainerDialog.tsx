// RunContainerDialog: compose and submit a WSLC container run request.
import { Clipboard, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import { FileDialog } from "nsh/desktop";
import {
  Badge,
  Button,
  Checkbox,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  RadioGroup,
  RadioGroupItem,
  Select,
  Switch,
  Textarea,
} from "nsh-ui";
import type { KeyValueEntry, MountSpec, PortMapping, RunContainerOptions } from "wsldesktop-native";
import { backend, settings } from "../store/appStore";
import { FormField, DialogBody } from "../ui/Form";
import { AppIcon } from "../ui/AppIcon";
import { formatError } from "../lib/errors";
import { createImageSearch } from "../lib/imageSearch";
import { isValidCpuCores, isValidPort, parseEnvText } from "../lib/validation";
import { toastInfo } from "../ui/Toast";
import { openTerminalTab } from "./TerminalDock";

/** Props for {@link RunContainerDialog}. */
export interface RunContainerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  session: string;
}

/** Run container dialog with image search, ports, mounts, env, and advanced options. */
export function RunContainerDialog(props: RunContainerDialogProps) {
  const image = signal("");
  const {
    query: hubQuery,
    results: hubResults,
    loading: hubLoading,
    error,
    settled: hubSettled,
    setQuery: setHubQuery,
    submit: submitHubSearch,
  } = createImageSearch();
  const name = signal("");
  const mode = signal("background");
  const restartPolicy = signal("no");
  const ports = signal<PortMapping[]>([]);
  const mounts = signal<MountSpec[]>([]);
  const envText = signal("");
  const labels = signal<KeyValueEntry[]>([]);
  const entrypoint = signal("");
  const workdir = signal("");
  const user = signal("");
  const network = signal("");
  const cpus = signal("");
  const memoryMib = signal("");
  const removeOnExit = signal(false);
  const command = signal("");
  const submitting = signal(false);
  const advancedOpen = signal(false);

  effect(() => {
    if (!props.open) {
      untracked(() => {
        image.set("");
        setHubQuery("");
        name.set("");
        mode.set("background");
        restartPolicy.set("no");
        ports.set([]);
        mounts.set([]);
        envText.set("");
        labels.set([]);
        entrypoint.set("");
        workdir.set("");
        user.set("");
        network.set("");
        cpus.set("");
        memoryMib.set("");
        removeOnExit.set(false);
        command.set("");
        submitting.set(false);
        advancedOpen.set(false);
        error.set(null);
      });
    }
  });

  const searchHub = () => {
    const term = hubQuery().trim() || image().trim();
    if (term) submitHubSearch(term);
  };

  const resolveImage = () => {
    const raw = image().trim();
    const mirror = settings()?.defaultImageRegistry?.trim();
    if (!raw) return "";
    if (mirror && !raw.startsWith(mirror.replace(/\/+$/, "") + "/")) {
      return `${mirror.replace(/\/+$/, "")}/${raw}`;
    }
    return raw;
  };

  const addPort = () => {
    ports.set([...ports(), { hostIp: null, hostPort: "8080", containerPort: "80", protocol: "tcp" }]);
  };
  const updatePort = (idx: number, patch: Partial<PortMapping>) => {
    const next = ports().map((p, i) => (i === idx ? { ...p, ...patch } : p));
    ports.set(next);
  };
  const removePort = (idx: number) => ports.set(ports().filter((_, i) => i !== idx));

  const addMount = () => {
    mounts.set([...mounts(), { mountType: "bind", source: "", target: "/data", readonly: false }]);
  };
  const updateMount = (idx: number, patch: Partial<MountSpec>) => {
    const next = mounts().map((m, i) => (i === idx ? { ...m, ...patch } : m));
    mounts.set(next);
  };
  const removeMount = (idx: number) => mounts.set(mounts().filter((_, i) => i !== idx));

  const pickMountSource = async (idx: number) => {
    const dir = await FileDialog.openFolder({ title: t("wslc.run_mounts") });
    if (dir) updateMount(idx, { source: dir });
  };

  const addLabel = () => labels.set([...labels(), { key: "", value: "" }]);
  const updateLabel = (idx: number, patch: Partial<KeyValueEntry>) => {
    labels.set(labels().map((l, i) => (i === idx ? { ...l, ...patch } : l)));
  };
  const removeLabel = (idx: number) => labels.set(labels().filter((_, i) => i !== idx));

  const pasteEnv = async () => {
    try {
      const text = await Clipboard.readText();
      if (text) envText.set(envText() ? `${envText()}\n${text}` : text);
    } catch {
      // Clipboard read may be denied; user can paste manually.
    }
  };

  const validate = (): string | null => {
    if (!image().trim()) return t("wslc.run_image");
    for (const p of ports()) {
      if (!isValidPort(p.hostPort) || !isValidPort(p.containerPort)) return t("wslc.run_ports");
    }
    for (const m of mounts()) {
      if (!m.source.trim() || !m.target.trim()) return t("wslc.run_mounts");
    }
    if (removeOnExit() && restartPolicy() === "always") return t("wslc.run_rm_restart_conflict");
    if (cpus().trim() && !isValidCpuCores(cpus())) return t("wslc.run_cpus");
    if (memoryMib().trim() && !/^\d+$/.test(memoryMib().trim())) return t("wslc.run_memory");
    return null;
  };

  const submit = () => {
    const validation = validate();
    if (validation) {
      error.set(validation);
      return;
    }
    error.set(null);
    const opts: RunContainerOptions = {
      image: resolveImage(),
      name: name().trim() || null,
      interactive: mode() === "interactive",
      restartPolicy: restartPolicy(),
      ports: ports(),
      mounts: mounts(),
      env: parseEnvText(envText()),
      labels: labels().filter((l) => l.key.trim()),
      entrypoint: entrypoint().trim() || null,
      workdir: workdir().trim() || null,
      user: user().trim() || null,
      network: network().trim() || null,
      cpus: cpus().trim() || null,
      memoryMib: memoryMib().trim() ? Number(memoryMib().trim()) : null,
      removeOnExit: removeOnExit(),
      command: command().trim() ? command().trim().split(/\s+/) : [],
    };
    if (opts.interactive) {
      // Interactive runs need a TTY: open them in the integrated terminal instead of a background task.
      openTerminalTab({
        kind: "wslcRun",
        session: props.session,
        runOptions: opts,
      });
      props.onOpenChange(false);
      return;
    }
    submitting.set(true);
    try {
      backend.wslcAction({ kind: "run", session: props.session, runOptions: opts });
      toastInfo(t("wsl.action_submitted"));
      props.onOpenChange(false);
    } catch (err) {
      error.set(formatError(err));
    } finally {
      submitting.set(false);
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[720px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.run_title")}</Text>
          </DialogTitle>
          <DialogDescription>
            <Text class="text-sm text-muted-foreground">{t("wslc.description")}</Text>
          </DialogDescription>
        </DialogHeader>
        <DialogBody testID="run-container-body">
          <FormField label={t("wslc.run_image")} required>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input
                  size="sm"
                  value={image()}
                  placeholder="nginx:latest"
                  accessibilityLabel={t("wslc.run_image")}
                  onChange={({ value }) => image.set(value)}
                />
              </View>
              <Button variant="outline" size="sm" loading={hubLoading()} onPress={() => searchHub()}>
                <Text>{t("wslc.run_search_hub")}</Text>
              </Button>
            </View>
          </FormField>
          <View class="flex-row gap-2">
            <View class="flex-1">
              <Input
                size="sm"
                value={hubQuery()}
                placeholder="nginx"
                accessibilityLabel={t("wslc.run_search_hub")}
                cleanable
                submitBehavior="submit"
                onChange={({ value }) => setHubQuery(value)}
                onSubmit={() => submitHubSearch()}
              />
            </View>
          </View>
          <If
            when={
              hubQuery().trim().length > 0 &&
              !hubLoading() &&
              !error() &&
              hubResults().length === 0 &&
              hubSettled() === hubQuery().trim()
            }
          >
            <Text class="text-xs text-muted-foreground">{t("wslc.run_search_empty")}</Text>
          </If>
          <If when={hubResults().length > 0}>
            <Scroll class="rounded-lg border border-border bg-card max-h-[140px]" contentClass="gap-1.5 p-1.5">
              <Each of={hubResults()} key={(r) => r.repoName}>
                {(res) => (
                  <View
                    class="hover:bg-accent flex-row items-center justify-between gap-2 px-3 py-1.5"
                    role="button"
                    accessibilityLabel={res().repoName}
                    onPress={() => image.set(`${res().repoName}:latest`)}
                  >
                    <View class="min-w-0 flex-1">
                      <Text class="text-xs font-medium text-foreground truncate">{res().repoName}</Text>
                      <Text class="text-[11px] text-muted-foreground truncate">{res().description}</Text>
                    </View>
                    <If when={res().isOfficial}>
                      <Badge variant="info">{t("wslc.run_official")}</Badge>
                    </If>
                    <Text class="text-[11px] text-muted-foreground tabular-nums">{String(res().starCount)}</Text>
                  </View>
                )}
              </Each>
            </Scroll>
          </If>
          <If when={resolveImage() && resolveImage() !== image().trim()}>
            <Text class="text-xs text-muted-foreground font-mono">{resolveImage()}</Text>
          </If>

          <View class="flex-row gap-3">
            <FormField label={t("common.name")} class="flex-1">
              <Input
                size="sm"
                value={name()}
                accessibilityLabel={t("common.name")}
                onChange={({ value }) => name.set(value)}
              />
            </FormField>
            <View class="w-40">
              <FormField label={t("wslc.run_restart")}>
                <Select
                  size="sm"
                  items={[
                    { value: "no", title: "no" },
                    { value: "always", title: "always" },
                  ]}
                  value={restartPolicy()}
                  accessibilityLabel={t("wslc.run_restart")}
                  onChange={({ value }) => {
                    if (value) restartPolicy.set(value);
                  }}
                />
              </FormField>
            </View>
          </View>

          <FormField label={t("wslc.run_mode")}>
            <RadioGroup
              value={mode()}
              accessibilityLabel={t("wslc.run_mode")}
              class="flex-row gap-4"
              onChange={({ value }) => mode.set(value)}
            >
              <RadioGroupItem value="background">{t("wslc.run_mode_bg")}</RadioGroupItem>
              <RadioGroupItem value="interactive">{t("wslc.run_mode_it")}</RadioGroupItem>
            </RadioGroup>
          </FormField>

          <View class="gap-2">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs font-medium text-foreground">{t("wslc.run_ports")}</Text>
              <Button variant="outline" size="xs" onPress={addPort}>
                <View class="flex-row items-center gap-1">
                  <AppIcon name="plus" size={12} />
                  <Text>{t("common.add")}</Text>
                </View>
              </Button>
            </View>
            <Each of={ports()} key="index">
              {(port, idx) => (
                <View class="flex-row items-center gap-2">
                  <View class="w-28">
                    <Input
                      size="xs"
                      value={port().hostIp ?? ""}
                      placeholder="0.0.0.0"
                      accessibilityLabel="Host IP"
                      onChange={({ value }) => updatePort(idx(), { hostIp: value || null })}
                    />
                  </View>
                  <View class="w-20">
                    <Input
                      size="xs"
                      value={port().hostPort}
                      accessibilityLabel="Host Port"
                      onChange={({ value }) => updatePort(idx(), { hostPort: value })}
                    />
                  </View>
                  <Text class="text-xs text-muted-foreground">:</Text>
                  <View class="w-20">
                    <Input
                      size="xs"
                      value={port().containerPort}
                      accessibilityLabel="Container Port"
                      onChange={({ value }) => updatePort(idx(), { containerPort: value })}
                    />
                  </View>
                  <View class="w-24">
                    <Select
                      size="xs"
                      items={[
                        { value: "tcp", title: "TCP" },
                        { value: "udp", title: "UDP" },
                      ]}
                      value={port().protocol}
                      accessibilityLabel="Protocol"
                      onChange={({ value }) => {
                        if (value) updatePort(idx(), { protocol: value });
                      }}
                    />
                  </View>
                  <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.remove")} onPress={() => removePort(idx())}>
                    <AppIcon name="x" size={12} />
                  </Button>
                </View>
              )}
            </Each>
          </View>

          <View class="gap-2">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs font-medium text-foreground">{t("wslc.run_mounts")}</Text>
              <Button variant="outline" size="xs" onPress={addMount}>
                <View class="flex-row items-center gap-1">
                  <AppIcon name="plus" size={12} />
                  <Text>{t("common.add")}</Text>
                </View>
              </Button>
            </View>
            <Each of={mounts()} key="index">
              {(mount, idx) => (
                <View class="flex-row items-center gap-2">
                  <View class="w-24">
                    <Select
                      size="xs"
                      items={[
                        { value: "bind", title: "bind" },
                        { value: "volume", title: "volume" },
                      ]}
                      value={mount().mountType}
                      accessibilityLabel="Mount type"
                      onChange={({ value }) => {
                        if (value) updateMount(idx(), { mountType: value });
                      }}
                    />
                  </View>
                  <View class="flex-1">
                    <Input
                      size="xs"
                      value={mount().source}
                      placeholder={mount().mountType === "bind" ? "C:\\data" : "my-volume"}
                      accessibilityLabel="Mount source"
                      onChange={({ value }) => updateMount(idx(), { source: value })}
                    />
                  </View>
                  <If when={mount().mountType === "bind"}>
                    <Button variant="outline" size="xs" onPress={() => void pickMountSource(idx())}>
                      <Text>{t("common.browse")}</Text>
                    </Button>
                  </If>
                  <View class="w-28">
                    <Input
                      size="xs"
                      value={mount().target}
                      placeholder="/data"
                      accessibilityLabel="Mount target"
                      onChange={({ value }) => updateMount(idx(), { target: value })}
                    />
                  </View>
                  <Checkbox
                    checked={mount().readonly}
                    accessibilityLabel="Read only"
                    onChange={({ checked }) => updateMount(idx(), { readonly: checked })}
                  />
                  <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.remove")} onPress={() => removeMount(idx())}>
                    <AppIcon name="x" size={12} />
                  </Button>
                </View>
              )}
            </Each>
          </View>

          <FormField label={t("wslc.run_env")}>
            <View class="gap-2">
              <Textarea
                value={envText()}
                placeholder={"KEY=value\nANOTHER=value"}
                accessibilityLabel={t("wslc.run_env")}
                class="font-mono min-h-[64px]"
                onChange={({ value }) => envText.set(value)}
              />
              <Button variant="outline" size="xs" class="self-start" onPress={() => void pasteEnv()}>
                <Text>{t("wslc.run_paste_env")}</Text>
              </Button>
            </View>
          </FormField>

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
                <View class="flex-row gap-3">
                  <FormField label={t("wslc.run_entrypoint")} class="flex-1">
                    <Input size="sm" value={entrypoint()} accessibilityLabel={t("wslc.run_entrypoint")} onChange={({ value }) => entrypoint.set(value)} />
                  </FormField>
                  <FormField label={t("wslc.run_workdir")} class="flex-1">
                    <Input size="sm" value={workdir()} accessibilityLabel={t("wslc.run_workdir")} onChange={({ value }) => workdir.set(value)} />
                  </FormField>
                </View>
                <View class="flex-row gap-3">
                  <FormField label={t("wslc.run_user")} class="flex-1">
                    <Input size="sm" value={user()} accessibilityLabel={t("wslc.run_user")} onChange={({ value }) => user.set(value)} />
                  </FormField>
                  <FormField label={t("wslc.run_network")} class="flex-1">
                    <Input size="sm" value={network()} accessibilityLabel={t("wslc.run_network")} onChange={({ value }) => network.set(value)} />
                  </FormField>
                </View>
                <View class="flex-row gap-3">
                  <FormField label={t("wslc.run_cpus")} class="flex-1">
                    <Input size="sm" value={cpus()} accessibilityLabel={t("wslc.run_cpus")} onChange={({ value }) => cpus.set(value)} />
                  </FormField>
                  <FormField label={t("wslc.run_memory")} class="flex-1">
                    <Input size="sm" value={memoryMib()} accessibilityLabel={t("wslc.run_memory")} onChange={({ value }) => memoryMib.set(value)} />
                  </FormField>
                </View>
                <View class="flex-row items-center justify-between">
                  <Text class="text-sm text-foreground">{t("wslc.run_rm")}</Text>
                  <Switch
                    checked={removeOnExit()}
                    accessibilityLabel={t("wslc.run_rm")}
                    onChange={({ checked }) => removeOnExit.set(checked)}
                  />
                </View>
                <View class="gap-2">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-xs font-medium text-foreground">{t("wslc.run_labels")}</Text>
                    <Button variant="outline" size="xs" onPress={addLabel}>
                      <Text>{t("common.add")}</Text>
                    </Button>
                  </View>
                  <Each of={labels()} key="index">
                    {(label, idx) => (
                      <View class="flex-row items-center gap-2">
                        <Input
                          size="xs"
                          value={label().key}
                          placeholder="key"
                          accessibilityLabel="Label key"
                          class="flex-1"
                          onChange={({ value }) => updateLabel(idx(), { key: value })}
                        />
                        <Input
                          size="xs"
                          value={label().value}
                          placeholder="value"
                          accessibilityLabel="Label value"
                          class="flex-1"
                          onChange={({ value }) => updateLabel(idx(), { value })}
                        />
                        <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.remove")} onPress={() => removeLabel(idx())}>
                          <AppIcon name="x" size={12} />
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            </If>
          </View>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button variant="default" loading={submitting()} onPress={submit}>
            <Text>{t("wslc.action_run")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
