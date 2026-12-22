// Rappy web admin console. Server data is always inserted with textContent, never as HTML.
"use strict";

const $ = (s) => document.querySelector(s);
let state = { players: [], teams: [], lobbies: [] };
let poll = null;
let logSource = null;
const history = [];
let historyAt = 0;
let commands = [];
let events = [];
let suggestions = [];
let picked = -1;
let itemPlayer = null;

function el(tag, attrs = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") e.className = v;
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v);
  }
  for (const c of children) e.append(c instanceof Node ? c : document.createTextNode(c ?? ""));
  return e;
}

async function api(path, body) {
  const init = body === undefined
    ? { credentials: "same-origin" }
    : { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };
  const r = await fetch(path, init);
  if (r.status === 401 && path !== "/api/login") {
    showLogin();
    throw new Error("logged out");
  }
  const data = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(data.error || r.statusText);
  return data;
}

// --- login ---------------------------------------------------------------------------------------------------------

function showLogin() {
  clearInterval(poll);
  if (logSource) logSource.close();
  $("#app").hidden = true;
  $("#logout").hidden = true;
  $("#login").hidden = false;
  $("#summary").textContent = "";
  $("#password").focus();
}

async function showApp() {
  const s = await api("/api/session");
  $("#server").textContent = s.server;
  document.title = `${s.server} console`;
  $("#login").hidden = true;
  $("#app").hidden = false;
  $("#logout").hidden = false;
  refresh();
  poll = setInterval(refresh, 3000);
  openLog();
  api("/api/commands").then((r) => { commands = r.commands; events = [...new Set(r.events)]; }).catch(() => {});
}

$("#login-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("#login-error").textContent = "";
  try {
    await api("/api/login", { password: $("#password").value });
    $("#password").value = "";
    await showApp();
  } catch (err) {
    $("#login-error").textContent = err.message;
  }
});

$("#logout").addEventListener("click", async () => {
  await api("/api/logout", {}).catch(() => {});
  showLogin();
});

// --- tabs ----------------------------------------------------------------------------------------------------------

function showTab(name) {
  for (const t of document.querySelectorAll("[role=tab]")) {
    const on = t.dataset.tab === name;
    t.setAttribute("aria-selected", on);
    $(`#tab-${t.dataset.tab}`).hidden = !on;
  }
  if (name === "config" && !$("#config").value) loadConfig();
  if (name === "items") renderItems();
  if (name === "console") $("#command").focus();
}

for (const tab of document.querySelectorAll("[role=tab]")) {
  tab.addEventListener("click", () => showTab(tab.dataset.tab));
}

// --- players and teams ---------------------------------------------------------------------------------------------

