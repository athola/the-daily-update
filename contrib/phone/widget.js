// The Daily Update as a widget, for the app Scriptable on iPhone and iPad.
//
// Run it once in Scriptable and enter the address of the page. Then add a Scriptable widget
// to the Home or Lock Screen and choose this script. Its parameter can name a view:
// For you, Rising, Latest or Projects.

const KEY = "daily-update-address";
const HOUR = 3600 * 1000;
// How many stories fit
const ROWS = { small: 1, medium: 2, large: 5, extraLarge: 10, extraLargePortrait: 9 };
const color = (light, dark) => Color.dynamic(new Color(light), new Color(dark));
const GROUND = color("#ffffff", "#14191b");
const INK = color("#14201f", "#e8eeee");
const GRAY = color("#5a6769", "#98a6a8");
const ACCENT = color("#0b5c6b", "#6fcfdf");
const BAD = color("#a8321f", "#ff9c8a");
const TRACK = color("#dde5e7", "#2c3639");

async function askForAddress() {
  const alert = new Alert();
  alert.title = "The Daily Update";
  alert.message = "Address of the page, as Tailscale shows it";
  alert.addTextField("https://", Keychain.contains(KEY) ? Keychain.get(KEY) : "");
  alert.addAction("Save");
  alert.addCancelAction("Cancel");
  if ((await alert.presentAlert()) === -1) return;
  const address = alert.textFieldValue(0).trim().replace(/\/+$/, "");
  if (address) Keychain.set(KEY, address);
}

// The news. A widget shows what was saved the last time if the computer does not answer, but in
// the app that would hide a wrong address.
async function load(address, isWidget) {
  const files = FileManager.local();
  const saved = files.joinPath(files.cacheDirectory(), "daily-update.json");
  try {
    const request = new Request(`${address}/today.json`);
    request.timeoutInterval = 10;
    const today = await request.loadJSON();
    if (!today.views?.length) throw new Error("this address has no news");
    files.writeString(saved, JSON.stringify({ address, today }));
    return today;
  } catch (error) {
    if (isWidget && files.fileExists(saved)) {
      const last = JSON.parse(files.readString(saved));
      if (last.address === address) return last.today;
    }
    throw error;
  }
}

function age(time) {
  const hours = Math.floor((Date.now() - time) / HOUR);
  if (hours < 1) return `${Math.max(0, Math.floor((Date.now() - time) / 60000))}m`;
  return hours < 48 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
}

// " · 5h old" if that is worth a word. The time is null if nothing was ever fetched.
function oldness(time) {
  if (time === null) return " · never updated";
  return Date.now() - time > 2 * HOUR ? ` · ${age(time)} old` : "";
}

// A page from before `fetched` was added tells only when it was written
const fetched = (today) => (today.fetched === undefined ? today.written : today.fetched);

function alertOf({ weather }) {
  if (weather?.alert) return `⚠ ${weather.alert}${oldness(weather.fetched ?? Date.now())}`;
  return weather?.alerts_unknown ? "⚠ Weather alerts unknown" : "";
}

function text(parent, words, font, ink = INK, lines = 1) {
  const element = parent.addText(words);
  element.font = font;
  element.textColor = ink;
  element.lineLimit = lines;
  return element;
}

// Fills with the pace of a story. It is full only where the app calls the story rising, which
// takes more than pace.
function paceBar(parent, { pace, rising }, risingPace, height) {
  const track = parent.addStack();
  track.layoutVertically();
  track.size = new Size(5, height);
  track.cornerRadius = 2.5;
  track.backgroundColor = TRACK;
  track.addSpacer();
  if (!pace) return;
  const fill = track.addStack();
  fill.size = new Size(5, Math.max(5, height * (rising ? 1 : Math.min(0.8, pace / risingPace))));
  fill.cornerRadius = 2.5;
  fill.backgroundColor = ACCENT;
}

function addStory(parent, story, { height, lines, risingPace }) {
  const row = parent.addStack();
  row.centerAlignContent();
  if (story.url) row.url = story.url;
  paceBar(row, story, risingPace, height);
  row.addSpacer(9);
  const words = row.addStack();
  words.layoutVertically();
  text(words, story.title, Font.semiboldSystemFont(13), INK, lines);
  words.addSpacer(2);
  // Without a date from the source it is only known when the app first saw the story
  const when = (story.dated === false ? "~" : "") + age(story.published);
  const about = `${story.rising ? "↑ " : ""}${story.source} · ${when}`;
  text(words, about, Font.systemFont(11), story.rising ? ACCENT : GRAY);
  row.addSpacer();
}

