// ResourceDialogs: Pull image, Push, Save, Load, Create volume/network, Registry login, Prune, Remove.
import { effect, Scroll, signal, Text, untracked, View } from "nsh";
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
  type InputRef,
} from "nsh-ui";
import type { WslcResource } from "wsldesktop-native";
import { backend, patchSettings } from "../store/appStore";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { FormField, DialogBody } from "../ui/Form";
import { createImageSearch } from "../lib/imageSearch";
import { formatError } from "../lib/errors";
import { isValidIpv4Cidr } from "../lib/validation";
import { toastInfo, toastError } from "../ui/Toast";

interface BaseDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  session: string;
}

function submitAction(request: Parameters<typeof backend.wslcAction>[0]): boolean {
  try {
    backend.wslcAction(request);
    toastInfo(t("wsl.action_submitted"));
    return true;
  } catch (err) {
    toastError(t("common.error"), err);
    return false;
  }
}

/** Props for {@link PullImageDialog}. */
export interface PullImageDialogProps extends BaseDialogProps { }

/** Pull an image from Docker Hub or a manual reference. */
export function PullImageDialog(props: PullImageDialogProps) {
  const { query, results, loading, error, settled, setQuery, submit: submitSearch } = createImageSearch();
  const searchRef = signal<InputRef>();
  const image = signal("");
  const saveMirror = signal(false);

  effect(() => {
    if (!props.open) {
      untracked(() => {
        image.set("");
        saveMirror.set(false);
        error.set(null);
        setQuery("");
      });
    }
  });

  const submit = async () => {
    const ref = image().trim();
    if (!ref) {
      error.set(t("wslc.run_image"));
      return;
    }
    if (submitAction({ kind: "pull", session: props.session, images: [ref] })) {
      if (saveMirror()) {
        const first = ref.split("/")[0];
        const host =
          first.includes(".") || first.includes(":") || first === "localhost"
            ? first
            : "docker.io";
        try {
          await patchSettings({ defaultImageRegistry: host });
        } catch {
          // Mirror preference is optional.
        }
      }
      props.onOpenChange(false);
    }
  };

  return (
    <Dialog
      open={props.open}
      onOpenChange={({ open }) => props.onOpenChange(open)}
      onOpen={() => searchRef()?.focus()}
    >
      <DialogContent class="w-[560px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.action_pull")}</Text>
          </DialogTitle>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("wslc.run_search_hub")}>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input
                  ref={searchRef}
                  size="sm"
                  value={query()}
                  placeholder="nginx"
                  accessibilityLabel={t("wslc.run_search_hub")}
                  cleanable
                  submitBehavior="submit"
                  onChange={({ value }) => setQuery(value)}
                  onSubmit={() => submitSearch()}
                />
              </View>
              <Button variant="outline" size="sm" loading={loading()} onPress={() => submitSearch()}>
                <Text>{t("common.search")}</Text>
              </Button>
            </View>
          </FormField>
          <If when={results().length > 0}>
            <Scroll class="rounded-lg border border-border bg-card max-h-[160px]" contentClass="gap-1.5 p-1.5">
              <Each of={results()} key={(r) => r.repoName}>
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
                  </View>
                )}
              </Each>
            </Scroll>
          </If>
          <If
            when={
              query().trim().length > 0 &&
              !loading() &&
              !error() &&
              results().length === 0 &&
              settled() === query().trim()
            }
          >
            <Text class="text-xs text-muted-foreground">{t("wslc.run_search_empty")}</Text>
          </If>
          <FormField label={t("wslc.run_image")} required>
            <Input
              size="sm"
              value={image()}
              placeholder="nginx:latest"
              accessibilityLabel={t("wslc.run_image")}
              onChange={({ value }) => image.set(value)}
            />
          </FormField>
          <Checkbox
            checked={saveMirror()}
            accessibilityLabel={t("wslc.pull_save_mirror")}
            onChange={({ checked }) => saveMirror.set(checked)}
          >
            <Text class="text-xs text-foreground">{t("wslc.pull_save_mirror")}</Text>
          </Checkbox>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button variant="default" onPress={() => void submit()}>
            <Text>{t("wslc.action_pull")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link PushImageDialog}. */
export interface PushImageDialogProps extends BaseDialogProps {
  initialRef?: string;
}

