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
const drawn = {}; // what each list last showed
let paused = null; // log lines held back while paused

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

/** A name, linked to its wiki article when there is one (the server only sends https addresses from its own list). */
function guide(name, url) {
  return url ? el("a", { href: url, target: "_blank", rel: "noopener noreferrer" }, name) : name;
}

/** Whether `data` differs from what `key` last showed. Lists are redrawn only then, so focus and selections survive. */
function changed(key, data) {
  const view = JSON.stringify(data);
  if (drawn[key] === view) return false;
  drawn[key] = view;
  return true;
}

let noticeTimer = null;

/** A small button that copies `text`. */
function copyButton(text) {
  const b = button("Copy", async () => {
    let copied = true;
    try {
      // Needs a secure context (HTTPS or this PC); plain HTTP from elsewhere falls through.
      await navigator.clipboard.writeText(text);
    } catch {
      const box = el("textarea", { readonly: "" });
      box.value = text;
      b.after(box);
      box.select();
      copied = document.execCommand("copy");
      box.remove();
    }
    if (!copied) notify("The browser did not allow copying. Select the text instead.", true);
    b.textContent = copied ? "Copied" : "Copy";
    setTimeout(() => { b.textContent = "Copy"; }, 2000);
  });
  b.setAttribute("aria-label", `Copy ${text}`);
  return b;
}

/** Say what happened, on any tab. */
function notify(text, bad = false) {
  clearTimeout(noticeTimer);
  $("#notice").textContent = text;
  $("#notice").className = bad ? "bad" : "";
  $("#notice").hidden = !text;
  noticeTimer = setTimeout(() => { $("#notice").hidden = true; }, bad ? 12000 : 6000);
}

/**
 * Ask before acting. `fields` = [{ name, label, hint, ...input attributes }]. Resolves to { name: value }, or null when
 * cancelled.
 */
function ask({ title, text = "", action, danger = false, fields = [] }) {
  const box = $("#ask");
  $("#ask-title").textContent = title;
  $("#ask-text").textContent = text;
  $("#ask-text").hidden = !text;
  $("#ask-go").textContent = action;
  $("#ask-go").className = danger ? "danger" : "";
  $("#ask-fields").replaceChildren(...fields.map(({ name, label, hint, ...attrs }) => el("div", { class: "field" },
    el("label", { for: `ask-${name}` }, label),
    el("input", { id: `ask-${name}`, name, autocomplete: "off", ...attrs, ...(hint ? { "aria-describedby": `hint-${name}` } : {}) }),
    hint ? el("p", { class: "hint", id: `hint-${name}` }, hint) : "")));
  $("#ask-fields").hidden = !fields.length;
  box.returnValue = "";
  box.showModal();
  // Enter in a field presses the first submit button, which is Cancel; make it mean the action.
  $("#ask-fields").onkeydown = (e) => { if (e.key === "Enter") { e.preventDefault(); $("#ask-go").click(); } };
  ($("#ask-fields input") || $("#ask-go")).focus();
  return new Promise((resolve) => box.addEventListener("close", () => resolve(box.returnValue === "go"
    ? Object.fromEntries(fields.map((f) => [f.name, $(`#ask-${f.name}`).value.trim()])) : null), { once: true }));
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
  for (const box of document.querySelectorAll("dialog[open]")) box.close();
  notify("");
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
  const wanted = location.hash.slice(1);
  showTab(document.querySelector(`[data-tab="${CSS.escape(wanted)}"]`) ? wanted : "dashboard");
  refresh();
  poll = setInterval(refresh, 3000);
  openLog();
  api("/api/commands").then((r) => { commands = r.commands; events = [...new Set(r.events)]; }).catch(() => {});
  loadCatalog().catch(() => {});
}

$("#login-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("#login-error").textContent = "";
  const go = $("#login-form button");
  go.disabled = true;
  try {
    await api("/api/login", { password: $("#password").value });
    $("#password").value = "";
    await showApp();
  } catch (err) {
    $("#login-error").textContent = err.message;
    $("#password").select();
  }
  go.disabled = false;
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
    t.tabIndex = on ? 0 : -1;
    $(`#tab-${t.dataset.tab}`).hidden = !on;
  }
  window.history.replaceState(null, "", `#${name}`);
  if (name === "config" && !$("#config").value) loadConfig();
  if (name === "dashboard") renderDashboard();
  if (name === "moderation") renderModeration();
  if (name === "motd") renderMotd();
  if (name === "items") renderItems();
  if (name === "accounts") { $("#account-query").focus(); searchAccounts(); }
  if (name === "console") $("#command").focus();
}

for (const tab of document.querySelectorAll("[role=tab]")) {
  tab.addEventListener("click", () => showTab(tab.dataset.tab));
}

$("[role=tablist]").addEventListener("keydown", (e) => {
  const tabs = [...document.querySelectorAll("[role=tab]")];
  const at = tabs.indexOf(document.activeElement);
  const to = { ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: tabs.length - 1 }[e.key];
  if (at < 0 || to === undefined) return;
  e.preventDefault();
  const tab = tabs[(to + tabs.length) % tabs.length];
  showTab(tab.dataset.tab);
  tab.focus();
});

// --- players and teams ---------------------------------------------------------------------------------------------

/** When each empty team closes (team id → milliseconds since 1970). */
const closing = new Map();

function tickClosing() {
  for (const node of document.querySelectorAll(".closes")) {
    const left = Math.ceil(((closing.get(node.dataset.team) ?? 0) - Date.now()) / 1000);
    node.textContent = left > 0 ? `closes in ${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}` : "closing…";
  }
}
setInterval(tickClosing, 1000);