async function refresh() {
  try {
    state = await api("/api/state");
  } catch {
    return;
  }
  const players = state.players;
  const teams = new Map(state.teams.map((t) => [t.id, t]));
  const names = new Map(players.map((p) => [p.guild_card, p.name || `#${p.guild_card}`]));
  $("#summary").textContent = `${players.length} online · ${state.teams.length} teams`;

  const body = $("#players");
  body.replaceChildren(...players.map((p) => {
    const team = p.team != null ? teams.get(p.team) : null;
    const quest = team && team.quest ? `${team.quest.name}${team.quest.loading ? " (loading)" : ""}` : "";
    const character = p.level ? `Lv ${p.level} ${p.class} · ${p.section_id}` : "";
    return el("tr", {},
      el("td", {}, p.name || "(no character yet)",
        el("div", { class: "gc" }, `guild card ${p.guild_card}${p.muted ? " · muted" : ""}`),
        p.item_warnings ? el("div", { class: "warn" }, `${p.item_warnings} item warning${p.item_warnings === 1 ? "" : "s"}`) : ""),
      el("td", {}, character),
      el("td", {}, p.place),
      el("td", {}, p.floor || ""),
      el("td", {}, quest),
      el("td", {}, p.ip),
      el("td", {}, el("div", { class: "actions" },
        button("Message", () => ask(`Message to ${p.name}:`, (t) => run(`msg ${p.guild_card} ${t}`))),
        team ? button("Unstick", () => confirmRun(`Warp ${p.name} back to ${team.episode === 2 ? "the Lab" : "Pioneer 2"}?`, `warp ${p.guild_card} 0`)) : "",
        team ? button("Items", () => { itemPlayer = p.guild_card; showTab("items"); }) : "",
        button("Kick", () => confirmRun(`Kick ${p.name}? They can reconnect.`, `kick ${p.guild_card}`)),
        p.muted ? button("Unmute", () => run(`unmute ${p.guild_card}`)) : button("Mute", () => askHours(p, "mute")),
        button("Ban", () => askHours(p, "ban"), "danger"),
      )),
    );
  }));
  $("#no-players").hidden = players.length > 0;

  $("#teams").replaceChildren(...state.teams.map((t) => {
    const quest = t.quest
      ? el("p", {}, `Quest: ${t.quest.name} (#${t.quest.number}, ${t.quest.category})`,
          el("span", { class: `badge ${t.quest.loading ? "loading" : "running"}` }, t.quest.loading ? "loading" : "running"))
      : el("p", { class: "muted" }, "No quest running");
    const members = t.players.map((gc, i) => {
      const p = players.find((x) => x.guild_card === gc);
      return el("li", {}, `${names.get(gc) ?? gc}${i === 0 ? " (leader)" : ""}${p && p.floor ? ` · ${p.floor}` : ""}`);
    });
    return el("div", { class: "card" },
      el("h3", {}, t.name, t.locked ? el("span", { class: "badge locked" }, "locked") : "",
        t.solo ? el("span", { class: "badge locked" }, "one person") : ""),
      el("div", { class: "muted" }, `Episode ${t.episode} · ${t.difficulty} · ${t.mode} · ${t.section_id}${t.event !== "none" ? ` · ${t.event}` : ""} · ${t.floor_items} item${t.floor_items === 1 ? "" : "s"} on the floor`),
      quest,
      el("ul", {}, ...members));
  }));
  $("#no-teams").hidden = state.teams.length > 0;

  if (!$("#tab-items").hidden) renderItems();

  $("#lobbies").replaceChildren(...state.lobbies
    .filter((l) => l.players > 0 || l.event !== "none")
    .map((l) => el("span", { class: "chip" }, `Lobby ${l.number}: ${l.players} player${l.players === 1 ? "" : "s"}${l.event !== "none" ? ` · ${l.event}` : ""}`)));
}

// --- items: inventories and suspicious activity ---------------------------------------------------------------

async function renderItems() {
  const inTeams = state.players.filter((p) => p.team != null);
  const select = $("#item-player");
  if (itemPlayer == null || !inTeams.some((p) => p.guild_card === itemPlayer)) {
    itemPlayer = inTeams.length ? inTeams[0].guild_card : null;
  }
  select.replaceChildren(...inTeams.map((p) => {
    const o = el("option", { value: p.guild_card }, `${p.name} (guild card ${p.guild_card}) · ${p.place}`);
    if (p.guild_card === itemPlayer) o.selected = true;
    return o;
  }));
  select.disabled = inTeams.length === 0;

  const mode = state.item_enforce ? "Blocking: commands that do not add up are dropped."
    : "Watching: problems are logged, not blocked ([items] enforce = true blocks them).";
  $("#item-mode").textContent = mode;
  const warnings = state.item_warnings || [];
  $("#warnings").replaceChildren(...warnings.map((w) => el("tr", {},
    el("td", {}, new Date(w.at * 1000).toLocaleTimeString()),
    el("td", {}, w.player || "?", el("div", { class: "gc" }, `guild card ${w.guild_card}`)),
    el("td", {}, w.team),
    el("td", {}, w.reason),
    el("td", {}, el("span", { class: `badge ${w.blocked ? "blocked" : "logged"}` }, w.blocked ? "blocked" : "logged")),
  )));
  $("#no-warnings").hidden = warnings.length > 0;

  if (itemPlayer == null) {
    $("#inventory").replaceChildren();
    $("#item-note").textContent = "Items are tracked for players in teams; nobody is in one right now.";
    return;
  }
  try {
    const r = await api(`/api/inventory/${itemPlayer}`);
    $("#item-note").textContent = r.note || (r.items.length ? `${r.items.length} item${r.items.length === 1 ? "" : "s"}` : "Empty inventory.");
    $("#inventory").replaceChildren(...r.items.map((i) => el("tr", {},
      el("td", {}, i.name),
      el("td", {}, i.kind),
      el("td", {}, i.count != null ? String(i.count) : ""),
      el("td", { class: "mono" }, i.id),
      el("td", { class: "mono" }, i.hex),
    )));
  } catch (err) {
    $("#item-note").textContent = err.message;
  }
}