/** Push an image to a registry. */
export function PushImageDialog(props: PushImageDialogProps) {
  const image = signal(props.initialRef ?? "");
  const error = signal<string | null>(null);
  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[480px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.action_push")}</Text>
          </DialogTitle>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("wslc.run_image")} required>
            <Input size="sm" value={image()} accessibilityLabel={t("wslc.run_image")} onChange={({ value }) => image.set(value)} />
          </FormField>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            onPress={() => {
              if (!image().trim()) {
                error.set(t("wslc.run_image"));
                return;
              }
              if (submitAction({ kind: "push", session: props.session, images: [image().trim()] })) {
                props.onOpenChange(false);
              }
            }}
          >
            <Text>{t("wslc.action_push")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link SaveImageDialog}. */
export interface SaveImageDialogProps extends BaseDialogProps {
  images: string[];
}

/** Save one or more images to an archive. */
export function SaveImageDialog(props: SaveImageDialogProps) {
  const selected = signal<string[]>([]);
  const path = signal("");
  const error = signal<string | null>(null);

  const toggle = (ref: string, checked: boolean) => {
    if (checked) selected.set([...selected(), ref]);
    else selected.set(selected().filter((r) => r !== ref));
  };

  const pickPath = async () => {
    const p = await FileDialog.saveFile({
      title: t("wslc.action_save"),
      fileName: "images.tar",
      filters: [{ name: "Tar archive", extensions: ["tar"] }],
    });
    if (p) path.set(p);
  };

  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[520px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.action_save")}</Text>
          </DialogTitle>
        </DialogHeader>
        <DialogBody>
          <Scroll class="rounded-lg border border-border bg-card max-h-[160px]" contentClass="gap-1.5 p-2">
            <Each of={props.images} key={(ref, i) => `${i}:${ref}`}>
              {(ref) => (
                <Checkbox
                  checked={selected().includes(ref())}
                  accessibilityLabel={ref()}
                  onChange={({ checked }) => toggle(ref(), checked)}
                >
                  <Text class="text-xs font-mono text-foreground">{ref()}</Text>
                </Checkbox>
              )}
            </Each>
          </Scroll>
          <FormField label={t("wslc.action_save")} required>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input size="sm" value={path()} accessibilityLabel={t("wslc.action_save")} onChange={({ value }) => path.set(value)} />
              </View>
              <Button variant="outline" size="sm" onPress={() => void pickPath()}>
                <Text>{t("common.browse")}</Text>
              </Button>
            </View>
          </FormField>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            onPress={() => {
              if (selected().length === 0 || !path().trim()) {
                error.set(t("common.required"));
                return;
              }
              if (submitAction({ kind: "save", session: props.session, images: selected(), path: path().trim() })) {
                props.onOpenChange(false);
              }
            }}
          >
            <Text>{t("wslc.action_save")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link LoadImageDialog}. */
export interface LoadImageDialogProps extends BaseDialogProps { }

/** Load an image archive. */
export function LoadImageDialog(props: LoadImageDialogProps) {
  const path = signal("");
  const error = signal<string | null>(null);
  const pick = async () => {
    const p = await FileDialog.openFile({
      title: t("wslc.action_load"),
      filters: [{ name: "Image archive", extensions: ["tar", "gz", "tgz"] }],
    });
    if (p) path.set(p);
  };
  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[480px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.action_load")}</Text>
          </DialogTitle>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("wslc.action_load")} required>
            <View class="flex-row gap-2">
              <View class="flex-1">
                <Input size="sm" value={path()} accessibilityLabel={t("wslc.action_load")} onChange={({ value }) => path.set(value)} />
              </View>
              <Button variant="outline" size="sm" onPress={() => void pick()}>
                <Text>{t("common.browse")}</Text>
              </Button>
            </View>
          </FormField>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            onPress={() => {
              if (!path().trim()) {
                error.set(t("common.required"));
                return;
              }
              if (submitAction({ kind: "load", session: props.session, path: path().trim() })) {
                props.onOpenChange(false);
              }
            }}
          >
            <Text>{t("wslc.action_load")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link CreateVolumeDialog}. */
export interface CreateVolumeDialogProps extends BaseDialogProps { }

/** Create a guest or VHD volume. */
export function CreateVolumeDialog(props: CreateVolumeDialogProps) {
  const name = signal("");
  const driver = signal("guest");
  const sizeGib = signal("10");
  const allocation = signal("dynamic");
  const error = signal<string | null>(null);
  effect(() => {
    if (!props.open) {
      untracked(() => {
        name.set("");
        driver.set("guest");
        sizeGib.set("10");
        allocation.set("dynamic");
        error.set(null);
      });
    }
  });
  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[480px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.action_create_volume")}</Text>
          </DialogTitle>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("common.name")}>
            <Input size="sm" value={name()} accessibilityLabel={t("common.name")} onChange={({ value }) => name.set(value)} />
          </FormField>
          <FormField label={t("wslc.col_driver")}>
            <RadioGroup value={driver()} accessibilityLabel={t("wslc.col_driver")} onChange={({ value }) => driver.set(value)}>
              <RadioGroupItem value="guest">{t("wslc.volume_driver_guest")}</RadioGroupItem>
              <RadioGroupItem value="vhd">{t("wslc.volume_driver_vhd")}</RadioGroupItem>
            </RadioGroup>
          </FormField>
          <If when={driver() === "vhd"}>
            <FormField label={t("wslc.volume_size_gib")}>
              <Input size="sm" value={sizeGib()} accessibilityLabel={t("wslc.volume_size_gib")} onChange={({ value }) => sizeGib.set(value)} />
            </FormField>
            <FormField label={t("wslc.volume_allocation")}>
              <Select
                size="sm"
                items={[
                  { value: "dynamic", title: t("wsl.mode_dynamic") },
                  { value: "fixed", title: t("wsl.mode_fixed") },
                ]}
                value={allocation()}
                accessibilityLabel={t("wslc.volume_allocation")}
                onChange={({ value }) => {
                  if (value) allocation.set(value);
                }}
              />
            </FormField>
          </If>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            onPress={() => {
              const size = Number(sizeGib());
              if (driver() === "vhd" && (!Number.isFinite(size) || !Number.isInteger(size) || size <= 0)) {
                error.set(t("wslc.volume_size_gib"));
                return;
              }
              if (
                submitAction({
                  kind: "volumeCreate",
                  session: props.session,
                  id: name().trim() || null,
                  volumeDriver: driver(),
                  volumeSizeGib: driver() === "vhd" ? size : null,
                  volumeFixed: driver() === "vhd" ? allocation() === "fixed" : null,
                })
              ) {
                props.onOpenChange(false);
              }
            }}
          >
            <Text>{t("wslc.action_create_volume")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link CreateNetworkDialog}. */
export interface CreateNetworkDialogProps extends BaseDialogProps { }

/** Create a bridge network. */
export function CreateNetworkDialog(props: CreateNetworkDialogProps) {
  const name = signal("");
  const subnet = signal("");
  const gateway = signal("");
  const internal = signal(false);
  const ipv6 = signal(false);
  const error = signal<string | null>(null);
  effect(() => {
    if (!props.open) {
      untracked(() => {
        name.set("");
        subnet.set("");
        gateway.set("");
        internal.set(false);
        ipv6.set(false);
        error.set(null);
      });
    }
  });
  return (
    <Dialog open={props.open} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="w-[480px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.action_create_network")}</Text>
          </DialogTitle>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("common.name")} required>
            <Input size="sm" value={name()} accessibilityLabel={t("common.name")} onChange={({ value }) => name.set(value)} />
          </FormField>
          <FormField label={t("wslc.network_subnet")}>
            <Input size="sm" value={subnet()} placeholder="172.20.0.0/16" accessibilityLabel={t("wslc.network_subnet")} onChange={({ value }) => subnet.set(value)} />
          </FormField>
          <FormField label={t("wslc.network_gateway")}>
            <Input size="sm" value={gateway()} placeholder="172.20.0.1" accessibilityLabel={t("wslc.network_gateway")} onChange={({ value }) => gateway.set(value)} />
          </FormField>
          <View class="flex-row items-center justify-between">
            <Text class="text-sm text-foreground">{t("wslc.network_internal")}</Text>
            <Switch checked={internal()} accessibilityLabel={t("wslc.network_internal")} onChange={({ checked }) => internal.set(checked)} />
          </View>
          <View class="flex-row items-center justify-between">
            <Text class="text-sm text-foreground">{t("wslc.network_ipv6")}</Text>
            <Switch checked={ipv6()} accessibilityLabel={t("wslc.network_ipv6")} onChange={({ checked }) => ipv6.set(checked)} />
          </View>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            onPress={() => {
              if (!name().trim()) {
                error.set(t("common.required"));
                return;
              }
              if (subnet().trim() && !isValidIpv4Cidr(subnet())) {
                error.set(t("wslc.network_subnet"));
                return;
              }
              if (
                submitAction({
                  kind: "networkCreate",
                  session: props.session,
                  id: name().trim(),
                  subnet: subnet().trim() || null,
                  gateway: gateway().trim() || null,
                  internal: internal(),
                  ipv6: ipv6(),
                })
              ) {
                props.onOpenChange(false);
              }
            }}
          >
            <Text>{t("wslc.action_create_network")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link RegistryLoginDialog}. */
export interface RegistryLoginDialogProps extends BaseDialogProps { }

/** Sign in to a container registry; password is sent over stdin only. */
export function RegistryLoginDialog(props: RegistryLoginDialogProps) {
  const server = signal("docker.io");
  const customServer = signal("");
  const username = signal("");
  const password = signal("");
  const error = signal<string | null>(null);
  const effectiveServer = () => (server() === "__custom" ? customServer().trim() : server());
  const resetForm = () => {
    server.set("docker.io");
    customServer.set("");
    username.set("");
    password.set("");
    error.set(null);
  };
  effect(() => {
    if (!props.open) {
      untracked(resetForm);
    }
  });

  return (
    <Dialog
      open={props.open}
      onOpenChange={({ open }) => {
        if (!open) {
          password.set("");
          error.set(null);
        }
        props.onOpenChange(open);
      }}
    >
      <DialogContent class="w-[480px]">
        <DialogHeader>
          <DialogTitle>
            <Text class="text-base font-semibold text-foreground">{t("wslc.login_title")}</Text>
          </DialogTitle>
          <DialogDescription>
            <Text class="text-xs text-muted-foreground">{t("wslc.login_password_note")}</Text>
          </DialogDescription>
        </DialogHeader>
        <DialogBody>
          <FormField label={t("wslc.col_server")} required>
            <Select
              size="sm"
              items={[
                { value: "docker.io", title: "docker.io" },
                { value: "ghcr.io", title: "ghcr.io" },
                { value: "quay.io", title: "quay.io" },
                { value: "mcr.microsoft.com", title: "mcr.microsoft.com" },
                { value: "__custom", title: t("common.custom") },
              ]}
              value={server()}
              accessibilityLabel={t("wslc.col_server")}
              onChange={({ value }) => {
                if (value) server.set(value);
              }}
            />
          </FormField>
          <If when={server() === "__custom"}>
            <FormField label={t("wslc.col_server")} required>
              <Input size="sm" value={customServer()} accessibilityLabel={t("wslc.col_server")} onChange={({ value }) => customServer.set(value)} />
            </FormField>
          </If>
          <FormField label={t("wslc.col_username")} required>
            <Input size="sm" value={username()} accessibilityLabel={t("wslc.col_username")} onChange={({ value }) => username.set(value)} />
          </FormField>
          <FormField label={t("wslc.login_password")} required>
            <Input size="sm" masked value={password()} accessibilityLabel={t("wslc.login_password")} onChange={({ value }) => password.set(value)} />
          </FormField>
          <If when={error()}>
            <Text class="text-xs text-destructive">{error() ?? ""}</Text>
          </If>
        </DialogBody>
        <DialogFooter>
          <Button variant="outline" onPress={() => props.onOpenChange(false)}>
            <Text>{t("common.cancel")}</Text>
          </Button>
          <Button
            variant="default"
            onPress={() => {
              if (!effectiveServer() || !username().trim() || !password()) {
                error.set(t("common.required"));
                return;
              }
              if (
                submitAction({
                  kind: "login",
                  session: props.session,
                  server: effectiveServer(),
                  username: username().trim(),
                  password: password(),
                })
              ) {
                password.set("");
                props.onOpenChange(false);
              }
            }}
          >
            <Text>{t("wslc.action_sign_in")}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Props for {@link PruneDialog}. */
export interface PruneDialogProps extends BaseDialogProps {
  resourceKind: "image" | "volume";
}

/** Preview unused resources then prune them. */
export function PruneDialog(props: PruneDialogProps) {
  const candidates = signal<WslcResource[]>([]);
  const loading = signal(false);
  const error = signal<string | null>(null);

  effect(() => {
    if (!props.open) return;
    let disposed = false;
    untracked(() => {
      loading.set(true);
      error.set(null);
      candidates.set([]);
    });
    void backend
      .pruneCandidates(props.session, props.resourceKind)
      .then((list) => {
        if (!disposed) candidates.set(list);
      })
      .catch((err) => {
        if (!disposed) error.set(formatError(err));
      })
      .finally(() => {
        if (!disposed) loading.set(false);
      });
    return () => {
      disposed = true;
    };
  });

  return (
    <ConfirmDialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      title={t("wslc.prune_title")}
      description={
        error()
          ? error() ?? ""
          : loading()
            ? t("common.loading")
            : candidates().length > 0
              ? candidates().map((r) => r.name || r.id).join(", ")
              : t("wslc.prune_empty")
      }
      confirmLabel={t("wslc.action_prune")}
      danger
      loading={loading()}
      disabled={loading() || !!error() || candidates().length === 0}
      onConfirm={() => {
        submitAction({ kind: "prune", session: props.session, resourceKind: props.resourceKind });
        props.onOpenChange(false);
      }}
    />
  );
}

/** Props for {@link RemoveResourceDialog}. */
export interface RemoveResourceDialogProps extends BaseDialogProps {
  resource: WslcResource | null;
  force?: boolean;
}

/** Remove a container, image, volume, or network with safety guards. */
export function RemoveResourceDialog(props: RemoveResourceDialogProps) {
  const consent = signal(false);
  const networkInUse = signal<boolean | null>(null);
  const networkError = signal<string | null>(null);
  const res = () => props.resource;
  const isVhdVolume = () => res()?.kind === "volume" && (res()?.driver ?? "").toLowerCase() === "vhd";
  const isNetwork = () => res()?.kind === "network";

  effect(() => {
    if (!props.open || !isNetwork()) {
      untracked(() => {
        networkInUse.set(null);
        networkError.set(null);
      });
      return;
    }
    const id = res()?.id ?? "";
    if (!id) return;
    let disposed = false;
    untracked(() => {
      networkInUse.set(null);
      networkError.set(null);
    });
    void backend
      .wslcNetworkInUse(props.session, id)
      .then((used) => {
        if (!disposed) networkInUse.set(used);
      })
      .catch((err) => {
        if (!disposed) networkError.set(formatError(err));
      });
    return () => {
      disposed = true;
    };
  });

  effect(() => {
    // Reset consent when the target or open state changes.
    props.resource?.id;
    props.open;
    untracked(() => consent.set(false));
  });

  const description = () =>
    networkError()
      ? networkError() ?? ""
      : networkInUse() === true
        ? t("wslc.network_in_use")
        : networkInUse() === null
          ? t("common.loading")
          : t("common.remove");

  return (
    <ConfirmDialog
      open={props.open}
      onOpenChange={(open) => {
        if (!open) consent.set(false);
        props.onOpenChange(open);
      }}
      title={`${t("common.remove")} ${res()?.name || res()?.id || ""}`}
      description={description()}
      confirmLabel={t("common.remove")}
      danger
      disabled={
        (isVhdVolume() && !consent()) ||
        (isNetwork() && (networkInUse() !== false || !!networkError()))
      }
      consentLabel={isVhdVolume() ? t("wslc.volume_remove_vhd_consent") : undefined}
      consentChecked={consent()}
      onConsentChange={consent.set}
      onConfirm={() => {
        const r = res();
        if (!r) return;
        if (isNetwork()) {
          if (networkInUse() !== false || !!networkError()) return;
          submitAction({ kind: "remove", session: props.session, resourceKind: "network", id: r.id });
        } else {
          submitAction({
            kind: "remove",
            session: props.session,
            resourceKind: r.kind,
            id: r.id,
            force: props.force ?? true,
          });
        }
        consent.set(false);
        props.onOpenChange(false);
      }}
    />
  );
}

