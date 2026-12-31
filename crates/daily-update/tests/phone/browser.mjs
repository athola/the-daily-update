// Opens a page of the program in Chrome and runs a test in it, without any package. The test
// sits in a page around it from the same address, so it can click and look inside.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { delimiter, join } from "node:path";

const PAGES = new URL("../../phone/", import.meta.url);

function findChrome() {
  if (process.env.CHROME) return process.env.CHROME;
  const names = ["google-chrome", "chromium", "chromium-browser", "chrome"];
  const found = process.env.PATH.split(delimiter).flatMap(folder => names.map(name => join(folder, name)));
  found.push("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
  const playwright = join(homedir(), ".cache/ms-playwright");
  if (existsSync(playwright)) {
    for (const name of readdirSync(playwright)) found.push(join(playwright, name, "chrome-linux/chrome"));
  }
  const chrome = found.find(existsSync);
  if (!chrome) throw new Error("Chrome or Chromium is needed. Set CHROME to its path.");
  return chrome;
}

// Runs in the page around the tested one
async function around(test, width) {
  const wait = async (what, isSo) => {
    for (let tries = 0; tries < 250; tries++) {
      if (isSo()) return;
      await new Promise(done => setTimeout(done, 20));
    }
    throw new Error("Still not: " + what);
  };
  const equal = (is, wanted) => {
    const [a, b] = [is, wanted].map(value => JSON.stringify(value));
    if (a !== b) throw new Error(`${a} is not ${b}`);
  };
  const frame = document.querySelector("iframe");
  frame.width = width;
  let result = "passed";
  try {
    const page = frame.contentWindow;
    await test({
      page, wait, equal, frame,
      $: selector => page.document.querySelector(selector),
      all: selector => [...page.document.querySelectorAll(selector)],
      answer: how => fetch("/how", { method: "POST", body: how }),
    });
  } catch (error) {
    result = error.stack;
  }
  await fetch("/result", { method: "POST", body: result });
}

const read = request => new Promise(done => {
  let body = "";
  request.on("data", part => body += part).on("end", () => done(body));
});

export async function inBrowser({ file = "index.html", news, how = "news", width = 382, flags = [], terminal }, test) {
  let finish;
  const result = new Promise(done => finish = done);
  const server = createServer(async (request, response) => {
    const send = (type, body, status = 200) => response.writeHead(status, { "content-type": `${type}; charset=utf-8` }).end(body);
    const path = request.url.slice(1);
    if (path === "how") { how = await read(request); send("text/plain", ""); }
    else if (path === "result") { finish(await read(request)); send("text/plain", ""); }
    else if (path === "today.json") {
      if (how === "news") send("application/json", JSON.stringify(news));
      else if (how === "error") send("text/plain", "", 502);
      else if (how === "nonsense") send("text/html", "<p>Sign in");
      else if (how === "off") request.socket.destroy();
    } else if (path === "terminal/") {
      if (terminal === undefined || how === "off") send("text/plain", "", 404);
      else send("text/html", terminal);
    } else if (path === "around") {
      send("text/html", `<iframe src="${file}" height="800"></iframe>
        <script>onload = () => (${around})(${test}, ${width})</script>`);
    } else if (existsSync(new URL(path, PAGES)) && path) {
      send(path.endsWith(".html") ? "text/html" : "application/octet-stream", readFileSync(new URL(path, PAGES)));
    } else send("text/plain", "", 404);
  });
  await new Promise(done => server.listen(0, "127.0.0.1", done));
  const profile = mkdtempSync(join(tmpdir(), "daily-update-chrome-"));
  const chrome = spawn(findChrome(), [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run", `--user-data-dir=${profile}`,
    "--disable-background-networking", "--window-size=1200,900", ...flags,
    `http://127.0.0.1:${server.address().port}/around`,
  ], { stdio: "ignore" });
  const ended = new Promise(done => chrome.on("close", done).on("error", done));
  const limit = setTimeout(finish, 40_000, "The browser did not finish");
  try {
    const said = await Promise.race([result, ended.then(() => "The browser closed")]);
    if (said !== "passed") throw new Error(said);
  } finally {
    clearTimeout(limit);
    chrome.kill();
    await ended;
    server.closeAllConnections();
    server.close();
    rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}
