//! The licence of this project, and those of the software built into it.

use std::collections::BTreeMap;

/// This project's own licence.
pub const OWN: &str = include_str!("../LICENSE");

/// The notices for everything else, as written by `licenses.sh`.
pub const THIRD_PARTY: &str = include_str!("../THIRD-PARTY-LICENSES.txt");

/// A library or font, and the licences it comes under.
#[derive(Debug, PartialEq)]
pub struct Library {
    /// Its name and version.
    pub name: &'static str,
    /// Who made it and where it is from, as far as it says.
    pub origin: &'static str,
    pub licences: Vec<Licence>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Licence {
    pub name: &'static str,
    pub text: &'static str,
}

/// Everything in [`THIRD_PARTY`], in alphabetical order.
pub fn libraries() -> Vec<Library> {
    parse(THIRD_PARTY)
}

/// Each section is a licence, with the libraries that use it.
fn parse(notices: &'static str) -> Vec<Library> {
    let section_start = format!("\n{}\n", "=".repeat(80));
    let text_start = format!("\n{}\n", "-".repeat(80));
    let mut libraries = BTreeMap::new();
    for section in notices.split(&section_start).skip(1) {
        let (name, used_by, text) = section
            .split_once("\n\nUsed by:\n")
            .and_then(|(name, rest)| {
                let (used_by, text) = rest.split_once(&text_start)?;
                Some((name, used_by, text.trim_matches('\n')))
            })
            .expect("the tests check the format of the built-in notices");
        for line in used_by.lines() {
            let line = line.trim();
            let (library, origin) = line.split_at(line.find([',', '(']).unwrap_or(line.len()));
            let library = library.trim_end();
            libraries
                .entry((library.to_lowercase(), library))
                .or_insert_with(|| Library {
                    name: library,
                    origin: origin.trim_start_matches(", "),
                    licences: Vec::new(),
                })
                .licences
                .push(Licence { name, text });
        }
    }
    libraries.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_are_listed_by_library() {
        let rule = "=".repeat(80);
        let line = "-".repeat(80);
        let notices = format!(
            "Intro\n\n{rule}\nMIT License\n\nUsed by:\n  \
             zoo 1.0.0, by Ann, Bob (https://example.com/zoo)\n  Ant 0.2.0\n{line}\n\nBe nice.\n\n\
             {rule}\nISC License\n\nUsed by:\n  zoo 1.0.0, by Ann, Bob\n{line}\n\n  Be kind.\n"
        );
        let mit = Licence {
            name: "MIT License",
            text: "Be nice.",
        };
        let isc = Licence {
            name: "ISC License",
            text: "  Be kind.",
        };
        assert_eq!(
            parse(notices.leak()),
            [
                Library {
                    name: "Ant 0.2.0",
                    origin: "",
                    licences: vec![mit],
                },
                Library {
                    name: "zoo 1.0.0",
                    origin: "by Ann, Bob (https://example.com/zoo)",
                    licences: vec![mit, isc],
                },
            ]
        );
    }

    #[test]
    fn the_built_in_notices_are_complete() {
        let libraries = libraries();
        for name in ["egui ", "native-tls ", "serde ", "Hack-Regular font"] {
            let found = libraries.iter().any(|l| l.name.starts_with(name));
            assert!(found, "no {name}");
        }
        for library in &libraries {
            let texts = library.licences.iter().map(|licence| licence.text);
            assert!(texts.clone().count() > 0);
            assert!(
                texts.min_by_key(|t| t.len()).unwrap().len() > 100,
                "{library:?}"
            );
        }
        // Nothing was lost in splitting the file up.
        let used = THIRD_PARTY.matches("\nUsed by:\n").count();
        let rules = THIRD_PARTY.lines().filter(|l| *l == "=".repeat(80)).count();
        assert_eq!(used, rules);
        assert!(!THIRD_PARTY.contains('\r'));
    }
}
