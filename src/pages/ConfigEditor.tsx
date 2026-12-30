// ConfigEditor: lossless configuration editor for .wslconfig, /etc/wsl.conf, and settings.yaml.
import { computed, effect, Scroll, signal, Text, untracked, View } from "nsh";
import {
  Alert,
  AlertAction,
  AlertTitle,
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
  Switch,
  Tabs,
  TabsList,
  TabsTrigger,
  Textarea,
} from "nsh-ui";
import { t } from "nsh/i18n";
import type {
  ConfigApprovals,
  ConfigBackup,
  ConfigDiagnostic,
  ConfigFieldMeta,
  ConfigSnapshot,
  GuestConfigRequest,
} from "wsldesktop-native";
import { formatError, toAppError } from "../lib/errors";
import { formatBytes, formatTime } from "../lib/format";
import { backend, hostStatus, wsl } from "../store/appStore";
import { DetailSheet, DiffBlock } from "../ui/Detail";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { DialogBody } from "../ui/Form";
import { EmptyState } from "../ui/Layout";
import { toastError, toastInfo, toastSuccess } from "../ui/Toast";
import {
  clearPendingUnsaved,
  completePendingUnsaved,
  guardAction,
  setUnsavedGuard,
} from "../app/navigation";

/** Configuration target kinds. */
export type ConfigTargetKind = "wslconfig" | "wslConf" | "wslcSettings";

/** Props for {@link ConfigEditor}. */
export interface ConfigEditorProps {
  target: ConfigTargetKind;
  distroName?: string;
}

/** Returns the localized label of a config group. */
function groupLabel(group: string): string {
  const key = `config.group_${group}` as "config.group_wsl2";
  const text = t(key);
  return text === key ? group : text;
}

/** Parses form draft values from the loaded snapshot. */
function buildDraft(snapshot: ConfigSnapshot): Record<string, string> {
  const out: Record<string, string> = {};
  for (const entry of snapshot.values) {
    out[entry.key] = entry.value;
  }
  return out;
}

