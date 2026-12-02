import test from "node:test";
import assert from "node:assert/strict";
import { clearHistoryQuestion, disconnectCalendarQuestion, forgetVoiceQuestion } from "../src/lib/destructiveQuestions.js";
import { splitQuestion } from "../src/lib/question.js";

test("Clear history asks about every saved dictation", () => {
  const question = clearHistoryQuestion();
  assert.equal(question, "Clear dictation history? Every saved dictation is deleted from this computer, not only the ones listed here. This can't be undone.");
  const { title, detail } = splitQuestion(question);
  assert.equal(title, "Clear dictation history?");
  assert.ok(detail.length > 0);
});

test("Disconnect names the provider and the saved sign-in", () => {
  for (const [label, email] of [["Google Calendar", "axel@example.com"], ["Outlook", "ada@example.com"]] as const) {
    const question = disconnectCalendarQuestion(label, email);
    assert.equal(question, `Disconnect ${label}? The sign-in for ${email} and the events copied from it are removed from this computer. Your notes aren't changed, and you can connect again.`);
    const { title, detail } = splitQuestion(question);
    assert.equal(title, `Disconnect ${label}?`);
    assert.ok(detail.length > 0);
    assert.ok(detail.startsWith(`The sign-in for ${email} and the events copied from it`));
  }
});

test("Forget voice names the saved voice and keeps saved names", () => {
  for (const name of ["Ada", "Grace Hopper"]) {
    const question = forgetVoiceQuestion(name);
    assert.equal(question, `Forget the voice “${name}”? Its voice data is deleted from this computer, so this person is no longer named automatically in new meetings. Names already saved in notes stay.`);
    const { title, detail } = splitQuestion(question);
    assert.equal(title, `Forget the voice “${name}”?`);
    assert.ok(detail.length > 0);
  }
});