async function refresh() {
  try {
    state = await api("/api/state");
  } catch {
    $("#summary").textContent = "No answer from the server. Trying again…";
    $("#summary").className = "warn";
    return;
  }
  $("#summary").className = "muted";
  if (!$("#tab-motd").hidden) renderMotd();
  const players = state.players;
  const teams = new Map(state.teams.map((t) => [t.id, t]));
  const names = new Map(players.map((p) => [p.guild_card, p.name || `#${p.guild_card}`]));
  $("#summary").textContent = `${players.length} online · ${plural(state.teams.length, "team")}`;

  if (changed("players", [players.map((p) => ({ ...p, meseta: 0 })), state.teams.map((t) => [t.id, t.episode, t.quest])]))
  $("#players").replaceChildren(...players.map((p) => {
    const team = p.team != null ? teams.get(p.team) : null;
    const quest = team && team.quest
      ? el("span", {}, guide(team.quest.name, team.quest.wiki), team.quest.loading ? " (loading)" : "") : "";
    const character = p.level ? `Lv ${p.level} ${p.class} · ${p.section_id}` : "";
    return el("tr", {},
      el("td", {}, p.name || "(no character yet)",
        el("div", { class: "gc" }, `guild card ${p.guild_card}${p.muted ? " · muted" : ""}`),
        p.item_warnings ? el("div", { class: "warn" }, `${p.item_warnings} item warning${p.item_warnings === 1 ? "" : "s"}`) : ""),
      el("td", {}, character),
      el("td", {}, p.place),
      el("td", {}, guide(p.floor || "", p.floor_wiki)),
      el("td", {}, quest),
      el("td", {}, p.ip),
      el("td", {}, el("div", { class: "actions" },
        button("Message", () => message(p)),
        team ? button("Unstick", () => confirmRun(`Unstick ${p.name}?`, `This warps them back to ${team.episode === 2 ? "the Lab" : "Pioneer 2"}.`, "Warp back", `warp ${p.guild_card} 0`)) : "",
        team ? button("Items", () => { itemPlayer = p.guild_card; showTab("items"); }) : "",
        button("Kick", () => confirmRun(`Kick ${p.name}?`, "They are disconnected, but can come back.", "Kick", `kick ${p.guild_card}`)),
        p.muted ? button("Unmute", () => run(`unmute ${p.guild_card}`)) : button("Mute", () => askHours(p, "mute")),
        button("Ban", () => askHours(p, "ban"), "danger"),
      )),
    );
  }));
  $("#no-players").hidden = players.length > 0;

  closing.clear();
  for (const t of state.teams) if (t.closes_in != null) closing.set(String(t.id), Date.now() + t.closes_in);
  if (changed("teams", [state.teams.map((t) => ({ ...t, closes_in: 0 })), players.map((p) => [p.guild_card, p.name, p.floor])])) $("#teams").replaceChildren(...state.teams.map((t) => {
    const quest = t.quest
      ? el("p", {}, "Quest: ", guide(t.quest.name, t.quest.wiki), ` (#${t.quest.number}, ${t.quest.category})`,
          el("span", { class: `badge ${t.quest.loading ? "loading" : "running"}` }, t.quest.loading ? "loading" : "running"))
      : el("p", { class: "muted" }, "No quest running");
    const members = t.players.map((gc, i) => {
      const p = players.find((x) => x.guild_card === gc);
      return el("li", {}, `${names.get(gc) ?? gc}${i === 0 ? " (leader)" : ""}${p && p.floor ? ` · ${p.floor}` : ""}`);
    });
    return el("div", { class: "card" },
      el("h3", {}, t.name, t.locked ? el("span", { class: "badge locked" }, "locked") : "",
        t.solo ? el("span", { class: "badge locked" }, "one person") : ""),
      el("div", { class: "gc" }, `Episode ${t.episode} · ${t.difficulty} · ${t.mode} · ${t.section_id}${t.event !== "none" ? ` · ${t.event}` : ""} · ${plural(t.floor_items, "item")} on the floor`),
      el("div", { class: "gc" }, [
        t.enemies ? `${t.enemies[0]} of ${t.enemies[1]} enemies defeated` : "",
        t.server_drops ? "drops made by the server" : "",
      ].filter(Boolean).join(" · ")),
      quest,
      members.length ? el("ul", {}, ...members) : el("div", { class: "empty-team" },
        el("span", { class: "muted" }, "Empty · ", el("span", { class: "closes", role: "timer", "data-team": t.id })),
        button("Close team", () => confirmRun(`Close ${t.name}?`, t.floor_items ? `${plural(t.floor_items, "item")} on its floors will be lost.` : "Nothing is lying on its floors.", "Close team", `close ${t.id}`), "danger")));
  }));
  $("#no-teams").hidden = state.teams.length > 0;
  tickClosing();

  if (!$("#tab-dashboard").hidden) renderDashboard();
  if (!$("#tab-items").hidden) renderItems();

  const lobbies = state.lobbies.filter((l) => l.players > 0);
  $("#lobbies").replaceChildren(...(lobbies.length ? [] : [el("span", { class: "muted" }, "Every lobby is empty.")]), ...lobbies
    .map((l) => el("span", { class: "chip" }, `Lobby ${l.number}: ${l.players} player${l.players === 1 ? "" : "s"}${l.event !== "none" ? ` · ${l.event}` : ""}`)));
}

// --- dashboard -----------------------------------------------------------------------------------------------------

function uptime(seconds) {
  const days = Math.floor(seconds / 86400);
  return days ? `${days} d ${Math.floor(seconds / 3600) % 24} h` : playTime(seconds);
}

const size = (bytes) => (bytes < 1048576 ? `${Math.ceil(bytes / 1024)} KB` : `${(bytes / 1048576).toFixed(1)} MB`);
const when = (at) => new Date(at * 1000).toLocaleString();

async function renderDashboard() {
  let d;
  try {
    d = await api("/api/dashboard");
  } catch {
    return;
  }
  const last = d.backups[0];
  const suspicious = (state.item_warnings || []).length;
  const facts = [
    ["Running for", uptime(d.uptime)],
    ["Players online", state.players.length],
    ["Teams", state.teams.length],
    ["Accounts", d.accounts],
    ["Characters", d.characters],
    ["Quests", d.quests],
    ["Item warnings", suspicious ? el("a", { class: "warn", href: "#items" }, String(suspicious)) : 0],
    ["Last backup", last ? date(last.at) : "Never"],
  ];
  if (changed("facts", [facts.map((f) => String(f[1])), suspicious])) {
    $("#tiles").replaceChildren(...facts.map(([label, value]) => el("div", {},
      el("dt", {}, label), el("dd", {}, value instanceof Node ? value : String(value)))));
  }
  if (changed("ports", d.ports)) renderPorts(d.ports);
  if (!changed("dashboard", [d.problems, d.log, d.backups, d.news, d.backup_hours, d.backup_keep])) return;

  $("#problems").replaceChildren(...d.problems.map((p) => el("li", {}, el("div", { class: "text warn" }, p))));
  $("#no-problems").hidden = d.problems.length > 0;
  $("#log-problems").replaceChildren(...d.log.map((l) => el("li", { class: l.includes("ERROR ") ? "mono error" : "mono" }, l)));
  $("#no-log-problems").hidden = d.log.length > 0;
  $("#backup-plan").textContent = d.backup_hours
    ? `Every ${d.backup_hours} hours, newest ${d.backup_keep} kept ([backups] in Config).`
    : "Automatic backups are off ([backups] in Config).";
  $("#backups").replaceChildren(...d.backups.map((b) => el("tr", {},
    el("td", {}, new Date(b.at * 1000).toLocaleString([], { dateStyle: "short", timeStyle: "short" })), el("td", {}, el("div", { class: "file" }, b.name, copyButton(b.name))), el("td", {}, size(b.bytes)))));
  $("#news").replaceChildren(...d.news.map((n) => el("li", {},
    el("div", { class: "text" }, el("div", { class: "gc" }, when(n.at)), el("div", { class: "post" }, n.text)),
    button("Delete", () => deleteNews(n), "danger"))));
}

