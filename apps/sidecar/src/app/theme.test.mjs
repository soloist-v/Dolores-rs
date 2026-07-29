import assert from "node:assert/strict";
import test from "node:test";
import {
  DEFAULT_APP_THEME,
  THEME_STORAGE_KEY,
  parseAppTheme,
  readStoredAppTheme,
} from "./theme.ts";

test("all supported persisted themes are restored", () => {
  for (const theme of [
    "dark",
    "light",
    "glass",
    "light-glass",
  ]) {
    assert.equal(parseAppTheme(theme), theme);
  }
});

test("the former graphite theme migrates to dark", () => {
  assert.equal(parseAppTheme("graphite"), "dark");
});

test("the former iOS 26 Glass theme migrates to Light Glass", () => {
  assert.equal(parseAppTheme("ios26-glass"), "light-glass");
});

test("missing or invalid persisted themes use the default", () => {
  assert.equal(parseAppTheme(null), DEFAULT_APP_THEME);
  assert.equal(parseAppTheme("unknown"), DEFAULT_APP_THEME);
});

test("stored themes are read from the shared theme key", () => {
  const storage = {
    getItem(key) {
      assert.equal(key, THEME_STORAGE_KEY);
      return "dark";
    },
  };

  assert.equal(readStoredAppTheme(storage), "dark");
});
