"use client";

import { descriptionToPlain } from "./EventDescription";
import { useState, useCallback, useEffect, useMemo } from "react";
import { AnimatePresence } from "framer-motion";
import { X, Plus, MapPin, AlignLeft, Link, Users, Bell, Repeat } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useUiStore } from "@/stores/useUiStore";
import { useCalDavAccounts } from "@/hooks/useCalDavAccounts";
import { useGraphCalendars } from "@/hooks/useGraphCalendars";
import { useGoogleCalendars,
  useCreateEvent,
  useUpdateEvent,
  useCalendarEvent,
} from "@/hooks/useCalendar";
import { getEventColorClasses, isRecurringEvent, shiftEnd, toLocalInput,
  EVENT_COLORS,
  REMINDER_OPTIONS,
  formatDateTimeLocal,
} from "./calendarUtils";
import { createScaleFadeVariants } from "@/lib/motion/variants";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { cn } from "@/lib/utils";
import { toast } from "sonner";
import { DateTimeField } from "./DateTimeField";
import { EventWindow } from "./EventWindow";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useTranslations } from "@/lib/i18n";
import { sameRule } from "@/lib/recurrence";
import type { RecurrenceScope, UpdateEventRequest } from "@/types/calendar";
import { RepeatField } from "./RepeatField";
import { RecurringScope } from "./RecurringScope";
const TARGET_KEY = "rav-calendar-target";
const browserTimeZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;

/** Which optional fields are currently visible. */
type OptionalFields = {
  location: boolean;
  description: boolean;
  meetingUrl: boolean;
  attendees: boolean;
  reminder: boolean;
  repeat: boolean;
};

/** All editable form fields in one object to allow a single setState call. */
type FormState = {
  title: string;
  description: string;
  location: string;
  startTime: string;
  endTime: string;
  allDay: boolean;
  meetingUrl: string;
  color: string;
  reminderMinutes: number | null;
  attendees: string;
  /** The repeat rule (RRULE value), "" for none. */
  rule: string;
  /** Why the repeat settings cannot be saved, or null. */
  ruleProblem: string | null;
  visible: OptionalFields;
};

const OPTIONAL_FIELD_DEFAULTS: OptionalFields = {
  location: false,
  description: false,
  meetingUrl: false,
  attendees: false,
  reminder: false,
  repeat: false,
};

const FORM_DEFAULTS: FormState = {
  title: "",
  description: "",
  location: "",
  startTime: "",
  endTime: "",
  allDay: false,
  meetingUrl: "",
  color: "blue",
  reminderMinutes: null,
  attendees: "",
  rule: "",
  ruleProblem: null,
  visible: OPTIONAL_FIELD_DEFAULTS,
};

/** The form's start (`YYYY-MM-DDTHH:MM` or `YYYY-MM-DD`) as a local date. */
function formStart(value: string): Date {
  const m = value.match(/^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2}))?/);
  if (!m) return new Date(NaN);
  return new Date(+m[1], +m[2] - 1, +m[3], m[4] ? +m[4] : 0, m[5] ? +m[5] : 0);
}

/** A reminder's lead time: "15 minutes", "1 hour", "1 day". */
function reminderDuration(minutes: number, tt: ReturnType<typeof useTranslations<"time">>): string {
  if (minutes % 1440 === 0) return tt("days", { count: minutes / 1440 });
  if (minutes % 60 === 0) return tt("hours", { count: minutes / 60 });
  return tt("minutes", { count: minutes });
}