/** Whether each port can be reached, as portchecker.io last said (port_check.rs). */
function renderPorts({ address, internal, ports, at }) {
  const checkable = Boolean(address) && !internal && ports.some((p) => !p.udp);
  $("#ports-about").textContent = checkable ? `portchecker.io tests ${address}.`
    : internal ? `${address} is a local address.`
      : "The address players use is not set.";
  $("#ports-check").hidden = !checkable;
  $("#ports-at").textContent = at ? `Checked ${when(at)}` : "";
  const status = (p) => {
    if (p.udp) return ["No test", ""];
    if (p.open === null) return [checkable ? "Not checked" : "Local", ""];
    if (p.local) return p.open ? ["Exposed", "blocked"] : ["Private", ""];
    return p.open ? ["Open", "running"] : ["Closed", "locked"];
  };
  $("#ports").replaceChildren(...ports.map((p) => {
    const [text, colour] = status(p);
    return el("tr", {}, el("td", {}, p.name), el("td", {}, `${p.port} ${p.udp ? "UDP" : "TCP"}`),
      el("td", {}, el("span", { class: colour ? `badge ${colour}` : "muted" }, text)));
  }));
}

$("#ports-go").addEventListener("click", async () => {
  $("#ports-go").disabled = true;
  $("#ports-at").textContent = "Checking…";
  drawn.ports = null;
  await api("/api/ports/check", {}).catch((err) => notify(err.message, true));
  $("#ports-go").disabled = false;
  renderDashboard();
});

$("#news-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    await api("/api/news", { text: $("#news-text").value });
    $("#news-text").value = "";
    notify("Published on the public site.");
  } catch (err) {
    notify(err.message, true);
  }
  renderDashboard();
});

async function deleteNews(post) {
  if (!await ask({ title: "Delete this news post?", text: "It disappears from the public site.", action: "Delete", danger: true })) return;
  await api("/api/news/delete", { id: post.id }).then(() => notify("News post deleted."), (err) => notify(err.message, true));
  renderDashboard();
}

$("#backup-now").addEventListener("click", async () => {
  $("#backup-now").disabled = true;
  await run("backup");
  $("#backup-now").disabled = false;
  renderDashboard();
});

// --- message of the day --------------------------------------------------------------------------------------------

let motd = null; // the last /api/motd: messages, templates and what fits
let motdKind = "Custom";

/** The text as [{ c, colour }] with its {colours} and live details put in; the same rules as `expand` in motd.rs. */
function motdChars(text, detail) {
  const out = [];
  let colour = "";
  const push = (s) => { for (const c of s) out.push({ c, colour }); };
  let bad = null;
  for (const part of text.split(/(\{[a-z/]+\})/)) {
    const name = /^\{([a-z/]+)\}$/.exec(part)?.[1];
    const named = motd.colours.find((x) => x.name === name);
    const live = motd.details.find((x) => x.name === name);
    if (name === "/") colour = "";
    else if (named) colour = named.css;
    else if (live) push(live[detail]);
    else {
      if (name) bad = part;
      push(part);
    }
  }
  return { chars: out, bad };
}

/** The lines as the game shows them; the same rules as `lines` in motd.rs, which has the last word. */
function motdLines(chars) {
  const width = (line) => line.reduce((sum, { c }) => sum + (motd.widths[c.codePointAt(0) - 32] ?? 18), 0);
  const out = [];
  let line = [];
  for (const x of chars) {
    if (x.c === "\n") {
      out.push(line);
      line = [];
      continue;
    }
    while (x.c !== " " && line.length && width([...line, x]) > motd.line_width) {
      const at = line.findLastIndex(({ c }) => c === " ");
      out.push(at < 0 ? line : line.slice(0, at));
      line = at < 0 ? [] : line.slice(at + 1);
    }
    line.push(x);
  }
  return [...out, line];
}

/** Add characters to an element in their colours. */
function paintMotd(to, chars) {
  for (const { c, colour } of chars) {
    if (to.lastChild?.dataset.colour !== colour) {
      const span = el("span", { "data-colour": colour });
      span.style.color = colour;
      to.append(span);
    }
    to.lastChild.append(c);
  }
  return to;
}

/** Draw a text as the game's box, with the values of now. */
function previewMotd(text) {
  const lines = text ? motdLines(motdChars(text, "now").chars) : [];
  $("#motd-preview").setAttribute("aria-label", text ? `Preview: ${lines.map((l) => l.map((x) => x.c).join("")).join(" ")}` : "Preview, empty");
  $("#motd-preview").replaceChildren(...lines.map((line) => paintMotd(el("div"), line)));
}

function countMotd() {
  const text = $("#motd-text").value.trim();
  const { chars, bad } = motdChars(text, "widest"); // room for the longest live details
  const lines = chars.length ? motdLines(chars).length : 0;
  const long = chars.length > motd.max;
  const tall = lines > motd.lines;
  $("#motd-count").textContent = `${chars.length} / ${motd.max}`;
  $("#motd-count").className = long ? "error" : "";
  $("#motd-lines").textContent = bad ? `${bad} is not a colour or a live detail.`
    : `${lines} of ${motd.lines} lines in the game${tall ? ". Shorten it to fit." : ""}`;
  $("#motd-lines").className = tall || bad ? "error" : "";
  $("#motd-go").disabled = tall || long || bad !== null || !lines;
  $("#motd-go").textContent = $("#motd-starts").value ? "Schedule" : "Put up";
  previewMotd(text);
}

/** Type into the message at the cursor, around the selected words when there is an end to put. */
function insertMotd(before, after = "") {
  const box = $("#motd-text");
  const { selectionStart: from, selectionEnd: to } = box;
  const words = after ? box.value.slice(from, to) : "";
  box.setRangeText(before + words + after, from, to, "end");
  if (after && !words) box.selectionStart = box.selectionEnd = from + before.length;
  countMotd();
  box.focus();
}

