// The news as the program writes it. In the file, times are minutes ago. A Rust test compares
// its fields with those of the program.
import { readFileSync } from "node:fs";

const TIMES = ["written", "fetched", "published"];

export function today(change = () => {}) {
  const news = JSON.parse(readFileSync(new URL("today.json", import.meta.url), "utf8"));
  change(news);
  return JSON.parse(JSON.stringify(news), (key, value) =>
    TIMES.includes(key) && typeof value === "number" ? Date.now() - value * 60_000 : value);
}