export function EventForm() {
  const t = useTranslations("calendar");
  const tf = useTranslations("calendar.form");
  const tc = useTranslations("common");
  const tt = useTranslations("time");
  const showEventForm = useCalendarStore((s) => s.showEventForm);
  const isMobile = useIsMobile();
  const editingEventId = useCalendarStore((s) => s.editingEventId);
  const closeEventForm = useCalendarStore((s) => s.closeEventForm);
  const selectedDate = useCalendarStore((s) => s.selectedDate);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const fieldMotionProps = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);

  const { data: editingEvent } = useCalendarEvent(editingEventId);
  const createEvent = useCreateEvent();
  const updateEvent = useUpdateEvent();

  const isEditing = !!editingEventId;
  const isPending = createEvent.isPending || updateEvent.isPending;

  const [form, setForm] = useState<FormState>(FORM_DEFAULTS);
  // Which calendar a new event goes into: "" (Rav), "<account>|<calendar id>"
  // (Google), "caldav:<calendar>" or "graph:<calendar>" (Outlook / Microsoft 365).
  const [target, setTarget] = useState<string>(() => {
    try {
      return localStorage.getItem(TARGET_KEY) ?? "";
    } catch {
      return "";
    }
  });
  const { data: google } = useGoogleCalendars();
  const { data: caldav } = useCalDavAccounts();
  const { data: graph } = useGraphCalendars();
  const writableCalendars = useMemo(
    () => [
      ...(google?.accounts ?? []).flatMap((a) =>
        a.calendars
          .filter((c) => c.selected && (c.access_role === "owner" || c.access_role === "writer"))
          .map((c) => ({ key: `${a.id}|${c.calendar_id}`, label: c.summary, account: a.email })),
      ),
      ...(caldav?.accounts ?? []).flatMap((a) =>
        a.calendars
          .filter((c) => c.visible && c.can_write)
          .map((c) => ({ key: `caldav:${c.id}`, label: c.name, account: a.name })),
      ),
      ...(graph?.accounts ?? []).flatMap((a) =>
        a.calendars
          .filter((c) => c.visible && c.can_write)
          .map((c) => ({ key: `graph:${c.id}`, label: c.name, account: a.email })),
      ),
    ],
    [google, caldav, graph],
  );
  const targetValid = target === "" || writableCalendars.some((c) => c.key === target);

  const showField = (field: keyof OptionalFields) =>
    setForm((f) => ({ ...f, visible: { ...f.visible, [field]: true } }));

  const hideField = (field: keyof OptionalFields) => {
    setForm((f) => {
      const cleared: Partial<FormState> = { visible: { ...f.visible, [field]: false } };
      if (field === "location") cleared.location = "";
      else if (field === "description") cleared.description = "";
      else if (field === "meetingUrl") cleared.meetingUrl = "";
      else if (field === "attendees") cleared.attendees = "";
      else if (field === "reminder") cleared.reminderMinutes = null;
      else if (field === "repeat") {
        cleared.rule = "";
        cleared.ruleProblem = null;
      }
      return { ...f, ...cleared };
    });
  };

  useEffect(() => {
    if (!showEventForm) return;

    if (editingEvent) {
      let parsedAttendees = "";
      try {
        const parsed = JSON.parse(editingEvent.attendees);
        parsedAttendees = Array.isArray(parsed) ? parsed.join(", ") : "";
      } catch { /* ignore */ }

      let attendeesVisible = false;
      try {
        const p = JSON.parse(editingEvent.attendees);
        attendeesVisible = Array.isArray(p) && p.length > 0;
      } catch { /* ignore */ }

      // eslint-disable-next-line react-hooks/set-state-in-effect
      setForm({
        title: editingEvent.title,
        description: descriptionToPlain(editingEvent.description),
        location: editingEvent.location,
        startTime: editingEvent.all_day
          ? editingEvent.start_time.slice(0, 10)
          : toLocalInput(editingEvent.start_time),
        endTime: editingEvent.all_day
          ? editingEvent.end_time.slice(0, 10)
          : toLocalInput(editingEvent.end_time),
        allDay: editingEvent.all_day,
        meetingUrl: editingEvent.meeting_url ?? "",
        color: editingEvent.color ?? "blue",
        reminderMinutes: editingEvent.reminder_minutes,
        attendees: parsedAttendees,
        rule: editingEvent.recurrence_rule ?? "",
        ruleProblem: null,
        visible: {
          location: !!editingEvent.location.trim(),
          description: !!editingEvent.description.trim(),
          meetingUrl: !!(editingEvent.meeting_url ?? "").trim(),
          attendees: attendeesVisible,
          reminder: editingEvent.reminder_minutes !== null,
          repeat: !!editingEvent.recurrence_rule,
        },
      });
    } else {
      const start = new Date(selectedDate);
      if (start.getHours() === 0 && start.getMinutes() === 0) {
        start.setHours(9, 0, 0, 0);
      }
      const end = new Date(start);
      end.setHours(start.getHours() + 1);

      setForm({
        ...FORM_DEFAULTS,
        startTime: formatDateTimeLocal(start),
        endTime: formatDateTimeLocal(end),
      });
    }
  }, [showEventForm, editingEvent, selectedDate]);

  // Changing a repeating event first asks which occurrences it applies to.
  const [pendingUpdate, setPendingUpdate] = useState<(UpdateEventRequest & { id: string }) | null>(null);
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect
    if (!showEventForm) setPendingUpdate(null);
  }, [showEventForm]);
  const onSaveError = useCallback((e: Error) => toast.error(tf("saveFailed", { error: e.message })), [tf]);
  const saveWithScope = (scope: RecurrenceScope) => {
    if (!pendingUpdate) return;
    updateEvent.mutate(
      { ...pendingUpdate, scope },
      { onSuccess: () => { setPendingUpdate(null); closeEventForm(); }, onError: onSaveError },
    );
  };
  const originalRule = editingEvent?.recurrence_rule ?? "";
  const ruleChanged = !sameRule(form.visible.repeat ? form.rule : "", originalRule);

  const handleSubmit = useCallback(
    (e: React.FormEvent) => {
      e.preventDefault();
      const { title, description, location, startTime, endTime, allDay, meetingUrl, color, reminderMinutes, attendees } = form;
      if (!title.trim()) return;
      const rule = form.visible.repeat ? form.rule : "";
      if (form.visible.repeat && form.ruleProblem) {
        toast.error(form.ruleProblem);
        return;
      }

      const attendeesList = attendees.split(",").map((a) => a.trim()).filter(Boolean);
      const attendeesJson = JSON.stringify(attendeesList);
      const formattedStart = allDay ? `${startTime}T00:00:00` : `${startTime}:00`;
      const formattedEnd = allDay ? `${endTime}T23:59:59` : `${endTime}:00`;

      if (isEditing && editingEventId) {
        const update: UpdateEventRequest & { id: string } = {
            id: editingEventId,
            time_zone: browserTimeZone(),
            title: title.trim(),
            // An untouched description keeps its original HTML (links with labels).
            description:
              editingEvent && description.trim() === descriptionToPlain(editingEvent.description).trim()
                ? editingEvent.description
                : description.trim(),
            location: location.trim(),
            start_time: formattedStart,
            end_time: formattedEnd,
            all_day: allDay,
            meeting_url: meetingUrl.trim() || undefined,
            color,
            reminder_minutes: reminderMinutes ?? undefined,
            attendees: attendeesJson,
            // Only a changed repetition is sent ("" ends it).
            recurrence_rule: ruleChanged ? rule : undefined,
        };
        if (editingEvent && isRecurringEvent(editingEvent)) {
          setPendingUpdate(update);
          return;
        }
        updateEvent.mutate(update, { onSuccess: () => closeEventForm(), onError: onSaveError });
      } else {
        const chosen = targetValid ? target : "";
        try {
          localStorage.setItem(TARGET_KEY, chosen);
        } catch {
          // Not remembered; the default is Rav's calendar.
        }
        const caldavCalendar = chosen.startsWith("caldav:") ? Number(chosen.slice(7)) : undefined;
        const graphCalendar = chosen.startsWith("graph:") ? Number(chosen.slice(6)) : undefined;
        const [accountId, ...calParts] = chosen.split("|");
        createEvent.mutate(
          {
            google:
              chosen && caldavCalendar === undefined && graphCalendar === undefined
                ? { account_id: Number(accountId), calendar_id: calParts.join("|") }
                : undefined,
            caldav: caldavCalendar,
            graph: graphCalendar,
            time_zone: browserTimeZone(),
            title: title.trim(),
            description: description.trim(),
            location: location.trim(),
            start_time: formattedStart,
            end_time: formattedEnd,
            all_day: allDay,
            meeting_url: meetingUrl.trim() || undefined,
            color,
            reminder_minutes: reminderMinutes ?? undefined,
            attendees: attendeesJson,
            recurrence_rule: rule || undefined,
          },
          { onSuccess: () => closeEventForm(), onError: onSaveError },
        );
      }
    },
    [form, isEditing, editingEventId, editingEvent, createEvent, updateEvent, closeEventForm, target, targetValid, ruleChanged, onSaveError],
  );

  const addButtons = [
    { field: "location" as const, label: tf("addLocation"), icon: <MapPin className="size-3.5" /> },
    { field: "description" as const, label: tf("addDescription"), icon: <AlignLeft className="size-3.5" /> },
    { field: "meetingUrl" as const, label: tf("addMeetingLink"), icon: <Link className="size-3.5" /> },
    { field: "attendees" as const, label: tf("addAttendees"), icon: <Users className="size-3.5" /> },
    { field: "reminder" as const, label: tf("addReminder"), icon: <Bell className="size-3.5" /> },
    { field: "repeat" as const, label: tf("addRepeat"), icon: <Repeat className="size-3.5" /> },
  ].filter((b) => !form.visible[b.field]);

  if (typeof document === "undefined") return null;

  return (
    <EventWindow
      open={showEventForm}
      onClose={closeEventForm}
      isMobile={isMobile}
      title={isEditing ? tf("editTitle") : tf("newTitle")}
      titleClassName="text-lg font-semibold text-foreground"
      colorClass={getEventColorClasses(form.color).dot}
      testId="calendar-event-form"
      padClassName="px-4 sm:px-6"
      bodyClassName="pb-4 sm:pb-6"
      panelClassName="overflow-y-auto"
      mobileClassName="max-w-lg md:max-w-lg"
    >
      <form onSubmit={handleSubmit} className="space-y-4">
        {/* Title */}
        <Input
          id="event-title"
          value={form.title}
          onChange={(e) => setForm((f) => ({ ...f, title: e.target.value }))}
          placeholder={tf("titlePlaceholder")}
          required
          autoFocus
          maxLength={256}
          aria-label={tf("titleLabel")}
        />

        {/* Calendar (new events only; an event stays in its calendar) */}
        {!isEditing && writableCalendars.length > 0 && (
          <label className="flex items-center gap-2 text-sm">
            <span className="text-muted-foreground">{tf("calendar")}</span>
            <select
              value={targetValid ? target : ""}
              onChange={(e) => setTarget(e.target.value)}
              className="min-w-0 flex-1 rounded-md border border-border bg-background px-2 py-1.5 text-sm"
            >
              <option value="">{tf("thisServer")}</option>
              {Object.entries(
                writableCalendars.reduce<Record<string, typeof writableCalendars>>((acc, c) => {
                  (acc[c.account] ??= []).push(c);
                  return acc;
                }, {}),
              ).map(([account, cals]) => (
                <optgroup key={account} label={account}>
                  {cals.map((c) => (
                    <option key={c.key} value={c.key}>
                      {c.label}
                    </option>
                  ))}
                </optgroup>
              ))}
            </select>
          </label>
        )}

        {/* All day + Color */}
        <div className="flex items-center gap-3">
          <Switch
            checked={form.allDay}
            onChange={(v) => setForm((f) => ({ ...f, allDay: v }))}
            aria-labelledby="event-allday-label"
          />
          <span id="event-allday-label" className="text-sm font-medium text-foreground">
            {t("allDay")}
          </span>
          <div className="ml-auto flex gap-1.5" role="group" aria-label={tf("color")}>
            {EVENT_COLORS.map((c) => (
              <button
                key={c.value}
                type="button"
                onClick={() => setForm((f) => ({ ...f, color: c.value }))}
                className={cn(
                  "size-5 rounded-full transition-all",
                  c.dot,
                  form.color === c.value
                    ? "ring-2 ring-foreground ring-offset-2 ring-offset-background"
                    : "opacity-50 hover:opacity-100",
                )}
                title={t(`colors.${c.value}`)}
                aria-label={t(`colors.${c.value}`)}
                aria-pressed={form.color === c.value}
              />
            ))}
          </div>
        </div>

        {/* Start / End */}
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div className="space-y-1.5">
            <Label htmlFor="event-start">{tf("start")}</Label>
            <DateTimeField
              id="event-start"
              dateOnly={form.allDay}
              value={form.startTime}
              onChange={(v) => setForm((f) => ({ ...f, startTime: v, endTime: shiftEnd(f.startTime, f.endTime, v) }))}
              required
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="event-end">{tf("end")}</Label>
            <DateTimeField
              id="event-end"
              dateOnly={form.allDay}
              value={form.endTime}
              onChange={(v) => setForm((f) => ({ ...f, endTime: v }))}
              required
            />
          </div>
        </div>

        {/* Optional fields - shown on demand */}
        <AnimatePresence initial={false}>
          {form.visible.location && (
            <AnimatedDiv key="field-location" variants={fieldMotionProps} initial="initial" animate="animate" exit="exit">
              <OptionalField label={tf("location")} removeLabel={tf("removeField", { field: "location" })} onRemove={() => hideField("location")}>
                <Input
                  id="event-location"
                  value={form.location}
                  onChange={(e) => setForm((f) => ({ ...f, location: e.target.value }))}
                  placeholder={tf("addLocation")}
                  autoFocus
                  maxLength={256}
                />
              </OptionalField>
            </AnimatedDiv>
          )}
          {form.visible.description && (
            <AnimatedDiv key="field-description" variants={fieldMotionProps} initial="initial" animate="animate" exit="exit">
              <OptionalField label={tf("description")} removeLabel={tf("removeField", { field: "description" })} onRemove={() => hideField("description")}>
                <textarea
                  id="event-description"
                  value={form.description}
                  onChange={(e) => setForm((f) => ({ ...f, description: e.target.value }))}
                  placeholder={tf("descriptionPlaceholder")}
                  rows={3}
                  autoFocus
                  className="w-full min-w-0 rounded-md border border-input bg-transparent px-3 py-2 text-base shadow-xs placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-ring/50 focus-visible:ring-[3px] outline-none resize-none dark:bg-input/30 md:text-sm"
                />
              </OptionalField>
            </AnimatedDiv>
          )}
          {form.visible.meetingUrl && (
            <AnimatedDiv key="field-meeting-url" variants={fieldMotionProps} initial="initial" animate="animate" exit="exit">
              <OptionalField label={tf("meetingLink")} removeLabel={tf("removeField", { field: "meetingUrl" })} onRemove={() => hideField("meetingUrl")}>
                <Input
                  id="event-meeting-url"
                  type="url"
                  value={form.meetingUrl}
                  onChange={(e) => setForm((f) => ({ ...f, meetingUrl: e.target.value }))}
                  placeholder="https://zoom.us/j/..."
                  autoFocus
                />
              </OptionalField>
            </AnimatedDiv>
          )}
          {form.visible.attendees && (
            <AnimatedDiv key="field-attendees" variants={fieldMotionProps} initial="initial" animate="animate" exit="exit">
              <OptionalField label={tf("attendees")} removeLabel={tf("removeField", { field: "attendees" })} onRemove={() => hideField("attendees")}>
                <Input
                  id="event-attendees"
                  value={form.attendees}
                  onChange={(e) => setForm((f) => ({ ...f, attendees: e.target.value }))}
                  placeholder={tf("attendeesPlaceholder")}
                  autoFocus
                />
              </OptionalField>
            </AnimatedDiv>
          )}
          {form.visible.reminder && (
            <AnimatedDiv key="field-reminder" variants={fieldMotionProps} initial="initial" animate="animate" exit="exit">
              <OptionalField label={tf("reminder")} removeLabel={tf("removeField", { field: "reminder" })} onRemove={() => hideField("reminder")}>
                <select
                  id="event-reminder"
                  value={form.reminderMinutes ?? ""}
                  onChange={(e) => setForm((f) => ({ ...f, reminderMinutes: e.target.value ? Number(e.target.value) : null }))}
                  className="h-9 w-full rounded-md border border-input bg-background px-3 text-base text-foreground shadow-xs outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30 md:text-sm"
                >
                  {REMINDER_OPTIONS.map((minutes) => (
                    <option key={minutes ?? "none"} value={minutes ?? ""}>
                      {minutes === null ? tc("none") : tf("reminderBefore", { duration: reminderDuration(minutes, tt) })}
                    </option>
                  ))}
                </select>
              </OptionalField>
            </AnimatedDiv>
          )}
          {form.visible.repeat && (
            <AnimatedDiv key="field-repeat" variants={fieldMotionProps} initial="initial" animate="animate" exit="exit">
              <OptionalField label={tf("repeat")} removeLabel={tf("removeField", { field: "repeat" })} onRemove={() => hideField("repeat")}>
                <RepeatField
                  value={form.rule}
                  start={formStart(form.startTime)}
                  onChange={(rule, problem) => setForm((f) => ({ ...f, rule, ruleProblem: problem }))}
                />
              </OptionalField>
            </AnimatedDiv>
          )}
        </AnimatePresence>

        {/* Add field buttons */}
        {addButtons.length > 0 && (
          <div className="flex flex-wrap gap-x-4 gap-y-1.5">
            {addButtons.map((b) => (
              <button
                key={b.field}
                type="button"
                onClick={() => showField(b.field)}
                className="flex items-center gap-1.5 text-sm text-muted-foreground transition-colors hover:text-foreground"
              >
                <Plus className="size-3.5" />
                {b.label}
              </button>
            ))}
          </div>
        )}

        {/* Actions; for a repeating event first which occurrences */}
        {pendingUpdate ? (
          <div className="rounded-md border border-border p-3">
            <RecurringScope
              mode="edit"
              allowThis={!ruleChanged}
              pending={updateEvent.isPending}
              onChoose={saveWithScope}
              onCancel={() => setPendingUpdate(null)}
            />
          </div>
        ) : (
        <div className="flex justify-end gap-2 pt-2">
          <Button type="button" variant="outline" onClick={closeEventForm} disabled={isPending}>
            {tc("cancel")}
          </Button>
          <Button type="submit" disabled={isPending || !form.title.trim()}>
            {isPending ? tc("saving") : isEditing ? tf("update") : tf("create")}
          </Button>
        </div>
        )}
      </form>
    </EventWindow>
  );
}

/** Wraps an optional field with a label row and remove button. */
function OptionalField({
  label,
  removeLabel,
  onRemove,
  children,
}: {
  label: string;
  removeLabel: string;
  onRemove: () => void;
  children: React.ReactNode;
}) {
  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between">
        <Label className="text-xs text-muted-foreground">{label}</Label>
        <button
          type="button"
          onClick={onRemove}
          className="text-muted-foreground transition-colors hover:text-foreground"
          aria-label={removeLabel}
        >
          <X className="size-3.5" />
        </button>
      </div>
      {children}
    </div>
  );
}