/** Unix seconds <-> the value of a datetime-local input. */
const fromLocal = (value) => (value ? Math.floor(new Date(value).getTime() / 1000) : null);
const toLocal = (secs) => {
  const d = new Date(secs * 1000);
  return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
};

/** Put a text in the editor, asking first when that would lose something typed there. */
async function draftMotd({ kind, text, starts, ends }) {
  const now = $("#motd-text").value;
  const typed = now.trim() && ![...motd.templates, ...motd.messages].some((m) => m.text === now);
  if (typed && !await ask({ title: "Replace your text?", text: "What you typed has not been put up yet.", action: "Replace" })) {
    $("#motd-kind").value = motdKind;
    return;
  }
  motdKind = kind;
  $("#motd-kind").value = kind;
  $("#motd-text").value = text;
  const ahead = (t) => (t && t * 1000 > Date.now() ? toLocal(t) : "");
  $("#motd-starts").value = ahead(starts);
  $("#motd-ends").value = ahead(ends);
  countMotd();
  $("#motd-text").focus();
}

function drawMotdOnce() {
  $("#motd-kind").replaceChildren(...motd.templates.map((t) => el("option", {}, t.kind)));
  $("#motd-colours").replaceChildren(...motd.colours.map(({ name, css }) => {
    const b = button(name, () => insertMotd(`{${name}}`, "{/}"), "swatch");
    b.style.setProperty("--swatch", css);
    return b;
  }));
  $("#countdown-help").textContent = `Tells everyone online now, and again ${motd.reminders.slice(0, -1).join(", ")} and ${motd.reminders.at(-1)} minutes before. You restart the server yourself.`;
}

const DETAIL_LABELS = { server: "Server name", players: "Players online", event: "Lobby event", drops: "Drop rate", rares: "Rare drop rate" };

async function renderMotd() {
  const first = !motd;
  try {
    motd = await api("/api/motd");
  } catch (err) {
    notify(err.message, true);
    return;
  }
  if (first) drawMotdOnce();
  if (changed("motd-details", motd.details)) {
    $("#motd-detail").replaceChildren(el("option", { value: "" }, "Choose one to add it"),
      ...motd.details.map(({ name, now }) => el("option", { value: name }, `${DETAIL_LABELS[name] ?? name} (now: ${now})`)));
    countMotd();
  }
  if (changed("tips", motd.tips)) {
    $("#tips-on").checked = motd.tips.enabled;
    $("#tips-text").value = motd.tips.text;
  }
  const c = motd.countdown;
  $("#countdown-on").hidden = !c;
  $("#countdown-form").hidden = Boolean(c);
  if (c) {
    const left = Math.max(1, Math.ceil((c.at - Date.now() / 1000) / 60));
    $("#countdown-text").textContent = `${c.what === "restart" ? "Restart" : "Shutdown"} in ${left} ${left === 1 ? "minute" : "minutes"}, at ${new Date(c.at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}. Players have been told.`;
  }
  if (!changed("motd", [motd.messages, motd.tips.enabled, motd.details])) return;
  const head = (m) => el("div", { class: "gc" }, [m.kind,
    m.starts ? `from ${when(m.starts)}` : `put up ${when(m.at)}`,
    ...(m.ends ? [`until ${when(m.ends)}`] : [])].join(" · "));
  const badge = { showing: ["showing", "running"], scheduled: ["scheduled", ""], behind: ["waiting", ""] };
  const row = (m, ...actions) => el("li", {},
    el("div", { class: "text" }, head(m), paintMotd(el("div", { class: "post" }), motdChars(m.text, "now").chars)),
    el("div", { class: "actions" }, ...(badge[m.state] ? [el("span", { class: `badge ${badge[m.state][1]}`.trim() }, badge[m.state][0])] : []), ...actions));
  const up = motd.messages.filter((m) => m.state !== "off");
  const order = ["showing", "behind", "scheduled"];
  up.sort((a, b) => order.indexOf(a.state) - order.indexOf(b.state) || a.starts - b.starts);
  $("#motd-now").replaceChildren(...up.map((m) => row(m,
    button("Take down", () => motdAct("hide", { id: m.id }, "Taken down.")))));
  $("#no-motd-now").hidden = up.some((m) => m.state === "showing");
  $("#no-motd-now").textContent = motd.tips.enabled ? "No message now. Players see a random tip."
    : "No message now. Players go straight to the main menu.";
  $("#motd-history").replaceChildren(...motd.messages.map((m) => row(m,
    ...(m.state === "off" ? [button("Put up again", () => motdAct("show", { id: m.id }, "Put up. Players see it at their next login."))] : []),
    button("Edit a copy", () => draftMotd(m)),
    button("Delete", async () => {
      const text = m.state === "off" ? "It leaves the history." : "Players no longer see it, and it leaves the history.";
      if (await ask({ title: "Delete this message?", text, action: "Delete", danger: true })) motdAct("delete", { id: m.id }, "Message deleted.");
    }, "danger"))));
  $("#no-motd-history").hidden = motd.messages.length > 0;
}

/** Whether it worked. */
async function motdAct(what, body, done) {
  const ok = await api(`/api/motd${what && `/${what}`}`, body).then(() => true, (err) => { notify(err.message, true); return false; });
  if (ok) notify(done);
  renderMotd();
  return ok;
}

for (const id of ["#motd-text", "#motd-starts", "#motd-ends"]) $(id).addEventListener("input", countMotd);
$("#motd-kind").addEventListener("change", () => draftMotd(motd.templates.find((t) => t.kind === $("#motd-kind").value)));
$("#motd-detail").addEventListener("change", () => {
  insertMotd(`{${$("#motd-detail").value}}`);
  $("#motd-detail").value = "";
});
$("#motd-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const text = $("#motd-text").value;
  const starts = fromLocal($("#motd-starts").value);
  const blank = text.match(/\[[^\]\n]+\]/);
  if (blank && !await ask({ title: "Put it up as it is?", text: `${blank[0]} has not been filled in.`, action: "Put up" })) return;
  const done = starts * 1000 > Date.now() ? "Scheduled. It goes up by itself." : "Put up. Players see it at their next login.";
  if (!await motdAct("", { kind: $("#motd-kind").value, text, starts, ends: fromLocal($("#motd-ends").value) }, done)) return;
  $("#motd-form").reset();
  motdKind = "Custom";
  countMotd();
});
$("#tips-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  if (!await motdAct("tips", { enabled: $("#tips-on").checked, text: $("#tips-text").value }, "Tips saved.")) return;
  drawn.tips = null; // show them as the server keeps them
  renderMotd();
});
$("#countdown-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const what = $("#countdown-what").value;
  const minutes = Number($("#countdown-minutes").value);
  if (await ask({ title: `Announce a ${what}?`, text: `Everyone online is told now that the server will ${what === "restart" ? "restart" : "shut down"} in ${minutes} ${minutes === 1 ? "minute" : "minutes"}.`, action: "Announce" })) motdAct("countdown", { what, minutes }, "Countdown started.");
});
$("#countdown-cancel").addEventListener("click", () => motdAct("countdown/cancel", {}, "Cancelled. Players have been told."));

