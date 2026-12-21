/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* PIN lock and encrypted key backup.
 *  - PIN: checked by DSH (stored there only as an Argon2id hash). While
 *    locked, DSH refuses every AI request. It locks again when Lobster AI
 *    has been idle for 5 minutes (DSH stops) or with the 🔒 button.
 *  - Backup: DSH encrypts the keys with a passphrase; this page only ever
 *    sees the encrypted file, never a key. */

/* globals $, rpc, show, setStatus, refreshStatus, start, status, settings */

"use strict";

function showLock() {
  $("pin-input").value = "";
  $("unlock-status").hidden = true;
  show("locked");
  $("pin-input").focus();
}

async function unlock(e) {
  e.preventDefault();
  const pin = $("pin-input").value;
  $("pin-input").value = "";
  if (!pin) return;
  try {
    await rpc({ type: "unlock", pin }, ["lock_state"]);
    await start();
  } catch (err) {
    setStatus($("unlock-status"), err.message, "bad");
    $("pin-input").focus();
  }
}

async function lockNow() {
  try {
    await rpc({ type: "lock" }, ["lock_state"]);
    await refreshStatus();
  } catch (e) { /* show the lock screen anyway */ }
  showLock();
}

function renderSecurity() {
  const pinSet = !!(status && status.pin_set);
  $("lock-btn").hidden = !pinSet;
  $("pin-current-row").hidden = !pinSet;
  $("pin-note").textContent = pinSet
    ? "A PIN is set. Lobster AI asks for it after 5 minutes without use, and when you press 🔒."
    : "No PIN. Anyone using this computer account can use Lobster AI and your API keys.";
  $("pin-save").textContent = pinSet ? "Change PIN" : "Set PIN";
  $("pin-remove").hidden = !pinSet;
  for (const id of ["pin-current", "pin-new", "pin-new2", "backup-pass", "backup-pass2", "restore-pass"]) $(id).value = "";
  $("backup-file").value = "";
  $("pin-status").hidden = true;
  $("backup-status").hidden = true;
}

async function savePin(remove) {
  const st = $("pin-status");
  const current = $("pin-current").value;
  const neu = remove ? "" : $("pin-new").value;
  if (!remove) {
    if (neu.length < 4 || neu.length > 32) return setStatus(st, "A PIN needs 4 to 32 characters.", "bad");
    if (neu !== $("pin-new2").value) return setStatus(st, "The two new PINs are different.", "bad");
  }
  try {
    await rpc({ type: "set_pin", current, new: neu }, ["lock_state"]);
    await refreshStatus();
    renderSecurity();
    setStatus(st, remove ? "PIN removed." : "PIN saved. You'll need it after 5 minutes without use.", "good");
  } catch (e) {
    setStatus(st, e.message, "bad");
  }
}

async function exportKeys() {
  const st = $("backup-status");
  const pass = $("backup-pass").value;
  if (pass.length < 10) return setStatus(st, "Use a passphrase of at least 10 characters.", "bad");
  if (pass !== $("backup-pass2").value) return setStatus(st, "The two passphrases are different.", "bad");
  setStatus(st, "Encrypting…");
  try {
    const r = await rpc({ type: "export_keys", passphrase: pass }, ["keys_exported"], 60000);
    $("backup-pass").value = "";
    $("backup-pass2").value = "";
    const url = URL.createObjectURL(new Blob([r.data], { type: "application/json" }));
    try {
      await browser.downloads.download({ url, filename: `lobster-keys-${new Date().toISOString().slice(0, 10)}.json`, saveAs: false, conflictAction: "uniquify" });
    } finally {
      setTimeout(() => URL.revokeObjectURL(url), 60000);
    }
    setStatus(st, `Backup of ${r.count} key${r.count === 1 ? "" : "s"} saved in your Downloads folder (lobster-keys-…json). Keep the passphrase safe: without it the file can't be opened.`, "good");
  } catch (e) {
    setStatus(st, /cancel/i.test(e.message) ? "Not saved." : e.message, "bad");
  }
}

async function importKeys() {
  const st = $("backup-status");
  const file = $("backup-file").files[0];
  if (!file) return setStatus(st, "Choose a backup file first.", "bad");
  if (file.size > 100000) return setStatus(st, "That file is too big to be a Lobster key backup.", "bad");
  const pass = $("restore-pass").value;
  setStatus(st, "Decrypting…");
  try {
    const data = await file.text();
    const r = await rpc({ type: "import_keys", data, passphrase: pass }, ["keys_imported"], 60000);
    $("restore-pass").value = "";
    $("backup-file").value = "";
    await refreshStatus();
    const names = r.providers.map(id => (status.providers.find(p => p.id === id) || { name: id }).name);
    setStatus(st, `Restored ${names.length} key${names.length === 1 ? "" : "s"}: ${names.join(", ")}.`, "good");
  } catch (e) {
    setStatus(st, e.message, "bad");
  }
}

document.addEventListener("DOMContentLoaded", () => {
  $("unlock-form").addEventListener("submit", unlock);
  $("lock-btn").addEventListener("click", lockNow);
  $("pin-save").addEventListener("click", () => savePin(false));
  $("pin-remove").addEventListener("click", () => savePin(true));
  $("backup-export").addEventListener("click", exportKeys);
  $("backup-import").addEventListener("click", importKeys);
  $("agent-badge").addEventListener("click", () => setMode("agent"));
});
