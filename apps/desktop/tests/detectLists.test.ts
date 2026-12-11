import { test } from "node:test";
import assert from "node:assert/strict";
import { listNames, namesIn, placeName } from "../src/lib/detectLists.js";

test("a program is added to one list and taken off the other (KNEG-635)", () => {
  const lists = { allow: "bluejeans.exe", block: "Zoom.exe\nslack.exe" };
  assert.deepEqual(placeName(lists, "zoom.exe", "allow"), { allow: "bluejeans.exe\nzoom.exe", block: "slack.exe" });
  assert.deepEqual(placeName(lists, "BlueJeans.exe", "block"), { allow: "", block: "Zoom.exe\nslack.exe\nBlueJeans.exe" });
});

test("a name already on the list is not added twice, whatever its case", () => {
  assert.deepEqual(placeName({ allow: "Teams.exe", block: "" }, "teams.exe", "allow"), { allow: "teams.exe", block: "" });
  assert.equal(listNames("A.exe\n  teams.EXE  \n", "Teams.exe"), true);
  assert.equal(listNames("", "Teams.exe"), false);
});

test("blank lines and spaces around names are not names", () => {
  assert.deepEqual(namesIn("\n a.exe \n\n b.exe\r\n"), ["a.exe", "b.exe"]);
});