// --- moderation ----------------------------------------------------------------------------------------------------

async function renderModeration() {
  let m;
  try {
    m = await api("/api/moderation");
  } catch (err) {
    notify(err.message, true);
    return;
  }
  const lift = (label, title, line) => button(label, async () => {
    if (!await ask({ title, action: label })) return;
    await run(line);
    renderModeration();
  });
  const banned = (at, reason) => el("div", { class: "warn" }, `Banned ${until(at)}${reason ? `: ${reason}` : ""}`);
  if (changed("restricted", m.accounts)) $("#restricted").replaceChildren(...m.accounts.map((a) => el("li", {},
    el("div", { class: "text" },
      el("h3", {}, a.username),
      el("div", { class: "gc" }, `Guild card ${a.id}`),
      a.suspended ? el("div", { class: "warn" }, "Suspended") : "",
      a.banned_until ? banned(a.banned_until, a.ban_reason) : "",
      a.muted_until ? el("div", { class: "warn" }, `Muted ${until(a.muted_until)}`) : ""),
    el("div", { class: "actions" },
      a.suspended ? lift("Activate", `Let ${a.username} log in again?`, `activate ${a.username}`) : "",
      a.banned_until ? lift("Unban", `Lift the ban on ${a.username}?`, `unban ${a.id}`) : "",
      a.muted_until ? lift("Unmute", `Unmute ${a.username}?`, `unmute ${a.id}`) : ""))));
  $("#no-restricted").hidden = m.accounts.length > 0;
  if (changed("ip-bans", m.ip_bans)) $("#ip-bans").replaceChildren(...m.ip_bans.map((b) => el("li", {},
    el("div", { class: "text" }, el("h3", {}, b.network), banned(b.until, b.reason)),
    lift("Unban", `Lift the ban on ${b.network}?`, `ipunban ${b.network}`))));
  $("#no-ip-bans").hidden = m.ip_bans.length > 0;
  $("#audit").replaceChildren(...m.audit.map((a) => el("tr", {},
    el("td", {}, when(a.at)), el("td", {}, a.actor), el("td", {}, a.action), el("td", {}, a.target), el("td", {}, a.detail))));
}

const HOURS = { name: "hours", label: "Hours", type: "number", min: 1, step: 1, hint: "Leave empty to make it permanent." };
const REASON = { name: "reason", label: "Reason", hint: "Kept in the audit log." };

$("#ipban").addEventListener("click", async () => {
  const a = await ask({
    title: "Ban an address",
    text: "Everyone playing from there is disconnected.",
    action: "Ban address",
    danger: true,
    fields: [{ name: "net", label: "Address or network", required: "", placeholder: "203.0.113.7 or 203.0.113.0/24" }, HOURS, REASON],
  });
  if (!a) return;
  await run(["ipban", a.net, a.hours, a.reason].filter(Boolean).join(" "));
  renderModeration();
});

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
      el("div", { class: "name" }, guide(i.name, i.wiki)),
      el("div", { class: "gc" }, [i.kind, i.detail].filter(Boolean).join(" · ")),
      raw ? el("div", { class: "mono" }, `${i.id} · ${i.hex}`) : ""),
    i.count != null ? el("span", { class: "count" }, `×${i.count}`) : "");
}

const fact = (name, value) => el("div", {}, el("dt", {}, name), el("dd", {}, value));

function renderCharacter(player, c) {
  $("#character").hidden = !c;
  if (!c || !changed("character", [player.class, player.section_id, c])) return;
  $("#character-kind").textContent = `Level ${c.level} ${player.class} · ${player.section_id}`;
  $("#character-note").textContent = `Without equipment. ${c.live ? "Follows level-ups, materials and mag feeding."
    : "As they were on joining the team: import the game data to follow level-ups and mag feeding."}`;
  $("#character-stats").replaceChildren(...c.stats.map(([name, value]) => fact(name, value.toLocaleString())));
  const mag = c.mag;
  $("#mag").replaceChildren(...(mag ? [
    el("ul", { class: "inventory" }, el("li", {}, icon("mag"), el("div", { class: "text" },
      el("div", { class: "name" }, guide(mag.name, mag.wiki)),
      el("div", { class: "gc" }, [`Level ${mag.level}`, mag.color, mag.adds.length ? `adds ${mag.adds.join(", ")}` : ""]
        .filter(Boolean).join(" · "))))),
    el("dl", { class: "facts stats" }, ...mag.stats.map(([name, value]) => fact(name, (value / 100).toFixed(2))),
      fact("Synchro", `${mag.synchro}%`), fact("IQ", mag.iq),
      fact("Photon blasts", mag.blasts.join(", ") || "None yet")),
  ] : [el("p", { class: "muted" }, "No mag equipped.")]));
}

