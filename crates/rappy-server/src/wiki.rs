//! Links from quests, items and map areas to the fan wikis' articles about them (`assets/wiki.tsv`, made and checked
//! by `tools/wiki_links.py`). Names without a trustworthy article have no link. The wikis are credited on every page of
//! the public site (`web`) and in docs/research/LICENSES_AND_PROVENANCE.md; none of their text is copied.

use crate::quests::Mode;
use std::collections::HashMap;
use std::sync::LazyLock;

/// (kind, name) -> address.
static LINKS: LazyLock<HashMap<(&str, &str), &str>> = LazyLock::new(|| {
    include_str!("../assets/wiki.tsv")
        .lines()
        .filter_map(|l| {
            let mut fields = l.split('\t');
            Some(((fields.next()?, fields.next()?), fields.next()?))
        })
        .collect()
});

fn find(kind: &str, name: &str) -> Option<&'static str> {
    LINKS.get(&(kind, name)).copied()
}

/// Battle and Challenge quests link to the article on their mode.
pub fn quest(name: &str, mode: Mode) -> Option<&'static str> {
    match mode {
        Mode::Battle => find("mode", "Battle mode"),
        Mode::Challenge => find("mode", "Challenge mode"),
        Mode::Normal | Mode::Download => find("quest", name),
    }
}

pub fn item(name: &str) -> Option<&'static str> {
    find("item", name)
}

/// A map area by its `ship::floor_name`.
pub fn area(name: &str) -> Option<&'static str> {
    find("area", name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        for ((kind, name), url) in LINKS.iter() {
            assert!(
                url.starts_with("https://wiki.pioneer2.net/w/")
                    || url.starts_with("https://phantasystar.fandom.com/wiki/"),
                "{kind} {name}: {url}"
            );
        }
        assert_eq!(item("Saber"), Some("https://wiki.pioneer2.net/w/Saber"));
        assert_eq!(
            item("CLAW"),
            Some("https://wiki.pioneer2.net/w/ES_Claw"),
            "the special weapon, not the enemy"
        );
        assert_eq!(item("????"), None);
        assert!(quest("Stage1", Mode::Challenge).is_some_and(|u| u.ends_with("/Challenge")));
        for episode in [1, 2] {
            for floor in 0..18 {
                let name = crate::ship::floor_name(episode, floor);
                assert!(area(&name).is_some(), "{name}");
            }
        }
    }
}
