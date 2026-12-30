// Tasks page: active queue, history (last 50), task log drawer, error details, and command log tab.
import { computed, effect, linkedSignal, Scroll, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import {
  Button,
  DataTable,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Progress,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "nsh-ui";
import type { CommandLogOutput, CommandLogSummary, TaskRecord } from "wsldesktop-native";
import type { DataTableColumn } from "nsh-ui";
import { AppIcon } from "../ui/AppIcon";
import { PageHeader, PageSection, EmptyState } from "../ui/Layout";
import { Toolbar } from "../ui/Toolbar";
import { CodeBlock, copyToClipboard, DetailSheet, KeyValueList } from "../ui/Detail";
import { StatusBadge, taskKindLabel, taskStateLabel, taskStateTone } from "../ui/StatusBadge";
import { activeTasks, backend, commandLog, tasks } from "../store/appStore";
import { formatDuration, formatTime } from "../lib/format";
import { toastError, toastInfo } from "../ui/Toast";
import { DialogBody } from "../ui/Form";
import { taskProgressPercent } from "./Overview";

/** Props for {@link TasksPage}. */
export interface TasksPageProps {
  initialTab?: "active" | "commands";
}

/** Tasks & logs page. */
export function TasksPage(props: TasksPageProps) {
  const tab = linkedSignal<"active" | "commands">(() => props.initialTab ?? "active");
  const logTaskId = signal<number | null>(null);
  const logLines = signal<string[]>([]);
  const logLoading = signal(false);
  const errorTask = signal<TaskRecord | null>(null);
  const cmdQuery = signal("");
  const cmdFailedOnly = signal(false);
  const selectedCmd = signal<CommandLogSummary | null>(null);
  const cmdOutput = signal<CommandLogOutput | null>(null);
  const cmdOutputLoading = signal(false);
  const clearConfirm = signal(false);
  let cmdOutputSeq = 0;

  const closeCommand = () => {
    cmdOutputSeq += 1;
    selectedCmd.set(null);
    cmdOutput.set(null);
    cmdOutputLoading.set(false);
  };

  const openCommand = async (row: CommandLogSummary) => {
    const seq = ++cmdOutputSeq;
    selectedCmd.set(row);
    cmdOutput.set(null);
    cmdOutputLoading.set(true);
    try {
      const out = await backend.commandLogOutput(row.id);
      if (seq === cmdOutputSeq) cmdOutput.set(out);
    } catch (err) {
      if (seq === cmdOutputSeq) {
        cmdOutput.set(null);
        toastError(t("common.error"), err);
      }
    } finally {
      if (seq === cmdOutputSeq) cmdOutputLoading.set(false);
    }
  };

  // Pull a fresh backend snapshot when the page mounts so history is never stale.
  effect(() => {
    let disposed = false;
    void backend.tasks().then((list) => {
      if (!disposed) tasks.set(list);
    }).catch(() => { });
    void backend.commandLog().then((list) => {
      if (!disposed) commandLog.set(list);
    }).catch(() => { });
    return () => { disposed = true; };
  });

  const active = computed(() => activeTasks());
  const logTaskRecord = computed<TaskRecord | null>(() => {
    const id = logTaskId();
    return id === null ? null : tasks().find((x) => x.id === id) ?? null;
  });
  const history = computed(() =>
    [...tasks()]
      .filter((x) => x.state === "succeeded" || x.state === "failed" || x.state === "cancelled")
      .sort((a, b) => (b.finishedAt ?? b.createdAt) - (a.finishedAt ?? a.createdAt))
      .slice(0, 50),
  );

  const loadLog = async (id: number, quiet = false) => {
    if (!quiet) {
      logLoading.set(true);
      logLines.set([]);
    }
    try {
      const lines = await backend.taskLog(id);
      // Only apply if the drawer is still showing the same task.
      if (logTaskId() === id) logLines.set(lines);
    } catch (err) {
      if (!quiet) toastError(t("common.error"), err);
    } finally {
      if (!quiet) logLoading.set(false);
    }
  };

  let lastLogSignature = "";

  const openLog = async (id: number) => {
    lastLogSignature = "";
    logTaskId.set(id);
    await loadLog(id);
  };

  // Live-refresh the open task log while the referenced task changes (state/progress/outcome).
  effect(() => {
    const id = logTaskId();
    if (id === null) return;
    const task = tasks().find((x) => x.id === id);
    if (!task) return;
    const signature = `${task.state}|${task.progress.kind}|${task.progress.transferredBytes ?? ""}|${task.progress.completed ?? ""}|${task.finishedAt ?? ""}|${task.error ?? ""}`;
    // Refetch only when the observable task progress actually changes.
    if (signature !== lastLogSignature) {
      lastLogSignature = signature;
      void loadLog(id, true);
    }
  });

  const cancelTask = async (id: number) => {
    try {
      await backend.cancelTask(id);
      toastInfo(t("tasks.cancel_task"));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const clearHistory = async () => {
    try {
      await backend.clearTaskHistory();
      clearConfirm.set(false);
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const filteredCommands = computed<CommandLogSummary[]>(() => {
    const q = cmdQuery().trim().toLowerCase();
    const failedOnly = cmdFailedOnly();
    return commandLog().filter((e) => {
      if (failedOnly && !e.failed) return false;
      if (!q) return true;
      return (
        e.program.toLowerCase().includes(q) ||
        e.args.some((a) => a.toLowerCase().includes(q)) ||
        e.summary.toLowerCase().includes(q) ||
        e.engine.toLowerCase().includes(q)
      );
    });
  });

  const historyColumns = (): DataTableColumn[] => [
    {
      key: "kind",
      title: t("tasks.col_task"),
      width: 180,
      renderCell: (cell) => {
        const row = history()[cell.row];
        return <Text class="text-xs text-foreground">{row ? taskKindLabel(row.kind) : ""}</Text>;
      },
    },
    { key: "target", title: t("tasks.col_target"), width: 160 },
    {
      key: "state",
      title: t("tasks.col_state"),
      width: 110,
      renderCell: (cell) => {
        const row = history()[cell.row];
        if (!row) return null;
        return <StatusBadge label={taskStateLabel(row.state)} tone={taskStateTone(row.state)} />;
      },
    },
    {
      key: "startedAt",
      title: t("tasks.col_started"),
      width: 160,
      renderCell: (cell) => {
        const row = history()[cell.row];
        return <Text class="text-xs text-muted-foreground tabular-nums">{formatTime(row?.startedAt ?? row?.createdAt)}</Text>;
      },
    },
    {
      key: "finishedAt",
      title: t("tasks.col_duration"),
      width: 100,
      renderCell: (cell) => {
        const row = history()[cell.row];
        if (!row) return null;
        const start = row.startedAt ?? row.createdAt;
        const end = row.finishedAt ?? start;
        return <Text class="text-xs text-muted-foreground tabular-nums">{formatDuration(end - start)}</Text>;
      },
    },
    { key: "outcome", title: t("tasks.col_outcome"), width: 200, grow: 1 },
    {
      key: "actions",
      title: t("common.actions"),
      width: 140,
      selectable: false,
      renderCell: (cell) => {
        const row = history()[cell.row];
        if (!row) return null;
        return (
          <View class="flex-row items-center gap-1">
            <Button variant="ghost" size="xs" onPress={() => void openLog(row.id)}>
              <Text class="text-xs">{t("common.view_logs")}</Text>
            </Button>
            <If when={row.error}>
              <Button variant="ghost" size="xs" onPress={() => errorTask.set(row)}>
                <Text class="text-xs text-destructive">{t("common.details")}</Text>
              </Button>
            </If>
          </View>
        );
      },
    },
  ];

  const commandColumns = (): DataTableColumn[] => [
    {
      key: "program",
      title: t("tasks.col_program"),
      width: 180,
      renderCell: (cell) => {
        const row = filteredCommands()[cell.row];
        return (
          <Text class="text-xs font-mono text-foreground truncate">
            {row ? `${row.program} ${row.args.join(" ")}` : ""}
          </Text>
        );
      },
    },
    {
      key: "engine",
      title: t("common.type"),
      width: 90,
    },
    {
      key: "exitCode",
      title: t("tasks.col_exit"),
      width: 70,
      renderCell: (cell) => {
        const row = filteredCommands()[cell.row];
        if (!row) return null;
        return (
          <Text class={`text-xs font-mono tabular-nums ${row.failed ? "text-destructive" : "text-success"}`}>
            {row.exitCode === null || row.exitCode === undefined ? "—" : String(row.exitCode)}
          </Text>
        );
      },
    },
    {
      key: "origin",
      title: t("tasks.col_origin"),
      width: 100,
      renderCell: (cell) => {
        const row = filteredCommands()[cell.row];
        return (
          <Text class="text-xs text-muted-foreground">
            {row?.origin === "probe" ? t("tasks.origin_probe") : t("tasks.origin_user")}
          </Text>
        );
      },
    },
    {
      key: "durationMs",
      title: t("tasks.col_duration"),
      width: 90,
      renderCell: (cell) => {
        const row = filteredCommands()[cell.row];
        return <Text class="text-xs text-muted-foreground tabular-nums">{formatDuration(row?.durationMs ?? 0)}</Text>;
      },
    },
    {
      key: "timestamp",
      title: t("common.created"),
      width: 160,
      renderCell: (cell) => {
        const row = filteredCommands()[cell.row];
        return <Text class="text-xs text-muted-foreground tabular-nums">{formatTime(row?.timestamp ?? 0)}</Text>;
      },
    },
  ];

  return (
    <View class="flex-1 min-h-0">
      <View class="p-6 pb-3">
        <PageHeader
          title={t("tasks.title")}
          description={t("tasks.description")}
          actions={
            <Button variant="outline" size="sm" disabled={history().length === 0} onPress={() => clearConfirm.set(true)}>
              <View class="flex-row items-center gap-1.5">
                <AppIcon name="trash" size={14} />
                <Text>{t("tasks.clear_history")}</Text>
              </View>
            </Button>
          }
        />
      </View>
      <View class="flex-1 min-h-0 px-6 pb-6">
        <Tabs class="flex-1 min-h-0" value={tab()} onChange={({ value }) => tab.set(value as "active" | "commands")}>
          <TabsList variant="line" overflow="scroll">
            <TabsTrigger value="active" count={String(active().length)}>
              {t("tasks.tab_active")}
            </TabsTrigger>
            <TabsTrigger value="commands" count={String(commandLog().length)}>
              {t("tasks.tab_commands")}
            </TabsTrigger>
          </TabsList>
          <TabsContent value="active" class="flex-1 min-h-0">
            <Scroll class="flex-1 min-h-0" contentClass="gap-5 pt-4 pb-2">
              <View class="gap-5">
                <PageSection title={t("tasks.active_heading")}>
                  <If
                    when={active().length > 0}
                    else={<Text class="text-xs text-muted-foreground">{t("tasks.empty_active")}</Text>}
                  >
                    <View class="gap-2">
                      <Each of={active()} key={(task) => task.id}>
                        {(task) => (
                          <View class="rounded-xl border border-border bg-card p-4 gap-2">
                            <View class="flex-row items-center justify-between gap-3">
                              <View class="flex-row items-center gap-2 min-w-0 flex-1">
                                <Text class="text-sm font-medium text-foreground">{taskKindLabel(task().kind)}</Text>
                                <Text class="text-xs text-muted-foreground truncate">{task().target}</Text>
                                <If when={task().cancellation === "nonInterruptible"}>
                                  <StatusBadge label={t("tasks.non_interruptible")} tone="warning" />
                                </If>
                              </View>
                              <View class="flex-row items-center gap-2">
                                <StatusBadge label={taskStateLabel(task().state)} tone={taskStateTone(task().state)} />
                                <Button
                                  variant="ghost"
                                  size="xs"
                                  disabled={task().cancellation === "nonInterruptible" || task().state === "cancelling"}
                                  onPress={() => void cancelTask(task().id)}
                                >
                                  <Text>{t("tasks.cancel_task")}</Text>
                                </Button>
                                <Button variant="ghost" size="xs" onPress={() => void openLog(task().id)}>
                                  <Text>{t("common.view_logs")}</Text>
                                </Button>
                              </View>
                            </View>
                            <Progress
                              value={taskProgressPercent(task().progress)}
                              indeterminate={task().progress.kind === "indeterminate"}
                              trackClass="h-1.5 bg-muted"
                              indicatorClass="bg-primary"
                            />
                            <If when={task().progress.kind === "layers" && task().progress.layers.length > 0}>
                              <Scroll class="max-h-[120px]" contentClass="gap-1">
                                <Each of={task().progress.layers} key={(l) => l.id}>
                                  {(layer) => (
                                    <View class="flex-row items-center justify-between">
                                      <Text class="text-[11px] font-mono text-muted-foreground truncate">{layer().id}</Text>
                                      <Text class="text-[11px] text-muted-foreground">{layer().status}</Text>
                                    </View>
                                  )}
                                </Each>
                              </Scroll>
                            </If>
                            <If when={task().error}>
                              <Text class="text-xs text-destructive">{task().error ?? ""}</Text>
                            </If>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                </PageSection>

                <PageSection title={t("tasks.history_heading")}>
                  <If
                    when={history().length > 0}
                    else={<Text class="text-xs text-muted-foreground">{t("tasks.empty_history")}</Text>}
                  >
                    <DataTable
                      columns={historyColumns()}
                      data={history()}
                      rowSelectable={false}
                      columnSelectable={false}
                      rowHeight={38}
                      style={{ height: Math.min(420, 38 + history().length * 38) }}
                      accessibilityLabel={t("tasks.history_heading")}
                    />
                  </If>
                </PageSection>
              </View>
            </Scroll>
          </TabsContent>

          <TabsContent value="commands" class="flex-1 min-h-0">
            <Scroll class="flex-1 min-h-0" contentClass="gap-3 pt-4 pb-2">
              <View class="gap-3">
                <Toolbar
                  searchValue={cmdQuery()}
                  searchPlaceholder={t("tasks.commands_search")}
                  onSearchChange={(v) => cmdQuery.set(v)}
                  actions={
                    <Button
                      variant={cmdFailedOnly() ? "default" : "outline"}
                      size="sm"
                      onPress={() => cmdFailedOnly.set(!cmdFailedOnly())}
                    >
                      <Text>{t("tasks.commands_failed_only")}</Text>
                    </Button>
                  }
                />
                <If
                  when={filteredCommands().length > 0}
                  else={<EmptyState icon="terminal" title={t("tasks.empty_commands")} />}
                >
                  <DataTable
                    columns={commandColumns()}
                    data={filteredCommands()}
                    rowSelectable={false}
                    columnSelectable={false}
                    rowHeight={34}
                    style={{ height: Math.min(420, 36 + filteredCommands().length * 34) }}
                    accessibilityLabel={t("tasks.tab_commands")}
                    onRowPress={(e) => {
                      const row = filteredCommands()[e.row];
                      if (row) void openCommand(row);
                    }}
                  />
                </If>
              </View>
            </Scroll>
          </TabsContent>
        </Tabs>
      </View>

      {/* Task log drawer */}
      <DetailSheet
        open={logTaskId() !== null}
        onOpenChange={(o) => {
          if (!o) logTaskId.set(null);
        }}
        title={t("tasks.log_drawer_title")}
        description={logTaskRecord() ? `${taskKindLabel(logTaskRecord()!.kind)} · ${logTaskRecord()!.target}` : ""}
        widthClass="w-[480px] max-w-none"
        testID="task-log-body"
      >
        <View class="flex-1 min-h-0 flex-col gap-3">
          <View class="flex-row items-center justify-between gap-2 shrink-0">
            <View class="flex-row items-center gap-2 min-w-0">
              <Text class="text-xs font-mono text-muted-foreground">
                {logTaskId() !== null ? `#${logTaskId()}` : ""}
              </Text>
              <If when={logTaskRecord()}>
                <StatusBadge
                  label={taskStateLabel(logTaskRecord()!.state)}
                  tone={taskStateTone(logTaskRecord()!.state)}
                />
              </If>
              <Text class="text-xs text-muted-foreground tabular-nums">
                {t("tasks.log_line_count", { count: logLines().length })}
              </Text>
            </View>
            <View class="flex-row items-center gap-1">
              <Button
                variant="ghost"
                size="xs"
                loading={logLoading()}
                onPress={() => {
                  const id = logTaskId();
                  if (id !== null) void loadLog(id);
                }}
              >
                <Text class="text-xs">{t("common.refresh")}</Text>
              </Button>
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={t("common.copy")}
                disabled={logLines().length === 0}
                onPress={() => void copyToClipboard(logLines().join("\n"))}
              >
                <AppIcon name="copy" size={14} />
              </Button>
            </View>
          </View>
          <If
            when={!logLoading()}
            else={
              <View class="flex-1 min-h-0 items-center justify-center">
                <Text class="text-sm text-muted-foreground">{t("common.loading")}</Text>
              </View>
            }
          >
            <CodeBlock
              code={logLines().join("\n")}
              copyable={false}
              fill
              emptyText={t("tasks.empty_task_log")}
              testID="task-log-block"
              class="flex-1 min-h-0"
            />
          </If>
        </View>
      </DetailSheet>

      {/* Error details dialog */}
      <Dialog open={errorTask() !== null} onOpenChange={({ open }) => { if (!open) errorTask.set(null); }}>
        <DialogContent class="w-[560px]">
          <DialogHeader>
            <DialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("tasks.error_detail_title")}</Text>
            </DialogTitle>
            <DialogDescription>
              <Text class="text-xs text-muted-foreground">
                {errorTask() ? `${taskKindLabel(errorTask()!.kind)} · ${errorTask()!.target}` : ""}
              </Text>
            </DialogDescription>
          </DialogHeader>
          <DialogBody>
            <CodeBlock code={errorTask()?.error ?? ""} maxHeight={200} />
            <View class="flex-row gap-2">
              <Button
                variant="outline"
                size="sm"
                onPress={() => {
                  if (errorTask()) void openLog(errorTask()!.id);
                  errorTask.set(null);
                }}
              >
                <Text>{t("common.view_logs")}</Text>
              </Button>
            </View>
          </DialogBody>
          <DialogFooter>
            <Button variant="outline" onPress={() => errorTask.set(null)}>
              <Text>{t("common.close")}</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Command details dialog */}
      <Dialog open={selectedCmd() !== null} onOpenChange={({ open }) => { if (!open) closeCommand(); }}>
        <DialogContent class="w-[640px]">
          <DialogHeader>
            <DialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("tasks.command_detail_title")}</Text>
            </DialogTitle>
          </DialogHeader>
          <DialogBody>
            <KeyValueList
              items={[
                { label: t("tasks.col_program"), value: selectedCmd()?.program ?? "—", mono: true },
                { label: t("tasks.command_args"), value: (selectedCmd()?.args ?? []).join(" "), mono: true },
                { label: t("tasks.col_exit"), value: String(selectedCmd()?.exitCode ?? "—"), mono: true },
                { label: t("tasks.col_duration"), value: formatDuration(selectedCmd()?.durationMs ?? 0) },
                { label: t("tasks.command_stdin_bytes"), value: String(selectedCmd()?.stdinBytes ?? 0) },
                { label: t("tasks.col_origin"), value: selectedCmd()?.origin === "probe" ? t("tasks.origin_probe") : t("tasks.origin_user") },
              ]}
            />
            <If
              when={cmdOutputLoading()}
              else={
                <>
                  <If when={cmdOutput()?.stdout}>
                    <CodeBlock title={t("tasks.command_stdout")} code={cmdOutput()?.stdout ?? ""} maxHeight={160} />
                  </If>
                  <If when={cmdOutput()?.stderr}>
                    <CodeBlock title={t("tasks.command_stderr")} code={cmdOutput()?.stderr ?? ""} maxHeight={160} />
                  </If>
                </>
              }
            >
              <Text class="text-xs text-muted-foreground">{t("common.loading")}</Text>
            </If>
          </DialogBody>
          <DialogFooter>
            <Button
              variant="outline"
              onPress={() => {
                const cmd = selectedCmd();
                if (!cmd) return;
                void (async () => {
                  const out = cmdOutput() ?? (await backend.commandLogOutput(cmd.id));
                  const lines = [
                    `program: ${cmd.program}`,
                    `args: ${cmd.args.join(" ")}`,
                    `engine: ${cmd.engine}`,
                    `origin: ${cmd.origin}`,
                    `exitCode: ${cmd.exitCode ?? "—"}`,
                    `durationMs: ${cmd.durationMs}`,
                    `stdinBytes: ${cmd.stdinBytes}`,
                    `stdout:\n${out.stdout}`,
                    `stderr:\n${out.stderr}`,
                  ];
                  await copyToClipboard(lines.join("\n"));
                })().catch((err) => toastError(t("common.error"), err));
              }}
            >
              <Text>{t("common.copy_diagnostics")}</Text>
            </Button>
            <If when={selectedCmd()?.taskId !== null && selectedCmd()?.taskId !== undefined}>
              <Button
                variant="outline"
                onPress={() => {
                  const taskId = selectedCmd()?.taskId;
                  closeCommand();
                  if (taskId !== null && taskId !== undefined) void openLog(taskId);
                }}
              >
                <Text>{t("tasks.locate_task")}</Text>
              </Button>
            </If>
            <Button variant="outline" onPress={() => closeCommand()}>
              <Text>{t("common.close")}</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Clear history confirmation */}
      <Dialog open={clearConfirm()} onOpenChange={({ open }) => clearConfirm.set(open)}>
        <DialogContent class="w-[420px]">
          <DialogHeader>
            <DialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("tasks.clear_history")}</Text>
            </DialogTitle>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onPress={() => clearConfirm.set(false)}>
              <Text>{t("common.cancel")}</Text>
            </Button>
            <Button variant="destructive" onPress={() => void clearHistory()}>
              <Text>{t("common.confirm")}</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}