async function renderItems() {
  renderMoves();
  const inTeams = state.players.filter((p) => p.team != null);
  const select = $("#item-player");
  if (itemPlayer == null || !inTeams.some((p) => p.guild_card === itemPlayer)) {
    itemPlayer = inTeams.length ? inTeams[0].guild_card : null;
  }
  if (changed("item-players", [itemPlayer, inTeams.map((p) => [p.guild_card, p.name, p.place])])) select.replaceChildren(...(inTeams.length ? inTeams.map((p) => {
    const o = el("option", { value: p.guild_card }, `${p.name} · ${p.place}`);
    if (p.guild_card === itemPlayer) o.selected = true;
    return o;
  }) : []));
  $("#item-pick").hidden = inTeams.length === 0;

  const warnings = state.item_warnings || [];
  $("#item-mode").textContent = `${warnings.length ? "" : "Nothing so far. "}Problems are ${state.item_enforce ? "blocked" : "logged, not blocked"}.`;
  if (changed("warnings", warnings)) $("#warnings").replaceChildren(...warnings.map((w) => el("li", {}, el("div", { class: "text" },
    el("div", {}, w.reason),
    el("div", { class: "gc" }, `${new Date(w.at * 1000).toLocaleTimeString()} · ${w.player || "?"} (guild card ${w.guild_card}) · ${w.team}`,
      el("span", { class: `badge ${w.blocked ? "blocked" : "logged"}` }, w.blocked ? "blocked" : "logged"))),
  )));

  let items = [];
  let character = null;
  let note = "Nobody is in a team right now.";
  if (itemPlayer != null) {
    try {
      const r = await api(`/api/inventory/${itemPlayer}`);
      items = r.items;
      character = r.character;
      note = r.note || (items.length ? "" : "Empty inventory.");
    } catch (err) {
      note = err.message;
    }
  }
  const player = inTeams.find((p) => p.guild_card === itemPlayer);
  renderCharacter(player, player && character);
  $("#item-note").textContent = note;
  $("#item-note").hidden = !note;
  $("#inventory").hidden = items.length === 0;
  $("#warnings").hidden = warnings.length === 0;
  $("#item-tools").hidden = !player;
  if (player) {
    $("#item-count").textContent = `${items.length} of 30 items`;
    $("#item-meseta").textContent = `about ${(player.meseta ?? 0).toLocaleString()} Meseta`;
    $("#item-meseta").title = "An estimate: the game does not report bank withdrawals and shop sales";
  }
  const raw = $("#item-raw").checked;
  if (changed("inventory", [raw, items])) $("#inventory").replaceChildren(...items.map((i) => itemCard(i, raw)));
}

// The history also covers players who are offline, so it has its own player list.
const MOVES_STEP = 100;
let movesPlayer = null; // null = everyone
let movesShown = MOVES_STEP;

function moveItem(m) {
  if (!m.item) return el("td", {}, m.note);
  const i = m.item;
  return el("td", {}, icon(i.icon), guide(i.name, i.wiki),
    el("span", { class: "gc" }, `${i.detail ? ` · ${i.detail}` : ""}${i.count != null ? ` ×${i.count}` : ""}`));
}

async function renderMoves() {
  let r;
  try {
    r = await api("/api/item-moves", { guild_card: movesPlayer, limit: movesShown });
  } catch (err) {
    $("#moves-note").textContent = err.message;
    $("#moves-note").hidden = false;
    return;
  }
  if (changed("moves-players", r.players)) {
    $("#moves-player").replaceChildren(el("option", { value: "" }, "Everyone"),
      ...r.players.map(([card, name]) => el("option", { value: card }, `${name} (guild card ${card})`)));
    $("#moves-player").value = movesPlayer ?? "";
  }
  $("#moves-note").textContent = `Nothing yet. Item moves in teams are kept for ${r.days} days.`;
  $("#moves-note").hidden = r.moves.length > 0;
  $(".moves").hidden = r.moves.length === 0;
  $("#moves-older").hidden = !r.more;
  // A lost item can be given again, exactly as it was, while its owner is in a team.
  const inTeam = new Set(state.players.filter((p) => p.team != null).map((p) => p.guild_card));
  const again = (m) => button("Give", () => confirmRun(`Give ${m.item.name} to ${m.player}?`,
    AT_FEET, "Give", `give ${m.guild_card} ${m.item.hex}`));
  if (changed("moves", [r.moves, [...inTeam]])) $("#moves").replaceChildren(...r.moves.map((m) => el("tr", {},
    el("td", {}, new Date(m.at * 1000).toLocaleString([], { dateStyle: "short", timeStyle: "short" })),
    el("td", {}, m.player),
    el("td", {}, m.what),
    moveItem(m),
    el("td", {}, m.place, el("div", { class: "gc" }, m.team)),
    el("td", {}, m.item && inTeam.has(m.guild_card) ? again(m) : ""))));
}

const AT_FEET = "Dropped at their feet. Anyone can take it.";

// --- item picker ---------------------------------------------------------------------------------------------------

let catalog = { items: [], sets: [], specials: [], colors: [] };
let picking = null; // { player, entry, give } while the picker is open
const PICKS_SHOWN = 60;
const ATTRIBUTES = ["Native", "A.Beast", "Machine", "Dark", "Hit"];

async function loadCatalog() {
  catalog = await api("/api/items");
}

/** Everything that can be given; sets first, so the picker opens with them on top. */
const picks = () => [
  ...catalog.sets.map((s) => ({ name: s.name, icon: "set", kind: "Item set", info: s.items.join(", "), set: true })),
  ...catalog.items,
];

/** Names that start with the text come before names that only contain it. */
function findPicks() {
  const text = $("#picker-search").value.trim().toLowerCase();
  const icons = $("#picker-kind").value.split(" ");
  const rare = $("#picker-rare").checked;
  const found = picks().filter((i) => i.name.toLowerCase().includes(text)
    && (!icons[0] || icons.includes(i.icon)) && (!rare || i.rare));
  const later = (i) => (i.name.toLowerCase().startsWith(text) ? 0 : 1);
  return found.sort((a, b) => later(a) - later(b));
}

function pickRow(i) {
  return [icon(i.icon), el("span", { class: "text" },
    el("span", { class: "name" }, i.name, i.rare ? el("span", { class: "badge rare" }, "rare") : ""),
    el("span", { class: "gc", title: i.info }, i.set ? i.info : [i.kind, i.info].filter(Boolean).join(" · ")))];
}

function showPicks() {
  const found = findPicks();
  $("#picker-list").replaceChildren(...found.slice(0, PICKS_SHOWN).map((i) => el("li", {},
    el("button", { type: "button", onclick: () => choosePick(i) }, ...pickRow(i)))));
  $("#picker-list").scrollTop = 0;
  const more = found.length - PICKS_SHOWN;
  $("#picker-more").textContent = more > 0 ? `${more.toLocaleString()} more. Type to narrow it down.`
    : found.length ? "" : catalog.items.length ? "Nothing matches." : "Import the game data to give items by name.";
}

function showPickerStep(item) {
  $("#picker-find").hidden = item;
  $("#picker-item").hidden = !item;
  $("#picker-back").hidden = !item;
  $("#picker-give").hidden = !item;
}

const numberField = (name, label, max, value = 0, min = 0) =>
  ({ name, label: `${label} (${min}–${max.toLocaleString()})`, type: "number", min, max, value });

