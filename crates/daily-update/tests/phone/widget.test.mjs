import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { today } from "./fixture.mjs";

const SCRIPT = readFileSync(new URL("../../../../contrib/phone/widget.js", import.meta.url), "utf8");
const AsyncFunction = (async () => {}).constructor;
const ADDRESS = "https://pc.example.ts.net:8450";
const HOME = ["small", "medium", "large", "extraLarge", "extraLargePortrait"];
const LOCK = ["accessoryInline", "accessoryCircular", "accessoryRectangular"];

// Scriptable ignores what it does not know, so a typing error would go unnoticed
const strict = (object, known) => new Proxy(object, {
  get(target, key) {
    if (typeof key === "symbol" || key in target || key === "then") return target[key];
    throw new Error(`Scriptable has no ${key}`);
  },
  set(target, key, value) {
    if (!known.includes(key)) throw new Error(`Scriptable has no ${key}`);
    target[key] = value;
    return true;
  },
});

function stack(known, more = {}) {
  const parts = [];
  return strict({
    parts, ...more,
    addText(text) {
      assert.equal(typeof text, "string");
      const part = strict({ text, centerAlignText() {} }, ["font", "textColor", "lineLimit"]);
      parts.push(part);
      return part;
    },
    addSpacer() {},
    addStack() {
      const part = stack(["size", "cornerRadius", "backgroundColor", "url"],
        { layoutVertically() {}, centerAlignContent() {} });
      parts.push(part);
      return part;
    },
    setPadding() {},
  }, known);
}

class Color { static dynamic = light => light; }
class Size { constructor(width, height) { Object.assign(this, { width, height }); } }
const fonts = ["boldSystemFont", "semiboldSystemFont", "mediumSystemFont", "systemFont"];
const Font = strict(Object.fromEntries(fonts.map(name => [name, size => size])), []);

// Runs the script once, as Scriptable does for one widget or in the app
async function run(family, { news, files = {}, address = ADDRESS, parameter = null, inApp = false, typed } = {}) {
  let widget;
  const world = {
    Color, Size, Font,
    ListWidget: function () {
      widget = stack(["backgroundColor", "url", "refreshAfterDate", "addAccessoryWidgetBackground"],
        { async presentLarge() {} });
      return widget;
    },
    Keychain: { contains: () => Boolean(address), get: () => address, set: (_, value) => address = value },
    FileManager: { local: () => ({
      cacheDirectory: () => "", joinPath: (_, name) => name, fileExists: name => name in files,
      readString: name => files[name], writeString: (name, text) => files[name] = text,
    }) },
    Request: class {
      constructor(url) { this.url = url; }
      async loadJSON() {
        if (!news || this.url !== `${ADDRESS}/today.json`) throw new Error("Could not connect");
        return news;
      }
    },
    Alert: class {
      addTextField() {} addAction() {} addCancelAction() {}
      async presentAlert() { return 0; }
      textFieldValue() { return typed; }
    },
    args: { widgetParameter: parameter },
    config: { runsInWidget: !inApp, widgetFamily: inApp ? null : family },
    Script: { setWidget() {}, complete() {} },
  };
  await new AsyncFunction(...Object.keys(world), SCRIPT)(...Object.values(world));
  const words = part => "text" in part ? [part.text] : part.parts.flatMap(words);
  return { widget, words: words(widget), files };
}

test("the Home Screen shows stories, their age and their pace", async () => {
  const { widget, words } = await run("medium", { news: today(news => news.weather.alert = null) });
  assert.deepEqual(words, ["For you", "<img src=x onerror=alert(1)> & <b>bold</b>", "↑ a.example · 5h",
    "Undated and fast", "lobsters · ~1h"]);
  const rows = widget.parts.filter(part => "parts" in part).slice(1);
  assert.equal(rows[0].url, "https://a.example/markup");
  // Only a rising story fills its bar, also if another has more pace
  const [rising, fast] = rows.map(row => row.parts[0].parts[0].size.height / row.parts[0].size.height);
  assert.ok(rising === 1 && fast < 1, `${rising} ${fast}`);
});

test("weather and stocks are on the large sizes", async () => {
  const { words } = await run("large", { news: today() });
  assert.equal(words.at(-1), "73°F   MSFT +1.5%");
});

test("every size warns of weather, or that it is not known", async () => {
  const unknown = today(news => Object.assign(news.weather, { alert: null, alerts_unknown: true }));
  for (const family of [...HOME, ...LOCK]) {
    const { words } = await run(family, { news: today() });
    const wanted = family === "accessoryCircular" ? "⚠" : "⚠ Flood Warning";
    assert.ok(words.includes(wanted), `${family}: ${words}`);
    assert.match((await run(family, { news: unknown })).words.join(), /⚠/, family);
  }
});

test("every size says that the news is old", async () => {
  const news = today(news => {
    news.written = 0;
    news.fetched = 300;
    news.weather = null;
  });
  for (const family of [...HOME, ...LOCK]) {
    const { words } = await run(family, { news });
    const [head, ...others] = words.filter(text => /(^| )5h( old)?$/.test(text) && !text.includes("a.example"));
    assert.ok(head && !others.length, `${family}: ${words}`);
  }
  const never = await run("small", { news: today(news => news.fetched = null) });
  assert.ok(never.words.includes("never updated"), never.words.join());
});

test("problems are counted and an empty view says why", async () => {
  const { words } = await run("medium", { parameter: " rising ", news: today(news => news.problems = ["a", "b"]) });
  assert.deepEqual(words, ["Rising", "⚠ 2", "⚠ Flood Warning", "Nothing is rising right now."]);
});

test("the last news stays when the computer is off, but only of the same address", async () => {
  const { files } = await run("small", { news: today() });
  assert.ok((await run("small", { files })).words.includes("For you"));
  const failed = ["No news: Could not connect"];
  assert.deepEqual((await run("small", { files, address: "https://other.example" })).words, failed);
  // In the app a wrong address must show
  assert.deepEqual((await run(null, { files, inApp: true, typed: ` ${ADDRESS}/ ` })).words, failed);
  assert.deepEqual((await run("small", { news: {} })).words, ["No news: this address has no news"]);
});