function markets({ weather, stocks }) {
  const parts = [];
  if (weather?.fahrenheit != null) {
    const old = Date.now() - weather.fetched > 2 * HOUR ? ` (${age(weather.fetched)})` : "";
    parts.push(`${Math.round(weather.fahrenheit)}°F${old}`);
  }
  for (const { symbol, change_percent: change } of stocks) {
    if (change != null) parts.push(`${symbol} ${change < 0 ? "−" : "+"}${Math.abs(change).toFixed(1)}%`);
  }
  return parts.slice(0, 5).join("   ");
}

function homeScreen(widget, family, view, today) {
  const { name, stories } = view;
  widget.backgroundColor = GROUND;
  widget.setPadding(14, 14, 14, 14);
  const header = widget.addStack();
  header.centerAlignContent();
  text(header, name, Font.boldSystemFont(13), ACCENT);
  header.addSpacer();
  const problems = today.problems?.length ? ` ⚠ ${today.problems.length}` : "";
  const state = (oldness(fetched(today)).replace(" · ", "") + problems).trim();
  if (state) text(header, state, Font.systemFont(11), GRAY);
  const alert = alertOf(today);
  if (alert) {
    widget.addSpacer(2);
    text(widget, alert, Font.semiboldSystemFont(11), BAD);
  }

  const small = family === "small";
  const shown = stories.slice(0, ROWS[family]);
  if (small && shown[0]?.url) widget.url = shown[0].url;
  const columns = family === "extraLarge" ? 2 : 1;
  for (let first = 0; first < shown.length; first += columns) {
    widget.addSpacer();
    const line = columns > 1 ? widget.addStack() : widget;
    for (const [index, story] of shown.slice(first, first + columns).entries()) {
      if (index) line.addSpacer(20);
      // Stories end in a spacer, so two in a line share its width equally
      const size = small ? { height: alert ? 80 : 96, lines: alert ? 4 : 5 } : { height: 44, lines: 2 };
      addStory(line, story, { ...size, risingPace: today.rising_pace ?? 3 });
    }
  }
  if (!shown.length) {
    widget.addSpacer();
    text(widget, view.empty ?? "No stories in this view", Font.systemFont(13), GRAY, small ? 5 : 3);
  }
  widget.addSpacer();
  const line = markets(today);
  if (ROWS[family] >= 5 && line) text(widget, line, Font.mediumSystemFont(11), GRAY);
}

function lockScreen(widget, family, { name, stories, empty }, today) {
  const rising = stories.filter((story) => story.rising).length;
  const alert = alertOf(today);
  const old = oldness(fetched(today));
  if (family === "accessoryInline") {
    widget.addText(alert || `${rising} rising in the news${old}`);
  } else if (family === "accessoryCircular") {
    widget.addAccessoryWidgetBackground = true;
    const number = widget.addText(alert ? "⚠" : `↑${rising}`);
    number.font = Font.boldSystemFont(20);
    number.centerAlignText();
    if (!old) return;
    const since = widget.addText(fetched(today) === null ? "never" : age(fetched(today)));
    since.font = Font.systemFont(10);
    since.centerAlignText();
  } else {
    const head = widget.addText(alert || name + old);
    head.font = Font.semiboldSystemFont(12);
    head.lineLimit = 1;
    const title = widget.addText(stories[0]?.title ?? empty ?? "No stories");
    title.font = Font.systemFont(12);
    title.lineLimit = 3;
  }
}

async function build(family, isWidget) {
  const widget = new ListWidget();
  widget.refreshAfterDate = new Date(Date.now() + HOUR / 2);
  try {
    if (!Keychain.contains(KEY)) throw new Error("Run this script in Scriptable first");
    const address = Keychain.get(KEY);
    widget.url = address;
    const today = await load(address, isWidget);
    const wanted = (args.widgetParameter ?? "").trim().toLowerCase();
    const view = today.views.find(({ name }) => name.toLowerCase() === wanted);
    if (wanted && !view) throw new Error(`There is no view "${wanted}"`);
    const draw = family.startsWith("accessory") ? lockScreen : homeScreen;
    draw(widget, family, view ?? today.views[0], today);
  } catch (error) {
    widget.addText(`No news: ${error.message}`).font = Font.systemFont(12);
  }
  return widget;
}

if (config.runsInWidget) {
  Script.setWidget(await build(config.widgetFamily, true));
} else {
  await askForAddress();
  await (await build("large", false)).presentLarge();
}
Script.complete();
