import { startCalendarChoice } from "../../lib/upcoming";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  getUpcomingMeetings,
  getMeetingCalendarCandidates,
  syncCalendarsIfStale,
  onCalendarChanged,
  type CalendarLinkChoice,
  type MeetingState,
} from "../../lib/ipc";
import { message, useRefresh } from "../../lib/useRefresh";
import { listenUntilDisposed } from "../../lib/tauriEvents";

export function useMeetingCalendar(current: MeetingState | null) {
  const loadUpcoming = useCallback(() => getUpcomingMeetings(5), []);
  const upcomingRead = useRefresh(loadUpcoming);
  const candidatesRead = useRefresh(getMeetingCalendarCandidates);
  const [calendarChoice, setCalendarChoice] = useState<CalendarLinkChoice | null>(null);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [syncError, setSyncError] = useState<string | null>(null);
  const syncRequest = useRef<Promise<unknown> | null>(null);
  const upcomingGuard = upcomingRead.guard;
  const candidatesGuard = candidatesRead.guard;
  useEffect(() => {
    let active = true;
    const failed = (cause: unknown) => { if (active) setSyncError(message(cause)); };
    const stop = listenUntilDisposed<void>(onCalendarChanged, () => {
      setSyncError(null);
      void upcomingGuard(async () => {});
      void candidatesGuard(async () => {});
    }, failed, () => {
      syncRequest.current ??= syncCalendarsIfStale();
      void syncRequest.current.catch(failed);
    });
    return () => { active = false; stop(); };
  }, [upcomingGuard, candidatesGuard]);

  const previousState = useRef<MeetingState | null>(null);
  useEffect(() => {
    // A second recording on this visit needs a new local snapshot as well.
    // The initial snapshot is already owned by useRefresh above.
    if (current === "idle" && previousState.current !== null && previousState.current !== "idle") {
      void candidatesGuard(async () => {});
    }
    previousState.current = current;
  }, [current, candidatesGuard]);

  const chooseForStart = async () => {
    try {
      const latest = await getMeetingCalendarCandidates();
      candidatesRead.clearError();
      return startCalendarChoice(latest, calendarChoice);
    } catch (cause) {
      // A linked calendar can be temporarily unavailable. Recording still works.
      candidatesRead.fail(cause);
      return calendarChoice ?? undefined;
    }
  };

  const candidates = candidatesRead.data;
  const chosenEventId = calendarChoice?.mode === "event" ? calendarChoice.eventId : calendarChoice?.mode === "none" ? null : candidates?.auto;
  const chosenEvent = candidates?.events.find(event => event.id === chosenEventId) ?? null;
  return { candidates, chosenEvent, chosenEventId, candidatesRead, candidatesGuard, chooseForStart,
    setCalendarChoice, pickerOpen, setPickerOpen, syncError, upcomingRead };
}