/** The choices that fit an item. */
function pickFields(i) {
  if (i.set) return [];
  const choose = (name, label, options, value) => ({ name, label, options, value });
  switch (i.icon) {
    case "sword": case "gun": case "cane": return [
      ...(i.grind ? [numberField("grind", "Grind", i.grind)] : []),
      ...(i.special ? [choose("special", "Special", catalog.specials, 0)] : []),
      ...ATTRIBUTES.map((a, n) => ({ ...numberField(`attributes.${n}`, "", 100), label: `${a} %` })),
    ];
    case "armor": case "shield": return [
      ...(i.slots ? [numberField("slots", "Slots", i.slots)] : []),
      ...(i.dfp ? [numberField("dfp", "Bonus DFP", i.dfp)] : []),
      ...(i.evp ? [numberField("evp", "Bonus EVP", i.evp)] : []),
    ];
    case "mag": return [
      ...["DEF", "POW", "DEX", "MIND"].map((a, n) => numberField(`mag.${n}`, a, 200, n ? 0 : 5)),
      numberField("synchro", "Synchro", 120, 40),
      numberField("iq", "IQ", 200),
      choose("color", "Color", catalog.colors, 14),
    ];
    case "disk": return [numberField("level", "Level", i.levels, 1, 1)];
    default: return i.count > 1 ? [numberField("count", "How many", i.count, 1, 1)] : [];
  }
}

function choosePick(i) {
  picking.entry = i;
  const items = i.set ? i.info.split(", ") : [];
  $("#picker-chosen").replaceChildren(...pickRow(i.set ? { ...i, info: `${items.length} items` } : i));
  $("#picker-fields").replaceChildren(...pickFields(i).map(({ name, label, options, value, ...attrs }) => {
    const id = `pick-${name.replace(".", "-")}`;
    const input = options
      ? el("select", { id, name }, ...options.map((o, n) => el("option", { value: n, ...(n === value ? { selected: "" } : {}) }, o)))
      : el("input", { id, name, value, ...attrs });
    return el("div", { class: "field" }, el("label", { for: id }, label), input);
  }), ...items.map((item) => el("span", {}, item)));
  showPickerStep(true);
  ($("#picker-fields input, #picker-fields select") || $("#picker-give")).focus();
  previewPick();
}

/** The choices as the server wants them. */
function pickSpec(i) {
  const spec = { code: i.code, technique: i.technique, count: 1 };
  if (i.icon === "mag") spec.mag = [0, 0, 0, 0];
  if (["sword", "gun", "cane"].includes(i.icon)) spec.attributes = [0, 0, 0, 0, 0];
  for (const f of document.querySelectorAll("#picker-fields [name]")) {
    const [name, n] = f.name.split(".");
    const value = Number(f.value);
    if (n) spec[name][n] = value;
    else spec[name] = value;
  }
  return spec;
}

/** Ask the server what the choices make: it knows the limits, and what this player can use. */
async function previewPick() {
  const now = picking;
  const i = now.entry;
  now.give = null;
  const show = (error = "", warnings = []) => {
    $("#picker-error").textContent = error;
    $("#picker-error").hidden = !error;
    $("#picker-warnings").replaceChildren(...warnings.map((w) => el("li", {}, w)));
    $("#picker-warnings").hidden = !warnings.length;
    $("#picker-give").disabled = !now.give;
  };
  if (i.set) {
    now.give = i.name;
    return show();
  }
  const wrong = [...document.querySelectorAll("#picker-fields input")].find((f) => f.value === "" || !f.checkValidity());
  if (wrong) return show(`${wrong.labels[0].textContent}: check the number`);
  const ask = now.asked = (now.asked || 0) + 1;
  $("#picker-give").disabled = true;
  try {
    const r = await api("/api/items", { guild_card: now.player.guild_card, item: pickSpec(i) });
    if (picking !== now || now.asked !== ask || now.entry !== i) return;
    now.give = r.item.hex;
    const detail = [r.item.detail, r.item.count ? `×${r.item.count}` : ""].filter(Boolean).join(" · ");
    $("#picker-chosen .gc").textContent = [i.kind, detail].filter(Boolean).join(" · ");
    show("", r.warnings);
  } catch (err) {
    if (picking === now && now.asked === ask) show(err.message);
  }
}

$("#item-give").addEventListener("click", async () => {
  const player = state.players.find((x) => x.guild_card === itemPlayer);
  if (!player) return;
  picking = { player };
  $("#picker-title").textContent = `Give ${player.name} an item`;
  $("#picker-search").value = "";
  $("#picker-kind").value = "";
  $("#picker-rare").checked = false;
  showPickerStep(false);
  showPicks();
  $("#picker").showModal();
  $("#picker-search").focus();
  // The sets and the game data can change while the console is open.
  await loadCatalog().catch(() => {});
  if (picking && !picking.entry) showPicks();
});
for (const id of ["search", "kind", "rare"]) $(`#picker-${id}`).addEventListener("input", showPicks);
$("#picker-search").addEventListener("keydown", (e) => {
  const first = $("#picker-list button");
  if (e.key === "Enter" && first) { e.preventDefault(); first.click(); }
});
$("#picker-fields").addEventListener("input", previewPick);
$("#picker-fields").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !$("#picker-give").disabled) { e.preventDefault(); $("#picker-give").click(); }
});
$("#picker-back").addEventListener("click", () => { picking.entry = null; showPickerStep(false); $("#picker-search").focus(); });
$("#picker-cancel").addEventListener("click", () => $("#picker").close());
$("#picker").addEventListener("close", () => { picking = null; });
$("#picker-give").addEventListener("click", () => {
  const { player, give } = picking;
  $("#picker").close();
  if (give) run(`give ${player.guild_card} ${give}`);
});