$("#item-player").addEventListener("change", (e) => {
  itemPlayer = Number(e.target.value);
  renderItems();
});

function button(label, onclick, extra = "") {
  return el("button", { class: `small ${extra}`.trim(), type: "button", onclick }, label);
}

function ask(question, then) {
  const answer = prompt(question);
  if (answer && answer.trim()) then(answer.trim());
}

function askHours(p, what) {
  const hours = prompt(`${what === "ban" ? "Ban" : "Mute"} ${p.name} for how many hours? (empty = permanent)`, "24");
  if (hours === null) return;
  if (hours.trim() && !/^\d+$/.test(hours.trim())) return alert("Hours must be a whole number.");
  const reason = prompt("Reason (kept in the audit log):", "") ?? "";
  run(`${what} ${p.guild_card} ${hours.trim()} ${reason}`.replace(/\s+/g, " ").trim());
}

function confirmRun(question, command) {
  if (confirm(question)) run(command);
}

// --- console -------------------------------------------------------------------------------------------------------

function addLog(text, cls) {
  const log = $("#log");
  const level = cls || (text.match(/\b(TRACE|DEBUG|INFO|WARN|ERROR)\b/) || [])[1] || "INFO";
  const line = el("div", { class: level }, text);
  const filter = $("#filter").value.toLowerCase();
  line.hidden = filter && !text.toLowerCase().includes(filter);
  log.append(line);
  while (log.childElementCount > 2000) log.firstElementChild.remove();
  if ($("#follow").checked) log.scrollTop = log.scrollHeight;
}

function openLog() {
  if (logSource) logSource.close();
  $("#log").replaceChildren();
  logSource = new EventSource("/api/log");
  logSource.onmessage = (e) => addLog(e.data);
  logSource.onerror = () => addLog("[log connection lost; retrying]", "WARN");
}

$("#filter").addEventListener("input", () => {
  const f = $("#filter").value.toLowerCase();
  for (const line of $("#log").children) line.hidden = f && !line.textContent.toLowerCase().includes(f);
});
$("#clear").addEventListener("click", () => $("#log").replaceChildren());

async function run(line) {
  addLog(`> ${line}`, "cmd");
  try {
    const r = await api("/api/command", { line });
    for (const l of (r.output || "").split("\n")) if (l) addLog(l, "out");
  } catch (err) {
    addLog(`error: ${err.message}`, "ERROR");
  }
  refresh();
}

$("#command-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const line = $("#command").value.trim();
  if (!line) return;
  history.push(line);
  historyAt = history.length;
  $("#command").value = "";
  hideSuggestions();
  run(line);
});

// --- autocomplete: command names, then each argument (players for <who>, event names, roles) --------------------

/** `kick <who> [reason]` -> ["kick", "<who>", "[reason]"]; `<address or net>` stays one token. */
const tokens = (usage) => usage.match(/<[^>]*>|\[[^\]]*\]|\S+/g) || [];

function suggestFor(value) {
  const words = value.replace(/^\s+/, "").split(" ");
  const partial = words[words.length - 1].toLowerCase();
  if (words.length === 1) {
    if (!partial) return [];
    return commands
      .filter((c) => tokens(c.usage)[0].startsWith(partial))
      .map((c) => ({ complete: tokens(c.usage)[0] + (tokens(c.usage).length > 1 ? " " : ""), label: c.usage, about: c.about }));
  }
  const def = commands.find((c) => tokens(c.usage)[0] === words[0]);
  if (!def) return [];
  const param = tokens(def.usage)[words.length - 1];
  if (!param) return [];
  const before = words.slice(0, -1).join(" ") + " ";
  let options;
  if (param === "<who>") {
    options = state.players.filter((p) => p.name).map((p) => ({
      value: /\s/.test(p.name) ? String(p.guild_card) : p.name,
      label: `${p.name} (guild card ${p.guild_card})`,
      about: p.place,
    }));
  } else if (words[0] === "event" && param === "<name>") {
    options = events.map((e) => ({ value: e, label: e, about: "holiday event" }));
  } else if (param === "<player|moderator>") {
    options = ["player", "moderator"].map((r) => ({ value: r, label: r, about: "role" }));
  } else if (param === "add") {
    options = [{ value: "add", label: "add", about: def.about }];
  } else {
    return [{ hint: true, label: param, about: param.startsWith("[") ? "optional" : "type it" }];
  }
  return options
    .filter((o) => o.value.toLowerCase().startsWith(partial))
    .map((o) => ({ complete: `${before}${o.value} `, label: o.label, about: o.about }));
}

