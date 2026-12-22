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
let itemView = "";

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
  if (name === "accounts") { $("#account-query").focus(); searchAccounts(); }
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
  $("#summary").textContent = `${players.length} online · ${plural(state.teams.length, "team")}`;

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
      el("div", { class: "muted" }, `Episode ${t.episode} · ${t.difficulty} · ${t.mode} · ${t.section_id}${t.event !== "none" ? ` · ${t.event}` : ""} · ${plural(t.floor_items, "item")} on the floor`),
      el("div", { class: "muted" }, [
        t.enemies ? `${t.enemies[0]} of ${t.enemies[1]} enemies defeated` : "",
        t.server_drops ? "drops made by the server" : "",
      ].filter(Boolean).join(" · ")),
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

const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", `icon ${name}`);
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", `#icon-${name}`);
  svg.append(use);
  return svg;
}

function itemCard(i, raw) {
  return el("li", {}, icon(i.icon),
    el("div", { class: "text" },
      el("div", { class: "name" }, i.name),
      el("div", { class: "gc" }, [i.kind, i.detail].filter(Boolean).join(" · ")),
      raw ? el("div", { class: "mono" }, `${i.id} · ${i.hex}`) : ""),
    i.count != null ? el("span", { class: "count" }, `×${i.count}`) : "");
}

async function renderItems() {
  const inTeams = state.players.filter((p) => p.team != null);
  const select = $("#item-player");
  if (itemPlayer == null || !inTeams.some((p) => p.guild_card === itemPlayer)) {
    itemPlayer = inTeams.length ? inTeams[0].guild_card : null;
  }
  select.replaceChildren(...(inTeams.length ? inTeams.map((p) => {
    const o = el("option", { value: p.guild_card }, `${p.name} · ${p.place}`);
    if (p.guild_card === itemPlayer) o.selected = true;
    return o;
  }) : [el("option", {}, "No players in teams")]));
  select.disabled = inTeams.length === 0;

  $("#item-mode").textContent = state.item_enforce ? "Blocking: commands that do not add up are dropped."
    : "Watching: problems are logged, not blocked ([items] enforce = true blocks them).";
  const warnings = state.item_warnings || [];
  $("#warnings").replaceChildren(...warnings.map((w) => el("li", { class: w.blocked ? "blocked" : "" },
    el("div", {}, w.reason),
    el("div", { class: "gc" }, `${new Date(w.at * 1000).toLocaleTimeString()} · ${w.player || "?"} (guild card ${w.guild_card}) · ${w.team}`,
      el("span", { class: `badge ${w.blocked ? "blocked" : "logged"}` }, w.blocked ? "blocked" : "logged")),
  )));
  $("#no-warnings").hidden = warnings.length > 0;

  let items = [];
  let note = "Items are tracked for players in teams; nobody is in one right now.";
  if (itemPlayer != null) {
    try {
      const r = await api(`/api/inventory/${itemPlayer}`);
      items = r.items;
      note = r.note || (items.length ? "" : "Empty inventory.");
    } catch (err) {
      note = err.message;
    }
  }
  const player = inTeams.find((p) => p.guild_card === itemPlayer);
  $("#item-note").textContent = note;
  $("#item-count").hidden = $("#item-meseta").hidden = !player;
  if (player) {
    $("#item-count").textContent = `${items.length} of 30 items`;
    $("#item-meseta").textContent = `about ${(player.meseta ?? 0).toLocaleString()} Meseta`;
    $("#item-meseta").title = "An estimate: the game does not report bank withdrawals and shop sales";
  }
  // Redraw only when something changed, so a selection survives the refresh every few seconds.
  const raw = $("#item-raw").checked;
  const view = JSON.stringify([raw, items]);
  if (view === itemView) return;
  itemView = view;
  $("#inventory").replaceChildren(...items.map((i) => itemCard(i, raw)));
}

$("#item-player").addEventListener("change", (e) => {
  itemPlayer = Number(e.target.value);
  renderItems();
});
$("#item-raw").addEventListener("change", renderItems);

// --- accounts ------------------------------------------------------------------------------------------------------

const date = (at) => new Date(at * 1000).toLocaleDateString();
const PERMANENT = 253402300799;
const until = (at) => (at >= PERMANENT ? "permanently" : `until ${new Date(at * 1000).toLocaleString()}`);