$("#moves-player").addEventListener("change", (e) => {
  movesPlayer = e.target.value ? Number(e.target.value) : null;
  movesShown = MOVES_STEP;
  renderMoves();
});
$("#moves-older").addEventListener("click", () => {
  movesShown += MOVES_STEP;
  renderMoves();
});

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
  const change = async (title, action, line, text = "", danger = false) => {
    if (await ask({ title, text, action, danger })) run(line).then(searchAccounts);
  };
  const suspended = a.status !== "active";
  const moderator = a.role === "moderator";
  const who = { name: a.username, guild_card: a.id };
  return el("div", { class: "card" },
    el("h2", {}, a.username,
      suspended ? el("span", { class: "badge blocked" }, a.status) : "",
      a.banned_until ? el("span", { class: "badge blocked" }, "banned") : "",
      a.muted_until ? el("span", { class: "badge logged" }, "muted") : "",
      moderator ? el("span", { class: "badge running" }, "moderator") : ""),
    el("div", { class: "gc" }, `Guild card ${a.id} · created ${date(a.created_at)}`),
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
        ? button("Activate", () => change(`Let ${a.username} log in again?`, "Activate", `activate ${a.username}`))
        : button("Suspend", () => change(`Suspend ${a.username}?`, "Suspend", `suspend ${a.username}`, "They cannot log in until you activate the account.", true), "danger"),
      a.banned_until ? button("Unban", () => change(`Lift the ban on ${a.username}?`, "Unban", `unban ${a.id}`))
        : button("Ban", () => askHours(who, "ban", searchAccounts), "danger"),
      a.muted_until ? button("Unmute", () => change(`Unmute ${a.username}?`, "Unmute", `unmute ${a.id}`))
        : button("Mute", () => askHours(who, "mute", searchAccounts)),
      moderator
        ? button("Remove moderator", () => change(`Remove ${a.username} as moderator?`, "Remove", `role ${a.username} player`))
        : button("Make moderator", () => change(`Make ${a.username} a moderator?`, "Make moderator", `role ${a.username} moderator`, "They can use the moderation chat commands in the game.")),
    ));
}

async function newKey(account, serial) {
  if (!await ask({
    title: `Replace the access key of ${account.username}?`,
    text: `Serial ${serial}. The old key stops working.`,
    action: "Make a new key",
    danger: true,
  })) return;
  try {
    // Not through run(): the key must not end up in the log pane.
    const r = await api("/api/command", { line: `newkey ${serial}` });
    const key = (r.output.match(/: (\d{12}) /) || [])[1];
    if (!key) throw new Error(r.output);
    $("#key-for").textContent = `${account.username}, serial ${serial}`;
    $("#key-value").textContent = key;
    $("#key-dialog").showModal();
  } catch (err) {
    notify(err.message, true);
  }
}

$("#key-close").addEventListener("click", () => $("#key-dialog").close());
$("#key-dialog").addEventListener("close", () => { $("#key-value").textContent = ""; });
$("#account-form").addEventListener("submit", (e) => { e.preventDefault(); searchAccounts(); });

function button(label, onclick, extra = "") {
  return el("button", { class: `ghost small ${extra}`.trim(), type: "button", onclick }, label);
}

async function message(p) {
  const a = await ask({ title: `Message ${p.name}`, action: "Send", fields: [{ name: "text", label: "Message", required: "" }] });
  if (a && a.text) run(`msg ${p.guild_card} ${a.text}`);
}

async function askHours(p, what, then = () => {}) {
  const ban = what === "ban";
  const a = await ask({
    title: `${ban ? "Ban" : "Mute"} ${p.name}`,
    text: ban ? "They are disconnected and cannot log in." : "They can play, but not chat.",
    action: ban ? "Ban" : "Mute",
    danger: ban,
    fields: [{ ...HOURS, value: 24 }, REASON],
  });
  if (a) run([what, p.guild_card, a.hours, a.reason].filter(Boolean).join(" ")).then(then);
}

async function confirmRun(title, text, action, command) {
  if (await ask({ title, text, action })) run(command);
}

// --- console -------------------------------------------------------------------------------------------------------

const LEVELS = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];

/** Whether the level and text filters show this line. Typed commands and their output have no level: always shown. */
function shown(line) {
  const level = LEVELS.findIndex((l) => line.classList.contains(l));
  const text = $("#filter").value.toLowerCase();
  return (level < 0 || level >= Number($("#level").value)) && line.textContent.toLowerCase().includes(text);
}

function filterLog() {
  for (const line of $("#log").children) line.hidden = !shown(line);
}

function addLog(text, cls) {
  if (paused && !cls) {
    paused.push(text);
    if (paused.length > 2000) paused.shift();
    $("#pause").textContent = `Resume (${paused.length} new)`;
    return;
  }
  const log = $("#log");
  const level = cls || (text.match(/\b(TRACE|DEBUG|INFO|WARN|ERROR)\b/) || [])[1] || "INFO";
  const line = el("div", { class: level }, text);
  line.hidden = !shown(line);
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

$("#filter").addEventListener("input", filterLog);
$("#level").addEventListener("change", filterLog);
$("#pause").addEventListener("click", () => {
  const held = paused;
  paused = held ? null : [];
  $("#pause").textContent = held ? "Pause" : "Resume";
  $("#pause").setAttribute("aria-pressed", !held);
  for (const line of held || []) addLog(line);
});
$("#download").addEventListener("click", () => {
  const lines = [...$("#log").children].filter((l) => !l.hidden).map((l) => l.textContent);
  const link = el("a", {
    href: URL.createObjectURL(new Blob([lines.join("\n") + "\n"], { type: "text/plain" })),
    download: `rappy-log-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-")}.txt`,
  });
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
});
$("#clear").addEventListener("click", () => $("#log").replaceChildren());

/** Run a console command, show it in the log pane and return its output. */
async function run(line) {
  addLog(`> ${line}`, "cmd");
  let output;
  let failed = false;
  try {
    const r = await api("/api/command", { line });
    output = r.output || "";
    for (const l of (r.output || "").split("\n")) if (l) addLog(l, "out");
  } catch (err) {
    failed = true;
    output = `error: ${err.message}`;
    addLog(output, "ERROR");
  }
  if ($("#tab-console").hidden) notify(output, failed || output.startsWith("error"));
  refresh();
  return output;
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
  // The last argument of `give` is a name with spaces, so it is matched as a whole.
  if (words[0] === "give" && words.length > 2) {
    const text = words.slice(2).join(" ").toLowerCase();
    const names = new Map(picks().filter((i) => i.name.toLowerCase().startsWith(text)).reverse().map((i) => [i.name, i]));
    return [...names.values()].reverse().map((i) => ({ complete: `give ${words[1]} ${i.name}`, label: i.name, about: i.kind }));
  }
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
  if (save && !await ask({ title: "Save the config?", text: "The server picks it up within about 10 seconds.", action: "Save" })) return;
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

window.addEventListener("hashchange", () => {
  const name = location.hash.slice(1);
  if (!$("#app").hidden && document.querySelector(`[data-tab="${CSS.escape(name)}"]`)) showTab(name);
});

// --- start ---------------------------------------------------------------------------------------------------------

showApp().catch(() => showLogin());
