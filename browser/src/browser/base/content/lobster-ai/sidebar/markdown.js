/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* A small Markdown renderer that builds DOM nodes directly. Model output is
 * untrusted (a page can steer what a model writes), so nothing here ever goes
 * through innerHTML, and links are limited to http and https. */

"use strict";

function renderInline(text, parent) {
  const re = /(\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|\*([^*\s][^*]*)\*|_([^_\s][^_]*)_)/g;
  let last = 0;
  let m;
  while ((m = re.exec(text))) {
    if (m.index > last) parent.append(text.slice(last, m.index));
    let el;
    if (m[2] !== undefined) {
      el = document.createElement("strong");
      el.textContent = m[2];
    } else if (m[3] !== undefined) {
      el = document.createElement("code");
      el.textContent = m[3];
    } else if (m[4] !== undefined) {
      el = document.createElement("a");
      el.textContent = m[4];
      el.href = m[5];
      el.target = "_blank";
      el.rel = "noopener noreferrer";
      el.title = m[5];
    } else {
      el = document.createElement("em");
      el.textContent = m[6] !== undefined ? m[6] : m[7];
    }
    parent.append(el);
    last = re.lastIndex;
  }
  if (last < text.length) parent.append(text.slice(last));
}

function renderMarkdown(source) {
  const root = document.createDocumentFragment();
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  let list = null;
  let para = null;
  let code = null;

  const closeBlocks = () => { list = null; para = null; };

  for (const line of lines) {
    if (code) {
      if (/^\s*```/.test(line)) { code = null; continue; }
      code.textContent += (code.textContent ? "\n" : "") + line;
      continue;
    }
    if (/^\s*```/.test(line)) {
      closeBlocks();
      const pre = document.createElement("pre");
      code = document.createElement("code");
      pre.append(code);
      root.append(pre);
      continue;
    }
    if (!line.trim()) { closeBlocks(); continue; }

    const heading = /^(#{1,4})\s+(.*)$/.exec(line);
    if (heading) {
      closeBlocks();
      const h = document.createElement("h" + Math.min(heading[1].length + 2, 6));
      renderInline(heading[2], h);
      root.append(h);
      continue;
    }

    const bullet = /^\s*[-*•]\s+(.*)$/.exec(line);
    const numbered = /^\s*\d+[.)]\s+(.*)$/.exec(line);
    if (bullet || numbered) {
      const tag = bullet ? "UL" : "OL";
      if (!list || list.tagName !== tag) {
        para = null;
        list = document.createElement(tag.toLowerCase());
        root.append(list);
      }
      const li = document.createElement("li");
      renderInline((bullet || numbered)[1], li);
      list.append(li);
      continue;
    }

    list = null;
    if (!para) {
      para = document.createElement("p");
      root.append(para);
    } else {
      para.append(document.createElement("br"));
    }
    renderInline(line, para);
  }
  return root;
}
