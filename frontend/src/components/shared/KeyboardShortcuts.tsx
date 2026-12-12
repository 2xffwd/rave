"use client";

import { Fragment, useMemo } from "react";
import { Dialog } from "radix-ui";
import { AnimatePresence } from "framer-motion";
import { createFadeSlideVariants, createScaleFadeVariants } from "@/lib/motion/variants";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { useUiStore } from "@/stores/useUiStore";
import { useTranslations } from "@/lib/i18n";
import { formatBinding, isMacPlatform } from "@/lib/shortcuts/engine";
import { DEFAULT_SHORTCUT_PRESET, SHORTCUT_GROUPS, resolveBindings } from "@/lib/shortcuts/presets";

function Keys({ binding, mac, then }: { binding: string; mac: boolean; then: string }) {
  const chords = formatBinding(binding, mac);
  return (
    <span className="inline-flex items-center gap-1">
      {chords.map((caps, i) => (
        <Fragment key={i}>
          {i > 0 && <span className="text-xs text-muted-foreground">{then}</span>}
          {caps.map((cap, j) => (
            <kbd
              key={j}
              className="inline-flex min-w-[24px] items-center justify-center rounded-md border border-border bg-muted px-1.5 py-0.5 text-xs font-medium text-muted-foreground"
            >
              {cap}
            </kbd>
          ))}
        </Fragment>
      ))}
    </span>
  );
}

/** The open task's own keys (TaskDetail), the same in every set: shown in the Tasks view. */
const TASK_PANEL_KEYS = [
  ["e", "edit"],
  ["c", "comment"],
  ["a", "assign"],
  ["l", "labels"],
  ["m", "milestone"],
  ["d", "due"],
  ["Esc", "close"],
] as const;

function TaskPanelKeys() {
  const t = useTranslations("shortcuts.taskPanel");
  return (
    <section aria-labelledby="shortcut-group-taskPanel" data-testid="shortcuts-task-panel">
      <h3 id="shortcut-group-taskPanel" className="mb-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
        {t("title")}
      </h3>
      {TASK_PANEL_KEYS.map(([key, action]) => (
        <div key={action} className="flex items-center justify-between gap-3 py-1">
          <span className="max-w-[60%] shrink-0 text-sm text-foreground">{t(action)}</span>
          <kbd className="inline-flex min-w-[24px] items-center justify-center rounded-md border border-border bg-muted px-1.5 py-0.5 text-xs font-medium text-muted-foreground">
            {key}
          </kbd>
        </div>
      ))}
    </section>
  );
}

/** The ? dialog: the keys of the shortcut set in use, grouped like Gmail's list. */
export function KeyboardShortcuts() {
  const t = useTranslations("shortcuts");
  const tc = useTranslations("common");
  const open = useUiStore((s) => s.shortcutsOpen);
  const setOpen = useUiStore((s) => s.setShortcutsOpen);
  const preset = useUiStore((s) => s.shortcutPreset) ?? DEFAULT_SHORTCUT_PRESET;
  const viewMode = useUiStore((s) => s.viewMode);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const overlayMotionProps = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "y"), [effectiveAnimationMode]);
  const contentMotionProps = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);
  const bindings = useMemo(() => resolveBindings(preset), [preset]);
  const mac = useMemo(() => isMacPlatform(), []);
  const groups = SHORTCUT_GROUPS.map((g) => ({ ...g, actions: g.actions.filter((a) => bindings[a]?.length) })).filter(
    (g) => g.actions.length > 0,
  );

  const changeSet = () => {
    const ui = useUiStore.getState();
    setOpen(false);
    ui.setViewMode("settings");
    ui.setSettingsTab("reading");
  };

  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Dialog.Portal forceMount>
        <AnimatePresence>
          {open ? (
            <>
              <Dialog.Overlay asChild>
                <AnimatedDiv
                  data-testid="keyboard-shortcuts-overlay-transition"
                  variants={overlayMotionProps}
                  initial="initial"
                  animate="animate"
                  exit="exit"
                  className="fixed inset-0 z-50 bg-black/40"
                />
              </Dialog.Overlay>
              <Dialog.Content asChild>
                <AnimatedDiv
                  data-testid="keyboard-shortcuts-content-transition"
                  variants={contentMotionProps}
                  initial="initial"
                  animate="animate"
                  exit="exit"
                  className="fixed left-1/2 top-1/2 z-50 flex max-h-[85vh] w-[calc(100%-2rem)] max-w-3xl -translate-x-1/2 -translate-y-1/2 flex-col rounded-xl border border-border bg-background p-6 shadow-2xl"
                >
                  <div className="mb-4 flex flex-wrap items-baseline justify-between gap-2">
                    <Dialog.Title className="text-lg font-semibold">{t("title")}</Dialog.Title>
                    <div className="flex items-center gap-2 text-sm text-muted-foreground">
                      <span data-testid="shortcut-set-name">{t("activeSet", { name: t(`presets.${preset}`) })}</span>
                      <button type="button" onClick={changeSet} className="text-primary underline-offset-2 hover:underline">
                        {t("changeSet")}
                      </button>
                    </div>
                  </div>
                  <Dialog.Description className="sr-only">{t("description")}</Dialog.Description>
                  <div className="-mx-2 min-h-0 flex-1 overflow-y-auto px-2">
                    {preset === "off" ? (
                      <div className="space-y-2 py-4 text-sm">
                        <p className="font-medium">{t("offTitle")}</p>
                        <p className="text-muted-foreground">{t("offHint")}</p>
                      </div>
                    ) : (
                      <div className="grid gap-x-8 gap-y-5 sm:grid-cols-2">
                        {groups.map((g) => (
                          <section key={g.id} aria-labelledby={`shortcut-group-${g.id}`}>
                            <h3
                              id={`shortcut-group-${g.id}`}
                              className="mb-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground"
                            >
                              {t(`groups.${g.id}`)}
                            </h3>
                            {g.actions.map((action) => (
                              <div key={action} data-shortcut-action={action} className="flex items-center justify-between gap-3 py-1">
                                {/* The keys wrap before the name does: with three
                                    alternatives (Delete) the name was squeezed
                                    onto three lines. */}
                                <span className="max-w-[60%] shrink-0 text-sm text-foreground">{t(`actions.${action}`)}</span>
                                <span className="flex min-w-0 flex-wrap items-center justify-end gap-1">
                                  {(bindings[action] ?? []).map((b, i) => (
                                    <Fragment key={b}>
                                      {i > 0 && <span className="px-0.5 text-xs text-muted-foreground">{t("or")}</span>}
                                      <Keys binding={b} mac={mac} then={t("then")} />
                                    </Fragment>
                                  ))}
                                </span>
                              </div>
                            ))}
                          </section>
                        ))}
                        {viewMode === "tasks" && <TaskPanelKeys />}
                      </div>
                    )}
                  </div>
                  <Dialog.Close asChild>
                    <button className="mt-4 w-full shrink-0 rounded-lg bg-accent py-2 text-sm text-accent-foreground hover:bg-accent/80">
                      {tc("close")}
                    </button>
                  </Dialog.Close>
                </AnimatedDiv>
              </Dialog.Content>
            </>
          ) : null}
        </AnimatePresence>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
