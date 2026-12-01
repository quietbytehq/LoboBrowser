/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this file,
 * You can obtain one at http://mozilla.org/MPL/2.0/. */

"use strict";

// Theme comes from the address (?theme=neon|pastel|holo), set by the browser.
const theme = new URLSearchParams(location.search).get("theme");
if (["neon", "pastel", "holo"].includes(theme)) document.documentElement.dataset.theme = theme;

// Greeting by time of day, clock and date, updated once a minute.
const VIBES = ["what's the vibe?", "what are we building?", "where to next?", "let's get it.", "ask me anything."];
document.getElementById("vibe").textContent = VIBES[new Date().getDate() % VIBES.length];
const timeEl = document.getElementById("time");
const dateEl = document.getElementById("date");
const greetEl = document.getElementById("greeting");
function tick() {
  const now = new Date();
  const h = now.getHours();
  greetEl.textContent = h < 5 ? "Up late?" : h < 12 ? "Good morning," : h < 17 ? "Hey there," : "Good evening,";
  timeEl.textContent = now.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  dateEl.textContent = now.toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" });
}
tick();
setTimeout(() => { tick(); setInterval(tick, 60000); }, (60 - new Date().getSeconds()) * 1000);

// Search box: an address goes straight to the site, anything else to the search engine.
const form = document.querySelector(".search");
const q = document.getElementById("q");
form.addEventListener("submit", event => {
  const text = q.value.trim();
  if (!text) { event.preventDefault(); return; }
  const looksLikeUrl = /^(https?:\/\/)?[\w-]+(\.[\w-]+)+(:\d+)?(\/\S*)?$/i.test(text) && !/\s/.test(text);
  if (looksLikeUrl) {
    event.preventDefault();
    location.href = /^https?:\/\//i.test(text) ? text : "https://" + text;
  }
});
