import { useEffect, useState, useSyncExternalStore } from "react";
import { getMeetingStatus, onMeetingPlanChanged, onMeetingState } from "./ipc";
import { MeetingSession } from "./meetingSession";

export const meetingSession = new MeetingSession(getMeetingStatus, onMeetingState, onMeetingPlanChanged);

export function useMeetingSession(poll = false) {
  const snapshot = useSyncExternalStore(meetingSession.subscribe, meetingSession.get);
  const [openedAt] = useState(snapshot.revision);
  useEffect(() => {
    if (!poll) return;
    const refresh = () => {
      if (document.visibilityState === "visible") void meetingSession.refresh(true);
    };
    // A cached idle snapshot is enough for the shell. A new task page
    // must verify it before offering Start, even after a quick revisit.
    void meetingSession.refresh();
    const timer = window.setInterval(refresh, 5000);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [poll]);
  return { ...snapshot, fresh: !poll || snapshot.revision > openedAt };
}