function playTime(seconds) {
  const minutes = Math.floor(seconds / 60);
  return minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

async function searchAccounts() {
  let r;
  try {
    r = await api("/api/accounts", { query: $("#account-query").value });
  } catch (err) {
    $("#account-note").textContent = err.message;
    return;
  }
  const n = r.accounts.length;
  $("#account-note").textContent = n === 0 ? "No account matches."
    : n === r.max ? `The newest ${n} matches; type more to narrow it down.` : plural(n, "account");
  $("#accounts").replaceChildren(...r.accounts.map(accountCard));
}

function accountCard(a) {
  // Changes run as console commands, so they are audited and shown in the log like typed ones.
  const change = (question, line) => { if (confirm(question)) run(line).then(searchAccounts); };
  const suspended = a.status !== "active";
  const moderator = a.role === "moderator";
  const who = { name: a.username, guild_card: a.id };
  return el("div", { class: "card" },
    el("h3", {}, a.username,
      suspended ? el("span", { class: "badge blocked" }, a.status) : "",
      a.banned_until ? el("span", { class: "badge blocked" }, "banned") : "",
      a.muted_until ? el("span", { class: "badge logged" }, "muted") : "",
      moderator ? el("span", { class: "badge running" }, "moderator") : ""),
    el("div", { class: "muted" }, `Guild card ${a.id} · created ${date(a.created_at)}`),
    a.banned_until ? el("div", { class: "warn" }, `Banned ${until(a.banned_until)}${a.ban_reason ? `: ${a.ban_reason}` : ""}`) : "",
    a.muted_until ? el("div", { class: "warn" }, `Muted ${until(a.muted_until)}`) : "",
    ...a.serials.map((s) => el("div", { class: "serial" }, "Serial ", el("code", {}, s),
      button("New access key", () => newKey(a, s)))),
    a.serials.length ? "" : el("p", { class: "muted" }, "No GameCube licence"),
    a.characters.length
      ? el("ul", {}, ...a.characters.map((c) => el("li", {}, `${c.name} · Lv ${c.level} ${c.class} · ${c.section_id}`,
          el("div", { class: "gc" }, `played ${playTime(c.play_seconds)} · last seen ${date(c.updated_at)}`))))
      : el("p", { class: "muted" }, "No characters yet"),
    el("div", { class: "actions" },
      suspended
        ? button("Activate", () => change(`Let ${a.username} log in again?`, `activate ${a.username}`))
        : button("Suspend", () => change(`Suspend ${a.username}? They cannot log in until activated.`, `suspend ${a.username}`), "danger"),
      a.banned_until ? button("Unban", () => change(`Lift the ban on ${a.username}?`, `unban ${a.id}`))
        : button("Ban", () => askHours(who, "ban", searchAccounts)),
      a.muted_until ? button("Unmute", () => change(`Unmute ${a.username}?`, `unmute ${a.id}`))
        : button("Mute", () => askHours(who, "mute", searchAccounts)),
      moderator
        ? button("Remove moderator", () => change(`${a.username} is no longer a moderator?`, `role ${a.username} player`))
        : button("Make moderator", () => change(`Let ${a.username} use the moderation chat commands?`, `role ${a.username} moderator`)),
    ));
}

async function newKey(account, serial) {
  if (!confirm(`Replace the access key of ${account.username} (${serial})? The old key stops working.`)) return;
  try {
    // Not through run(): the key must not end up in the log pane.
    const r = await api("/api/command", { line: `newkey ${serial}` });
    const key = (r.output.match(/: (\d{12}) /) || [])[1];
    if (!key) throw new Error(r.output);
    $("#key-for").textContent = `${account.username}, serial ${serial}`;
    $("#key-value").textContent = key;
    $("#key-dialog").showModal();
  } catch (err) {
    $("#account-note").textContent = err.message;
  }
}

$("#key-close").addEventListener("click", () => $("#key-dialog").close());
$("#key-dialog").addEventListener("close", () => { $("#key-value").textContent = ""; });
$("#account-form").addEventListener("submit", (e) => { e.preventDefault(); searchAccounts(); });

function button(label, onclick, extra = "") {
  return el("button", { class: `small ${extra}`.trim(), type: "button", onclick }, label);
}

function ask(question, then) {
  const answer = prompt(question);
  if (answer && answer.trim()) then(answer.trim());
}

function askHours(p, what, then = () => {}) {
  const hours = prompt(`${what === "ban" ? "Ban" : "Mute"} ${p.name} for how many hours? (empty = permanent)`, "24");
  if (hours === null) return;
  if (hours.trim() && !/^\d+$/.test(hours.trim())) return alert("Hours must be a whole number.");
  const reason = prompt("Reason (kept in the audit log):", "") ?? "";
  run(`${what} ${p.guild_card} ${hours.trim()} ${reason}`.replace(/\s+/g, " ").trim()).then(then);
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