function showSuggestions() {
  const input = $("#command");
  suggestions = suggestFor(input.value).slice(0, 12);
  picked = -1;
  const list = $("#suggest");
  list.replaceChildren(...suggestions.map((s, i) => {
    const li = el("li", { id: `suggest-${i}`, role: "option", "aria-selected": "false" },
      el("span", { class: "label" }, s.label), el("span", { class: "about" }, s.about || ""));
    if (s.hint) li.setAttribute("aria-disabled", "true");
    li.addEventListener("mousedown", (e) => { e.preventDefault(); complete(i); });
    return li;
  }));
  const open = suggestions.length > 0;
  list.hidden = !open;
  input.setAttribute("aria-expanded", open);
  input.removeAttribute("aria-activedescendant");
}

function hideSuggestions() {
  suggestions = [];
  $("#suggest").hidden = true;
  $("#command").setAttribute("aria-expanded", "false");
}

function pick(i) {
  picked = i;
  for (const [n, li] of [...$("#suggest").children].entries()) li.setAttribute("aria-selected", n === i);
  const li = $(`#suggest-${i}`);
  if (li) { li.scrollIntoView({ block: "nearest" }); $("#command").setAttribute("aria-activedescendant", li.id); }
}

/** Put suggestion `i` (or the first one that completes) into the box. */
function complete(i) {
  const s = suggestions[i] ?? suggestions.find((x) => !x.hint);
  if (!s || s.hint) return false;
  $("#command").value = s.complete;
  $("#command").focus();
  showSuggestions();
  return true;
}

$("#command").addEventListener("input", showSuggestions);
$("#command").addEventListener("blur", hideSuggestions);

$("#command").addEventListener("keydown", (e) => {
  const open = suggestions.length > 0;
  if (e.key === "Tab" && open) {
    if (complete(picked)) e.preventDefault();
  } else if (e.key === "Enter" && open && picked >= 0 && !suggestions[picked].hint) {
    e.preventDefault();
    complete(picked);
  } else if (e.key === "Escape" && open) {
    e.preventDefault();
    hideSuggestions();
  } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && open) {
    e.preventDefault();
    const n = suggestions.length;
    pick(e.key === "ArrowDown" ? (picked + 1) % n : (picked - 1 + n) % n);
  } else if (e.key === "ArrowUp" && historyAt > 0) {
    historyAt--; $("#command").value = history[historyAt]; e.preventDefault();
  } else if (e.key === "ArrowDown") {
    historyAt = Math.min(history.length, historyAt + 1); $("#command").value = history[historyAt] ?? ""; e.preventDefault();
  }
});

// --- config --------------------------------------------------------------------------------------------------------

async function loadConfig() {
  try {
    const c = await api("/api/config");
    $("#config-path").textContent = c.path;
    $("#config").value = c.text;
    status("", "");
  } catch (err) {
    status(err.message, "bad");
  }
}

function status(text, cls) {
  const s = $("#config-status");
  s.textContent = text;
  s.className = cls;
}

async function checkConfig(save) {
  if (save && !confirm("Save the config? The server picks it up within about 10 seconds.")) return;
  try {
    const r = await api("/api/config", { text: $("#config").value, save });
    if (!r.ok) status(r.error, "bad");
    else status(save ? "Saved. Reloadable settings apply within about 10 seconds." : "Looks good.", "ok");
  } catch (err) {
    status(err.message, "bad");
  }
}

$("#validate").addEventListener("click", () => checkConfig(false));
$("#save").addEventListener("click", () => checkConfig(true));
$("#revert").addEventListener("click", loadConfig);

// --- start ---------------------------------------------------------------------------------------------------------

showApp().catch(() => showLogin());
