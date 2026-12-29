import assert from "node:assert/strict";
import test from "node:test";
import type { ProviderFreshness, UpcomingEvent } from "../src/generated/ipc-types.js";
import { homeAgenda, homeMeeting } from "../src/lib/home.js";

const now = new Date("2026-01-02T12:00Z");
const base: ProviderFreshness = { provider: "google", connected: true, selectedCalendars: 1, lastAttemptAt: null, lastSuccessAt: null, lastOutcome: null };
const upcoming: UpcomingEvent = { id: "current", title: "Test", provider: "google", calendarId: "work", start: "2026-01-02T11:50Z", end: "2026-01-02T12:05Z" };
const cache = { providers: [base], events: [upcoming], hasMore: false };

test("Home only includes events from selected calendars that are still connected", () => {
  assert.equal(homeAgenda(null, now), null);
  assert.equal(homeAgenda({ ...cache, providers: [{ ...base, connected: false }] }, now), null);
  assert.deepEqual(homeAgenda({ ...cache, providers: [{ ...base, selectedCalendars: 0 }] }, now)?.events, []);
  const events: UpcomingEvent[] = [
    { ...upcoming, provider: "microsoft" },
    { ...upcoming, end: now.toISOString() },
    { ...upcoming, start: "garbage" },
    { ...upcoming, start: "2026-01-02T12:01Z", id: "next" },
    upcoming,
  ];
  assert.deepEqual(homeAgenda({ ...cache, events }, now)?.events.map(e => e.id), ["current", "next"]);
});

test("Home never suggests starting another recording while the recorder state is uncertain", () => {
  for (const state of [null, "starting", "recording", "recording-without-transcript", "finishing", "stalled"] as const) {
    assert.notEqual(homeMeeting(state).label, homeMeeting("idle").label);
  }
  assert.match(homeMeeting("recording-without-transcript").detail, /without captions/);
});

test("Home never reads as an ordinary recording while the audio can't be saved", () => {
  const file = { failing: "disk-full", unwrittenSeconds: 6, minutesLeft: 0 } as const;
  for (const state of ["recording", "recording-without-transcript"] as const) {
    assert.match(homeMeeting(state, file).detail, /disk is full.*isn’t being saved.*6 seconds lost.*less than a minute/);
    const other = { ...file, failing: "other", minutesLeft: 45 } as const;
    assert.match(homeMeeting(state, other).detail, /writing to the disk failed.*6 seconds lost.*45 minutes/);
  }
});
