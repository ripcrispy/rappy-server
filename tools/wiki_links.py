"""Build crates/rappy-server/assets/wiki.tsv: which wiki article each quest, item and map area links to.

Only names and addresses are kept, never article text. A name is linked when a wiki has an article of that title (or a
redirect) and it is about the right thing; the exceptions below were checked by hand. Names without a trustworthy
article are printed and stay unlinked. Usage, from the repository: python tools/wiki_links.py <content dir>
"""
import json
import pathlib
import re
import sys
import time
import tomllib
import urllib.parse
import urllib.request

EPHINEA = "https://wiki.pioneer2.net"
FANDOM = "https://phantasystar.fandom.com/wiki/"
OUT = pathlib.Path("crates/rappy-server/assets/wiki.tsv")

# Names whose article has another title. Quests that only the second wiki covers have a full address.
QUESTS = {
    "St. Valentine's Day": FANDOM + "St._Valentine%27s_Day_(PSO_Quest)",
    "The Tinkerbell's Dog 2": FANDOM + "The_Tinkerbell%27s_Dog_2",
    "Maximum Attack 2": "Maximum Attack",  # the article on all versions; only the later Ver2 has its own
}
ITEMS = {
    "DAVIL'S TAIL": "Devil's Tail",
    "GAME MAGAZNE": "Game Magazine",
    "Kit of MARK3": "Kit of Mark III",
    "P-ARMS'S BLADE": "P-Arms' Blade",
}
AREAS = {"Palace (battle)": "Palace", "Seaside (night)": "Seaside"}
# The title matches, but the article is about something else.
WRONG = {"Pioneer Warehouse", "Proof of Sonic Team", "Silver Badge", "Gold Badge", "????"}
MODES = {"Challenge mode": "Challenge", "Battle mode": "Game modes#Battle"}


def key(s):
    return re.sub(r"[^a-z0-9]", "", s.lower().replace("&", "and"))


def titles():
    """Article titles by `key`; a real article wins over a redirect, a plain title over one with a star."""
    found = {}
    for kind in ("redirects", "nonredirects"):
        more = {}
        while True:
            q = dict(action="query", list="allpages", aplimit=500, apfilterredir=kind, format="json", **more)
            req = urllib.request.Request(f"{EPHINEA}/api.php?{urllib.parse.urlencode(q)}",
                                         headers={"User-Agent": "Mozilla/5.0 (compatible; link-checker)"})
            with urllib.request.urlopen(req, timeout=30) as r:
                page = json.load(r)
            for t in (x["title"] for x in page["query"]["allpages"]):
                if not (t.endswith("*") and key(t) in found):
                    found[key(t)] = t
            if "continue" not in page:
                break
            more = page["continue"]
            time.sleep(0.5)
    return found


def url(title):
    if title.startswith("https:"):
        return title
    page, _, section = title.partition("#")
    return f"{EPHINEA}/w/{urllib.parse.quote(page.replace(' ', '_'), safe='/:(),!*')}" + (f"#{section}" if section else "")


def main():
    content = pathlib.Path(sys.argv[1])
    known = titles()
    rows, missing = {}, []

    def link(kind, name, aliases, title=None):
        title = title or aliases.get(name) or known.get(key(name))
        if name in WRONG or not title:
            missing.append(f"{kind}: {name}")
        else:
            rows[kind, name] = url(title)

    for q in tomllib.loads((content / "quests/quests.toml").read_text("utf-8"))["quest"]:
        if q.get("mode") not in ("battle", "challenge"):  # these link to the mode's article
            link("quest", q["name"], QUESTS)
    for name, title in MODES.items():
        link("mode", name, {}, title)

    text = (content / "tables/names-v3.json").read_text("utf-8")
    text = "\n".join(l for l in text.splitlines() if not l.strip().startswith("//"))
    for code, name in json.loads(re.sub(r",(\s*[}\]])", r"\1", text)).items():
        group, title = int(code[:4], 16), None
        if 0x70 <= group <= 0x88 or 0xA5 <= group <= 0xA9:
            title = known.get(key("ES " + name))  # special weapons share short names with other things ("CLAW")
            if not title:
                missing.append(f"item: {name} (special weapon)")
                continue
        elif disk := re.fullmatch(r"DISK Vol\.(\d)", name):
            title = next((t for t in known.values() if t.startswith(f'Disk Vol.{disk[1]} "')), None)
        link("item", name, ITEMS, title)

    floors = pathlib.Path("crates/rappy-server/src/ship/admin_view.rs").read_text("utf-8")
    for table in re.findall(r"const EP\d_FLOORS: \[&str; \d+\] = \[(.*?)\];", floors, re.S):
        for name in re.findall(r'"([^"]+)"', table):
            link("area", name, AREAS)

    lines = [f"{kind}\t{name}\t{address}" for (kind, name), address in sorted(rows.items())]
    OUT.write_text("\n".join(lines) + "\n", "utf-8", newline="\n")
    print(f"{len(lines)} links; without an article:", *sorted(set(missing)), sep="\n  ")


main()