/** Lossless configuration editor with Form/Source modes, backups, conflict diff, and approvals. */
export function ConfigEditor(props: ConfigEditorProps) {
  const snapshot = signal<ConfigSnapshot | null>(null);
  const draft = signal<Record<string, string>>({});
  const sourceDraft = signal("");
  const mode = signal<"form" | "source">("form");
  const loading = signal(false);
  const saving = signal(false);
  const loadError = signal<string | null>(null);
  const fieldSearch = signal("");
  const onlyCustomized = signal(false);
  const showAdvanced = signal(true);
  const backups = signal<ConfigBackup[]>([]);
  const backupOpen = signal(false);
  const unlocked = signal(false);
  const dirty = signal(false);
  const restartScope = signal<string | null>(null);
  const syntaxErrors = signal<ConfigDiagnostic[]>([]);
  const fieldError = signal<string | null>(null);
  const resetConfirm = signal(false);
  const restoreConfirm = signal<ConfigBackup | null>(null);

  // Conflict dialog state.
  const conflictOpen = signal(false);
  const conflictSnapshot = signal<ConfigSnapshot | null>(null);
  const diffOpen = signal(false);
  const diffBefore = signal("");
  const diffAfter = signal("");

  // Approvals state.
  const approvals = signal<ConfigApprovals>({});
  const approvalDialog = signal<{
    title: string;
    description: string;
    kind: "unknownKeys" | "unverifiedUser" | "sparseChange" | "credentialStore" | "storagePath";
  } | null>(null);

  const isGuest = () => props.target === "wslConf";
  const guestRequest = (expected?: ConfigSnapshot | null): GuestConfigRequest => {
    const d = (wsl()?.distros ?? []).find((x) => x.name === props.distroName);
    return {
      name: props.distroName ?? "",
      registryId: d?.registryId ?? null,
      basePath: d?.basePath ?? null,
      version: d?.version ?? null,
      expectedFingerprint: expected?.fingerprint ?? snapshot()?.fingerprint ?? null,
      unlockManaged: unlocked(),
    };
  };

  const hostKind = () => (props.target === "wslconfig" ? "wslconfig" : "wslcSettings");
  const rustKind = () => (props.target === "wslConf" ? "wslConf" : props.target);

  let loadSeq = 0;
  const load = async (keepUnlocked = true) => {
    const seq = ++loadSeq;
    loading.set(true);
    loadError.set(null);
    try {
      let snap: ConfigSnapshot;
      if (isGuest()) {
        snap = await backend.loadGuestConfig(guestRequest());
      } else {
        snap = await backend.loadHostConfig(hostKind());
      }
      if (seq !== loadSeq) return;
      snapshot.set(snap);
      draft.set(buildDraft(snap));
      sourceDraft.set(snap.source);
      syntaxErrors.set(snap.diagnostics.filter((d) => d.severity === "error"));
      fieldError.set(null);
      approvals.set({});
      restartScope.set(null);
      dirty.set(false);
      if (!keepUnlocked) unlocked.set(false);
      const list = isGuest()
        ? await backend.guestConfigBackups(guestRequest())
        : await backend.hostConfigBackups(hostKind());
      if (seq === loadSeq) backups.set(list);
    } catch (err) {
      if (seq === loadSeq) loadError.set(formatError(err));
    } finally {
      if (seq === loadSeq) loading.set(false);
    }
  };

  // Reload whenever the target or selected distro changes. Everything else is untracked so
  // snapshot/wsl updates never re-trigger loading (which previously caused an endless spinner).
  effect(() => {
    const target = props.target;
    const distro = props.distroName ?? "";
    untracked(() => {
      snapshot.set(null);
      void target;
      void distro;
      unlocked.set(false);
      void load(false);
    });
  });

  const markDirty = () => {
    dirty.set(true);
  };

  const setField = (key: string, value: string) => {
    const snap = snapshot();
    if (!snap) return;
    const meta = snap.fields.find((f) => f.key === key);
    let normalized = value;
    if (meta?.kind === "size") {
      const m = /^(\d+(?:\.\d+)?)\s*(gb|gib|mb|mib)$/i.exec(value.trim());
      if (m) {
        const mult = /gb|gib/i.test(m[2]) ? 1024 * 1024 * 1024 : 1024 * 1024;
        normalized = String(Math.round(Number(m[1]) * mult));
      }
    }
    draft.set({ ...draft(), [key]: value });
    try {
      const patched = backend.patchConfigSource(rustKind(), sourceDraft(), [
        { key, value: normalized },
      ]);
      sourceDraft.set(patched);
      fieldError.set(null);
    } catch (err) {
      fieldError.set(formatError(err));
    }
    markDirty();
  };

  const applyApprovalsIfNeeded = (source: string): boolean => {
    const snap = snapshot();
    if (!snap) return true;
    const nextUnknown = detectUnknownKeys(snap, source);
    if (nextUnknown.length > 0 && !approvals().approveUnknownKeys) {
      approvalDialog.set({
        title: t("config.approval_unknown_keys"),
        description: nextUnknown.join(", "),
        kind: "unknownKeys",
      });
      return false;
    }
    return true;
  };

  const detectUnknownKeys = (snap: ConfigSnapshot, source: string): string[] => {
    if (props.target === "wslcSettings") {
      const known = new Set(snap.fields.map((f) => f.key));
      const found: string[] = [];
      let section = "";
      for (const rawLine of source.split(/\r?\n/)) {
        if (!rawLine.trim() || rawLine.trimStart().startsWith("#")) continue;
        const top = /^([A-Za-z0-9_.-]+):\s*(.*)$/.exec(rawLine);
        if (top) {
          const inline = top[2].trim();
          if (inline === "" || inline.startsWith("#")) {
            section = top[1];
            if (!known.has(section) && !found.includes(section)) {
              // A section header may contain known nested keys; flag only if no field uses it.
              const hasKnownChild = snap.fields.some((f) => f.key.startsWith(`${section}.`));
              if (!hasKnownChild && !found.includes(section)) found.push(section);
            }
          } else {
            section = "";
            if (!known.has(top[1]) && !found.includes(top[1])) found.push(top[1]);
          }
          continue;
        }
        const nested = /^\s+([A-Za-z0-9_.-]+):\s*/.exec(rawLine);
        if (nested) {
          const full = section ? `${section}.${nested[1]}` : nested[1];
          if (!known.has(full) && !found.includes(full)) found.push(full);
        }
      }
      return found;
    }
    if (props.target === "wslconfig") {
      const known = new Set(snap.fields.map((f) => f.key));
      let sec = "";
      const found: string[] = [];
      for (const line of source.split(/\r?\n/)) {
        const sm = /^\s*\[([^\]]+)\]/.exec(line);
        if (sm) {
          sec = sm[1].trim().toLowerCase();
          continue;
        }
        const kv = /^\s*([^=;#\s][^=]*?)\s*=/.exec(line);
        if (kv) {
          const key = `${sec}.${kv[1].trim().toLowerCase()}`;
          if (!known.has(key) && !found.includes(key)) found.push(key);
        }
      }
      return found;
    }
    return [];
  };

  const doSave = async (forceOverwrite = false): Promise<boolean> => {
    const snap = snapshot();
    if (!snap) return false;
    if (mode() === "form" && fieldError()) {
      toastError(t("common.error"), fieldError() ?? "");
      return false;
    }
    const source = sourceDraft();
    if (!forceOverwrite && !applyApprovalsIfNeeded(source)) return false;
    saving.set(true);
    try {
      let saved: ConfigSnapshot;
      if (isGuest()) {
        saved = await backend.saveGuestConfig(guestRequest(snap), source, approvals());
      } else {
        saved = await backend.saveHostConfig(hostKind(), snap, source, approvals());
      }
      snapshot.set(saved);
      draft.set(buildDraft(saved));
      sourceDraft.set(saved.source);
      syntaxErrors.set(saved.diagnostics.filter((d) => d.severity === "error"));
      fieldError.set(null);
      dirty.set(false);
      approvals.set({});
      restartScope.set(saved.restartScope);
      toastSuccess(t("config.saved_toast"));
      try {
        const list = isGuest()
          ? await backend.guestConfigBackups(guestRequest())
          : await backend.hostConfigBackups(hostKind());
        backups.set(list);
      } catch {
        // Backup list refresh is best-effort.
      }
      completePendingUnsaved();
      return true;
    } catch (err) {
      const app = toAppError(err);
      if (app.code === "ERR_CONFIG_CONFLICT") {
        try {
          const fresh = isGuest()
            ? await backend.loadGuestConfig(guestRequest())
            : await backend.loadHostConfig(hostKind());
          conflictSnapshot.set(fresh);
          snapshot.set(fresh);
          conflictOpen.set(true);
        } catch (reloadErr) {
          toastError(t("common.error"), reloadErr);
        }
      } else if (app.code === "ERR_DEFAULT_USER_UNVERIFIED") {
        approvalDialog.set({
          title: t("config.approval_unverified_user"),
          description: app.message,
          kind: "unverifiedUser",
        });
      } else if (app.code === "ERR_APPROVAL_REQUIRED") {
        const kind = app.message.includes("sparseVhd")
          ? "sparseChange"
          : app.message.includes("credentialStore")
            ? "credentialStore"
            : app.message.includes("storagePath")
              ? "storagePath"
              : "unknownKeys";
        approvalDialog.set({
          title:
            kind === "sparseChange"
              ? t("config.approval_sparse_change")
              : kind === "credentialStore"
                ? t("config.approval_credential_store")
                : kind === "storagePath"
                  ? t("config.approval_storage_path")
                  : t("config.approval_unknown_keys"),
          description: app.message,
          kind,
        });
      } else {
        toastError(t("common.error"), err);
      }
      return false;
    } finally {
      saving.set(false);
    }
  };

  const confirmApproval = () => {
    const pending = approvalDialog();
    if (!pending) return;
    approvalDialog.set(null);
    const next: ConfigApprovals = { ...approvals() };
    if (pending.kind === "unknownKeys") next.approveUnknownKeys = true;
    if (pending.kind === "unverifiedUser") {
      // The backend compares this against the `user.default` value in the draft.
      const m = /user `([^`]+)`/.exec(pending.description ?? "");
      const entry = draft()["user.default"];
      next.approveUnverifiedUser = m?.[1] ?? (entry && entry.trim() ? entry.trim() : "confirmed");
    }
    if (pending.kind === "sparseChange") next.approveSparseChange = true;
    if (pending.kind === "credentialStore") next.approveCredentialStoreChange = true;
    if (pending.kind === "storagePath") next.approveStoragePathChange = true;
    approvals.set(next);
    void doSave();
  };

  const fieldValue = (f: ConfigFieldMeta) => {
    const current = draft()[f.key];
    const raw = current !== undefined && current !== "" ? current : (f.defaultValue ?? "");
    // Size values are stored in bytes in the file/schema; show them in GiB for the form.
    if (f.kind === "size" && /^\d+$/.test(raw)) {
      const bytes = Number(raw);
      if (Number.isFinite(bytes) && bytes > 0 && bytes % (1024 * 1024 * 1024) === 0) {
        return `${bytes / (1024 * 1024 * 1024)}GB`;
      }
    }
    return raw;
  };
  const fieldsByGroup = computed<{ group: string; fields: ConfigFieldMeta[] }[]>(() => {
    const snap = snapshot();
    if (!snap) return [];
    const q = fieldSearch().trim().toLowerCase();
    const customizedOnly = onlyCustomized();
    const groups = new Map<string, ConfigFieldMeta[]>();
    for (const f of snap.fields) {
      if (!showAdvanced() && f.advanced) continue;
      if (q && !f.key.toLowerCase().includes(q) && !groupLabel(f.group).toLowerCase().includes(q)) continue;
      if (customizedOnly) {
        const cur = draft()[f.key];
        if (cur === undefined || cur === "" || cur === f.defaultValue) continue;
      }
      const list = groups.get(f.group) ?? [];
      list.push(f);
      groups.set(f.group, list);
    }
    return Array.from(groups.entries()).map(([group, fields]) => ({ group, fields }));
  });

  const openBackups = async () => {
    try {
      const list = isGuest()
        ? await backend.guestConfigBackups(guestRequest())
        : await backend.hostConfigBackups(hostKind());
      backups.set(list);
    } catch (err) {
      toastError(t("common.error"), err);
    }
    backupOpen.set(true);
  };

  const loadBackupIntoDraft = async (id: string) => {
    try {
      const preview = isGuest()
        ? await backend.previewGuestConfigBackup(guestRequest(), id)
        : await backend.previewHostConfigBackup(hostKind(), id);
      sourceDraft.set(preview.source);
      draft.set(buildDraft(preview));
      fieldError.set(null);
      approvals.set({});
      restartScope.set(null);
      mode.set("source");
      markDirty();
      backupOpen.set(false);
      toastInfo(t("config.backup_load"));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const restoreBackup = async (id: string) => {
    const snap = snapshot();
    if (!snap) return;
    saving.set(true);
    try {
      const restored = isGuest()
        ? await backend.restoreGuestConfigBackup(guestRequest(snap), snap, id)
        : await backend.restoreHostConfigBackup(hostKind(), snap, id);
      snapshot.set(restored);
      draft.set(buildDraft(restored));
      sourceDraft.set(restored.source);
      syntaxErrors.set(restored.diagnostics.filter((d) => d.severity === "error"));
      fieldError.set(null);
      approvals.set({});
      restartScope.set(null);
      dirty.set(false);
      backupOpen.set(false);
      toastSuccess(t("config.saved_toast"));
      try {
        const list = isGuest()
          ? await backend.guestConfigBackups(guestRequest())
          : await backend.hostConfigBackups(hostKind());
        backups.set(list);
      } catch {
        // Backup list refresh is best-effort.
      }
    } catch (err) {
      toastError(t("common.error"), err);
    } finally {
      saving.set(false);
    }
  };

  const resetConfig = async () => {
    const snap = snapshot();
    if (!snap) return;
    saving.set(true);
    try {
      const reset = await backend.resetHostConfig(hostKind(), snap);
      snapshot.set(reset);
      draft.set(buildDraft(reset));
      sourceDraft.set(reset.source);
      syntaxErrors.set(reset.diagnostics.filter((d) => d.severity === "error"));
      fieldError.set(null);
      approvals.set({});
      restartScope.set(null);
      dirty.set(false);
      toastSuccess(t("config.saved_toast"));
      try {
        const list = await backend.hostConfigBackups(hostKind());
        backups.set(list);
      } catch {
        // Backup list refresh is best-effort.
      }
    } catch (err) {
      toastError(t("common.error"), err);
    } finally {
      saving.set(false);
    }
  };

  const reloadFromConflict = async () => {
    conflictOpen.set(false);
    clearPendingUnsaved();
    await load(true);
  };

  const viewConflictDiff = () => {
    const fresh = conflictSnapshot();
    if (!fresh) return;
    diffBefore.set(sourceDraft());
    diffAfter.set(fresh.source);
    diffOpen.set(true);
  };

  const overwriteConflict = () => {
    conflictOpen.set(false);
    void doSave(true);
  };

  const parseLooseVersion = (version?: string | null): number[] | null => {
    const m = /(\d+)\.(\d+)\.(\d+)/.exec(version ?? "");
    return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
  };
  const compareVersions = (a: number[], b: number[]): number => {
    for (let i = 0; i < 3; i++) {
      if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) - (b[i] ?? 0);
    }
    return 0;
  };
  const fieldUnsupportedReason = (field: ConfigFieldMeta): string | null => {
    if (field.minWsl) {
      const current = parseLooseVersion(wsl()?.wslVersion);
      const minimum = parseLooseVersion(field.minWsl);
      if (current && minimum && compareVersions(current, minimum) < 0) {
        return t("config.requires_wsl_version", { version: field.minWsl });
      }
    }
    if (field.minWindows) {
      const build = hostStatus()?.windowsBuild;
      if (build && build < field.minWindows) {
        return t("config.requires_windows_build", { build: field.minWindows });
      }
    }
    return null;
  };

  // Live syntax/validation diagnostics for the current source draft (debounced).
  let diagnosticsSeq = 0;
  effect(() => {
    const source = sourceDraft();
    const snap = snapshot();
    const kind = rustKind();
    if (!snap) return;
    const seq = ++diagnosticsSeq;
    const timer = setTimeout(() => {
      try {
        const list = backend.validateConfigSource(kind, source);
        if (seq === diagnosticsSeq) {
          syntaxErrors.set(list.filter((d) => d.severity === "error"));
        }
      } catch {
        // Validation is best-effort; save reports hard errors.
      }
    }, 120);
    return () => clearTimeout(timer);
  });
  void untracked;

  // Register the unsaved-changes guard while this editor is mounted.
  effect(() => {
    setUnsavedGuard({
      isDirty: () => dirty(),
      save: () => doSave(),
    });
    return () => setUnsavedGuard(null);
  });

  const readOnly = () => (snapshot()?.readOnly ?? false) && !unlocked();
  const targetLabel = () =>
    props.target === "wslconfig"
      ? t("config.target_wslconfig")
      : props.target === "wslConf"
        ? t("config.target_wsl_conf")
        : t("config.target_wslc_settings");

  return (
    <View class="gap-3">
      <View class="flex-row items-center justify-between gap-3 flex-wrap">
        <View class="flex-row items-center gap-2">
          <Tabs
            value={mode()}
            onChange={({ value }) => {
              if (value === "source") fieldError.set(null);
              mode.set(value as "form" | "source");
            }}
          >
            <TabsList overflow="scroll">
              <TabsTrigger value="form">{t("config.mode_form")}</TabsTrigger>
              <TabsTrigger value="source">{t("config.mode_source")}</TabsTrigger>
            </TabsList>
          </Tabs>
          <If when={dirty()}>
            <Text class="text-[11px] text-warning">{t("config.unsaved_badge")}</Text>
          </If>
          <If when={snapshot()?.readOnly && !unlocked()}>
            <Text class="text-[11px] text-muted-foreground">{t("common.read_only")}</Text>
          </If>
        </View>
        <View class="flex-row items-center gap-2">
          <Button variant="outline" size="sm" loading={loading()} onPress={() => guardAction(() => void load())}>
            <Text>{t("common.refresh")}</Text>
          </Button>
          <Button variant="outline" size="sm" onPress={() => void openBackups()}>
            <Text>{t("config.backups")}</Text>
          </Button>
          <If when={!isGuest()}>
            <Button variant="outline" size="sm" onPress={() => resetConfirm.set(true)}>
              <Text>{t("common.reset")}</Text>
            </Button>
          </If>
          <Button
            variant="default"
            size="sm"
            loading={saving()}
            disabled={readOnly() || !snapshot()}
            onPress={() => void doSave()}
          >
            <Text>{t("common.save")}</Text>
          </Button>
        </View>
      </View>

      <If when={loadError()}>
        <Alert variant="destructive" icon="triangle-alert">
          <AlertTitle>
            <Text class="text-sm font-medium">{loadError() ?? ""}</Text>
          </AlertTitle>
          <AlertAction>
            <Button variant="outline" size="xs" onPress={() => void load()}>
              <Text>{t("common.retry")}</Text>
            </Button>
          </AlertAction>
        </Alert>
      </If>

      <If when={snapshot()?.readOnly && !unlocked()}>
        <Alert variant="info" icon="info">
          <AlertTitle>
            <Text class="text-sm font-medium">{t("config.managed_readonly")}</Text>
          </AlertTitle>
          <AlertAction>
            <Button variant="outline" size="xs" onPress={() => unlocked.set(true)}>
              <Text>{t("config.unlock_managed")}</Text>
            </Button>
          </AlertAction>
        </Alert>
      </If>

      <If when={fieldError()}>
        <Alert variant="destructive" icon="triangle-alert">
          <AlertTitle>
            <Text class="text-sm font-medium">{fieldError() ?? ""}</Text>
          </AlertTitle>
        </Alert>
      </If>

      <If when={restartScope() && restartScope() !== "none"}>
        <Alert variant="success" icon="circle-check">
          <AlertTitle>
            <Text class="text-sm font-medium">
              {restartScope() === "wslShutdown"
                ? t("config.restart_wsl_banner")
                : restartScope() === "distroStop"
                  ? t("config.restart_distro_banner")
                  : t("config.restart_session_banner")}
            </Text>
          </AlertTitle>
        </Alert>
      </If>

      <If when={loading() && !snapshot()}>
        <View class="rounded-xl border border-border bg-card p-4">
          <Text class="text-sm text-muted-foreground">{t("common.loading")}</Text>
        </View>
      </If>
      {/* Show the loaded target explicitly so switching targets is obvious once loading finishes. */}
      <If when={snapshot() && !loading()}>
        <View class="flex-row items-center gap-2">
          <Text class="text-[11px] text-muted-foreground">{t("config.loaded_target")}</Text>
          <Text class="text-[11px] font-mono text-foreground">{snapshot()?.path ?? targetLabel()}</Text>
        </View>
      </If>

      <If when={snapshot() && mode() === "form"}>
        <View class="gap-3">
          <View class="flex-row items-center gap-2 flex-wrap">
            <View class="min-w-[200px] flex-1">
              <Input
                size="sm"
                value={fieldSearch()}
                placeholder={t("config.search_fields")}
                accessibilityLabel={t("config.search_fields")}
                cleanable
                onChange={({ value }) => fieldSearch.set(value)}
              />
            </View>
            <Checkbox
              checked={onlyCustomized()}
              accessibilityLabel={t("config.only_customized")}
              onChange={({ checked }) => onlyCustomized.set(checked)}
            >
              <Text class="text-xs text-foreground">{t("config.only_customized")}</Text>
            </Checkbox>
            <Checkbox
              checked={showAdvanced()}
              accessibilityLabel={t("common.advanced")}
              onChange={({ checked }) => showAdvanced.set(checked)}
            >
              <Text class="text-xs text-foreground">{t("common.advanced")}</Text>
            </Checkbox>
          </View>

          <Each of={fieldsByGroup()} key={(g) => g.group}>
            {(group) => (
              <View class="rounded-xl border border-border bg-card p-4 gap-3">
                <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={3}>
                  {groupLabel(group().group)}
                </Text>
                <View class="gap-3">
                  <Each of={group().fields} key={(f) => f.key}>
                    {(field) => (
                      <View class="flex-row items-center justify-between gap-4">
                        <View class="gap-0.5 min-w-0 flex-1">
                          <Text class="text-xs font-mono text-foreground">{field().key}</Text>
                          <If when={field().experimental || field().advanced}>
                            <Text class="text-[11px] text-warning">
                              {field().experimental ? t("common.experimental") : t("common.advanced")}
                            </Text>
                          </If>
                          <If when={fieldUnsupportedReason(field())}>
                            <Text class="text-[11px] text-destructive">
                              {fieldUnsupportedReason(field()) ?? ""}
                            </Text>
                          </If>
                        </View>
                        <View class="w-64 shrink-0">
                          <If
                            when={field().kind === "boolean"}
                            else={
                              <If
                                when={field().kind === "choice"}
                                else={
                                  <Input
                                    size="sm"
                                    value={fieldValue(field())}
                                    placeholder={field().defaultValue ?? ""}
                                    disabled={readOnly() || !!fieldUnsupportedReason(field())}
                                    accessibilityLabel={field().key}
                                    onChange={({ value }) => setField(field().key, value)}
                                  />
                                }
                              >
                                <Select
                                  size="sm"
                                  disabled={readOnly() || !!fieldUnsupportedReason(field())}
                                  items={field().choices.map((c) => ({ value: c, title: c }))}
                                  value={fieldValue(field()) || null}
                                  accessibilityLabel={field().key}
                                  onChange={({ value }) => {
                                    if (value !== null) setField(field().key, value);
                                  }}
                                />
                              </If>
                            }
                          >
                            <View class="flex-row justify-end">
                              <Switch
                                checked={fieldValue(field()).toLowerCase() === "true"}
                                disabled={readOnly() || !!fieldUnsupportedReason(field())}
                                accessibilityLabel={field().key}
                                onChange={({ checked }) => setField(field().key, checked ? "true" : "false")}
                              />
                            </View>
                          </If>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            )}
          </Each>
          <If when={fieldsByGroup().length === 0}>
            <EmptyState icon="fileText" title={t("common.no_results")} />
          </If>
        </View>
      </If>

      <If when={snapshot() && mode() === "source"}>
        <View class="gap-2">
          <View class="rounded-lg border border-border bg-surface-sunken p-1">
            <Textarea
              value={sourceDraft()}
              disabled={readOnly()}
              accessibilityLabel={targetLabel()}
              class="font-mono min-h-[280px] max-h-[480px]"
              onChange={({ value }) => {
                fieldError.set(null);
                sourceDraft.set(value);
                markDirty();
              }}
            />
          </View>
          <Each of={syntaxErrors()} key={(d, i) => `${d.line}:${d.column}:${i}`}>
            {(diag) => (
              <Text class="text-xs text-destructive font-mono">
                {t("config.syntax_error", {
                  line: diag().line,
                  col: diag().column,
                  message: diag().message,
                })}
              </Text>
            )}
          </Each>
        </View>
      </If>

      {/* Backups drawer */}
      <DetailSheet
        open={backupOpen()}
        onOpenChange={(o) => backupOpen.set(o)}
        title={t("config.backups")}
        description={targetLabel()}
      >
        <If
          when={backups().length > 0}
          else={
            <View class="py-8 items-center">
              <Text class="text-sm text-muted-foreground">{t("config.backups_empty")}</Text>
            </View>
          }
        >
          <Scroll class="flex-1 min-h-0" contentClass="gap-2">
            <Each of={backups().slice(0, 5)} key={(b) => b.id}>
              {(backup) => (
                <View class="rounded-lg border border-border bg-card p-3 gap-2">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-xs font-mono text-foreground truncate">{backup().id}</Text>
                    <Text class="text-xs text-muted-foreground">{formatBytes(backup().bytes)}</Text>
                  </View>
                  <Text class="text-[11px] text-muted-foreground">{formatTime(backup().createdAt)}</Text>
                  <View class="flex-row items-center gap-2">
                    <Button
                      variant="outline"
                      size="xs"
                      onPress={() => guardAction(() => void loadBackupIntoDraft(backup().id))}
                    >
                      <Text>{t("config.backup_load")}</Text>
                    </Button>
                    <Button
                      variant="secondary"
                      size="xs"
                      onPress={() => guardAction(() => restoreConfirm.set(backup()))}
                    >
                      <Text>{t("config.backup_restore")}</Text>
                    </Button>
                  </View>
                </View>
              )}
            </Each>
          </Scroll>
        </If>
      </DetailSheet>

      {/* Conflict dialog */}
      <Dialog open={conflictOpen()} onOpenChange={({ open }) => conflictOpen.set(open)}>
        <DialogContent class="w-[480px]">
          <DialogHeader>
            <DialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("config.conflict_title")}</Text>
            </DialogTitle>
            <DialogDescription>
              <Text class="text-sm text-muted-foreground">{t("config.conflict_desc")}</Text>
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onPress={() => void reloadFromConflict()}>
              <Text>{t("config.conflict_reload")}</Text>
            </Button>
            <Button variant="outline" onPress={viewConflictDiff}>
              <Text>{t("config.conflict_view_diff")}</Text>
            </Button>
            <Button variant="destructive" onPress={overwriteConflict}>
              <Text>{t("config.conflict_overwrite")}</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Diff dialog */}
      <Dialog open={diffOpen()} onOpenChange={({ open }) => diffOpen.set(open)}>
        <DialogContent class="w-[640px]">
          <DialogHeader>
            <DialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("config.conflict_view_diff")}</Text>
            </DialogTitle>
          </DialogHeader>
          <DiffBlock before={diffBefore()} after={diffAfter()} />
          <DialogFooter>
            <Button variant="outline" onPress={() => diffOpen.set(false)}>
              <Text>{t("common.close")}</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <ConfirmDialog
        open={resetConfirm()}
        onOpenChange={resetConfirm.set}
        title={t("config.reset_confirm_title")}
        description={t("config.reset_confirm_desc")}
        confirmLabel={t("common.reset")}
        danger
        onConfirm={() => {
          resetConfirm.set(false);
          void resetConfig();
        }}
      />

      <ConfirmDialog
        open={restoreConfirm() !== null}
        onOpenChange={(open) => {
          if (!open) restoreConfirm.set(null);
        }}
        title={t("config.backup_restore")}
        description={t("config.backup_restore_confirm_desc", {
          id: restoreConfirm()?.id ?? "",
        })}
        confirmLabel={t("config.backup_restore")}
        danger
        loading={saving()}
        onConfirm={() => {
          const backup = restoreConfirm();
          restoreConfirm.set(null);
          if (backup) void restoreBackup(backup.id);
        }}
      />

      {/* Approval dialog */}
      <Dialog
        open={!!approvalDialog()}
        onOpenChange={({ open }) => {
          if (!open) {
            approvalDialog.set(null);
            clearPendingUnsaved();
          }
        }}
      >
        <DialogContent class="w-[460px]">
          <DialogHeader>
            <DialogTitle>
              <Text class="text-base font-semibold text-foreground">{approvalDialog()?.title ?? ""}</Text>
            </DialogTitle>
          </DialogHeader>
          <DialogBody>
            <DialogDescription>
              <Text class="text-sm text-muted-foreground">{approvalDialog()?.description ?? ""}</Text>
            </DialogDescription>
          </DialogBody>
          <DialogFooter>
            <Button
              variant="outline"
              onPress={() => {
                approvalDialog.set(null);
                clearPendingUnsaved();
              }}
            >
              <Text>{t("common.cancel")}</Text>
            </Button>
            <Button variant="default" onPress={confirmApproval}>
              <Text>{t("common.continue")}</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}
