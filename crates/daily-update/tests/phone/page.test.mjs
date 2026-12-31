import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { describe, test } from "node:test";
import { inBrowser } from "./browser.mjs";
import { today } from "./fixture.mjs";

for (const name of ["index.html", "terminal.html"]) {
  test(`${name} allows its own script and no other`, () => {
    const page = readFileSync(new URL(`../../phone/${name}`, import.meta.url), "utf8");
    const [, script] = page.match(/<script>([^]*?)<\/script>/);
    const hash = `'sha256-${createHash("sha256").update(script).digest("base64")}'`;
    const allowed = page.match(/script-src ([^;]*);/)[1];
    assert.equal(allowed, hash, "after a change of the script, put its new hash in script-src");
  });
}

// Each has its own browser
describe("in a browser", { concurrency: 4 }, () => {

test("a story is shown as it is, with what is known of it", () => inBrowser({ news: today() },
  async ({ all, $, wait, equal }) => {
    await wait("stories", () => all("#news li").length);
    const [markup, undated] = all("#news li");
    equal(markup.querySelector(".title").textContent, "<img src=x onerror=alert(1)> & <b>bold</b>");
    equal(all("#news img, #news b").length, 0);
    equal(markup.querySelector("a").href, "https://a.example/markup");
    equal(markup.querySelector(".about").textContent, "Rising · a.example · 5h ago · 1 point · 12 comments · matches hit");
    equal(undated.querySelector("a"), null);
    equal(undated.querySelector(".about").textContent, "lobsters · first seen 1h ago");
    equal(all(".round:first-child > span").map(fact => fact.textContent),
      ["73°F Sunny, Boston, MA", "MSFT 150.00 +1.50%", "ZZZ – "]);
    equal($("#alert").textContent, "⚠ Flood Warning");
    equal($("#age").textContent, "20m ago");
    equal($("#problems").hidden, true);
    equal($("#terminal").hidden, true);
    all("#views button")[1].click();
    equal($("#news").textContent, "Nothing is rising right now.");
  }));

test("old data says so", () => {
  const news = today(news => {
    news.written = 0;
    news.fetched = 300;
    news.weather.fetched = news.stocks[0].fetched = 200;
    news.problems = ["Stocks: HTTP 500"];
  });
  return inBrowser({ news }, async ({ $, all, wait, equal }) => {
    await wait("news", () => all("#news li").length);
    equal($("#age").textContent, "Out of date\n5h ago");
    equal($("#alert").textContent, "⚠ Flood Warning (3h ago)");
    equal(all(".round:first-child > span").map(fact => fact.textContent),
      ["73°F Sunny, Boston, MA (3h ago)", "MSFT 150.00 +1.50% (3h ago)", "ZZZ – "]);
    equal($("#problems summary").textContent, "⚠ 1 problem");
  });
});

test("nothing fetched and unknown alerts are not shown as fine", () => {
  const news = today(news => {
    news.fetched = null;
    news.weather.alert = null;
    news.weather.alerts_unknown = true;
  });
  return inBrowser({ news }, async ({ $, all, wait, equal }) => {
    await wait("news", () => all("#news li").length);
    equal($("#age").textContent, "No news yet");
    equal($("#alert").textContent, "Weather alerts could not be checked");
  });
});

test("a failure is named, keeps the stories and outlives a tap", () => inBrowser({ news: today() },
  async ({ $, all, page, wait, equal, answer }) => {
    await wait("news", () => all("#news li").length === 2);
    const wake = () => page.document.dispatchEvent(new page.Event("visibilitychange"));
    const failures = {
      off: ["Offline", "Your computer does not answer. Is it on, and Tailscale too?"],
      error: ["No update", "Your computer answered with error 502."],
      nonsense: ["No update", "The answer of your computer could not be read."],
    };
    for (const [how, [word, text]] of Object.entries(failures)) {
      await answer(how);
      wake();
      await wait(how, () => $("#trouble").textContent === text);
      all("#views button")[0].click();
      equal($("#age").textContent, `${word}\n20m ago`);
      equal($("#problems li").textContent, text);
      equal(all("#news li").length, 2);
      const line = $("header .line");
      equal([line.scrollWidth > line.clientWidth, line.clientHeight > 44], [false, false]);
    }
    await answer("news");
    wake();
    await wait("a recovery", () => $("#age").textContent === "20m ago");
    equal($("#problems").hidden, true);
  }));

test("a computer that never answers is given up", () => inBrowser({ how: "silent" },
  async ({ $, page, wait, equal }) => {
    equal($("#age").textContent, "Loading");
    // The test waits 5 seconds for something, and the page 10
    for (let n = 0; n < 2; n++) await wait("time", () => $("#age").textContent !== "Loading").catch(() => {});
    await wait("the end", () => $("#age").textContent === "Offline");
  }));

test("the keyboard keeps its place", () => inBrowser({ news: today() },
  async ({ $, all, page, wait, equal, answer }) => {
    await wait("news", () => all("#news a").length);
    const button = all("#views button")[0];
    button.focus();
    button.click();
    equal(page.document.activeElement === button, true);
    $("#news a").focus();
    const old = $("#news a");
    page.document.dispatchEvent(new page.Event("visibilitychange"));
    equal(old.isConnected, false);
    equal(page.document.activeElement === $("#news a"), true);
  }));

test("weather and stocks move until they are paused", () => inBrowser({ news: today() },
  async ({ $, all, page, wait, equal }) => {
    const line = $("#facts"), pause = $("#pause");
    let frames = 0;
    const request = page.requestAnimationFrame.bind(page);
    page.requestAnimationFrame = step => { frames++; return request(step); };
    const place = () => line.scrollLeft;
    const rest = time => new Promise(done => setTimeout(done, time));
    await wait("news", () => all("#facts .round").length > 5);
    const start = place();
    await wait("movement", () => Math.abs(place() - start) > 5);

    pause.click();
    equal(pause.getAttribute("aria-pressed"), "true");
    await rest(50);
    const [stopped, counted] = [place(), frames];
    await rest(300);
    equal([place(), frames], [stopped, counted]);
    line.click();
    equal(pause.getAttribute("aria-pressed"), "false");
    await wait("movement again", () => Math.abs(place() - stopped) > 5);

    // New prices during a touch must not take away what is touched
    const round = $("#facts .round"), touch = kind => round.dispatchEvent(new page.Event(kind, { bubbles: true }));
    touch("touchstart");
    page.dispatchEvent(new page.Event("resize"));
    equal(round.isConnected, true);
    touch("touchend");
    equal(round.isConnected, false);
    const after = place();
    await wait("movement after the touch", () => Math.abs(place() - after) > 5);
  }));

test("nothing moves for those who asked for that", () => inBrowser(
  { news: today(), flags: ["--force-prefers-reduced-motion"] },
  async ({ $, all, page, wait, equal }) => {
    await wait("news", () => all("#facts .round").length);
    const line = $("#facts"), style = page.getComputedStyle(line);
    equal(all("#facts .round").length, 1);
    equal([style.maskImage, page.getComputedStyle($("#pause")).display], ["none", "none"]);
    equal(line.title, "Swipe to see more");
  }));

test("the title can be read out at every width", () => inBrowser({ news: today(), width: 669 },
  async ({ $, page, wait, equal }) => {
    const style = page.getComputedStyle($("h1"));
    equal([style.display !== "none", style.position], [true, "absolute"]);
  }));

const TERMINAL = "<script>term = { input: keys => (window.typed ??= []).push(keys) }</script>";

test("the page offers the terminal, and its buttons type", async () => {
  await inBrowser({ news: today(), terminal: TERMINAL }, async ({ $, wait }) => {
    await wait("a button", () => !$("#terminal").hidden);
  });
  await inBrowser({ file: "terminal.html", terminal: TERMINAL }, async ({ $, all, page, wait, equal, answer }) => {
    const button = name => all("nav button").find(button => button.textContent === name);
    for (const name of ["↑", "View", "Esc"]) button(name).click();
    equal($("iframe").contentWindow.typed, ["\x1b[A", "m", "\x1b"]);
    for (const button of all("nav button")) {
      const [name, label] = [button.textContent, button.getAttribute("aria-label")];
      if (/^\w/.test(name) && !label.startsWith(name)) throw new Error(`${label} does not start with ${name}`);
    }
    equal($("#message").textContent, "");
  });
});

test("a terminal that is gone or too old is reported", async () => {
  await inBrowser({ file: "terminal.html", terminal: TERMINAL, how: "off" }, async ({ $, wait }) => {
    $("nav button").click();
    await wait("a message", () => $("#message").textContent.startsWith("The terminal does not answer."));
  });
  await inBrowser({ file: "terminal.html", terminal: "<script>term = {}</script>" }, async ({ $, equal }) => {
    $("nav button").click();
    equal($("#message").textContent, "The buttons need ttyd 1.7.7 or newer on your computer.");
  });
});

});
