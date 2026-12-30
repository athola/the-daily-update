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

// The news, or what was saved the last time if the computer does not answer
async function load(address) {
  const files = FileManager.local();
  const saved = files.joinPath(files.cacheDirectory(), "daily-update.json");
  try {
    const request = new Request(`${address}/today.json`);
    request.timeoutInterval = 10;
    const today = await request.loadJSON();
    if (!Array.isArray(today.views)) throw new Error("Not the news");
    files.writeString(saved, JSON.stringify(today));
    return today;
  } catch (error) {
    if (files.fileExists(saved)) return JSON.parse(files.readString(saved));
    throw error;
  }
}

function age(time) {
  const hours = Math.floor((Date.now() - time) / HOUR);
  if (hours < 1) return `${Math.max(0, Math.floor((Date.now() - time) / 60000))}m`;
  return hours < 48 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
}

function text(parent, words, font, ink = INK, lines = 1) {
  const element = parent.addText(words);
  element.font = font;
  element.textColor = ink;
  element.lineLimit = lines;
  return element;
}

// Fills with the pace of a story, and is full where the app calls it rising
function paceBar(parent, pace, height) {
  const track = parent.addStack();
  track.layoutVertically();
  track.size = new Size(5, height);
  track.cornerRadius = 2.5;
  track.backgroundColor = TRACK;
  track.addSpacer();
  if (!pace) return;
  const fill = track.addStack();
  fill.size = new Size(5, Math.max(5, height * Math.min(1, pace / 3)));
  fill.cornerRadius = 2.5;
  fill.backgroundColor = ACCENT;
}

function addStory(parent, story, { height, lines }) {
  const row = parent.addStack();
  row.centerAlignContent();
  if (story.url) row.url = story.url;
  paceBar(row, story.pace, height);
  row.addSpacer(9);
  const words = row.addStack();
  words.layoutVertically();
  text(words, story.title, Font.semiboldSystemFont(13), INK, lines);
  words.addSpacer(2);
  const about = `${story.rising ? "↑ " : ""}${story.source} · ${age(story.published)}`;
  text(words, about, Font.systemFont(11), story.rising ? ACCENT : GRAY);
  row.addSpacer();
}

function markets({ weather, stocks }) {
  const parts = [];
  if (weather?.alert) parts.push(`⚠ ${weather.alert}`);
  if (weather?.fahrenheit != null) parts.push(`${Math.round(weather.fahrenheit)}°F`);
  for (const { symbol, change_percent: change } of stocks) {
    if (change != null) parts.push(`${symbol} ${change < 0 ? "−" : "+"}${Math.abs(change).toFixed(1)}%`);
  }
  return parts.slice(0, 5).join("   ");
}

function homeScreen(widget, family, name, stories, today) {
  widget.backgroundColor = GROUND;
  widget.setPadding(14, 14, 14, 14);
  const header = widget.addStack();
  header.centerAlignContent();
  text(header, name, Font.boldSystemFont(13), ACCENT);
  header.addSpacer();
  if (Date.now() - today.written > 2 * HOUR) {
    text(header, `${age(today.written)} old`, Font.systemFont(11), GRAY);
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
      addStory(line, story, { height: small ? 96 : 44, lines: small ? 5 : 2 });
    }
  }
  if (!shown.length) {
    widget.addSpacer();
    text(widget, "No stories in this view", Font.systemFont(13), GRAY, 2);
  }
  widget.addSpacer();
  const line = markets(today);
  if (ROWS[family] >= 5 && line) text(widget, line, Font.mediumSystemFont(11), GRAY);
}

function lockScreen(widget, family, name, stories) {
  const rising = stories.filter((story) => story.rising).length;
  if (family === "accessoryInline") {
    widget.addText(`${rising} rising in the news`);
  } else if (family === "accessoryCircular") {
    widget.addAccessoryWidgetBackground = true;
    const number = widget.addText(`↑${rising}`);
    number.font = Font.boldSystemFont(20);
    number.centerAlignText();
  } else {
    widget.addText(name).font = Font.semiboldSystemFont(12);
    const title = widget.addText(stories[0]?.title ?? "No stories");
    title.font = Font.systemFont(12);
    title.lineLimit = 3;
  }
}

async function build(family) {
  const widget = new ListWidget();
  widget.refreshAfterDate = new Date(Date.now() + HOUR / 2);
  try {
    if (!Keychain.contains(KEY)) throw new Error("Run this script in Scriptable first");
    const address = Keychain.get(KEY);
    widget.url = address;
    const today = await load(address);
    const wanted = (args.widgetParameter ?? "").trim().toLowerCase();
    const view = today.views.find(({ name }) => name.toLowerCase() === wanted);
    if (wanted && !view) throw new Error(`There is no view "${wanted}"`);
    const { name, stories } = view ?? today.views[0];
    const draw = family.startsWith("accessory") ? lockScreen : homeScreen;
    draw(widget, family, name, stories, today);
  } catch (error) {
    widget.addText(`No news: ${error.message}`).font = Font.systemFont(12);
  }
  return widget;
}

if (config.runsInWidget) {
  Script.setWidget(await build(config.widgetFamily));
} else {
  await askForAddress();
  await (await build("large")).presentLarge();
}
Script.complete();
