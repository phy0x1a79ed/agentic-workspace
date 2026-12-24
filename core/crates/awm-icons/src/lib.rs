//! Tabler's outline icons, from one pinned file (`update.py` writes it).

use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, PartialEq, Eq)]
pub struct Icon {
    pub name: &'static str,
    pub category: &'static str,
    pub tags: &'static str,
    /// The inside of an SVG 24 by 24, for a stroke of 2 and no fill.
    pub drawing: &'static str,
}

pub const DATA: &str = include_str!("../tabler.tsv");

static ALL: LazyLock<Vec<Icon>> = LazyLock::new(|| {
    let row = |line: &'static str| {
        let mut cells = line.splitn(4, '\t');
        Some(Icon { name: cells.next()?, category: cells.next()?, tags: cells.next()?, drawing: cells.next()? })
    };
    DATA.lines().filter(|l| !l.starts_with('#')).filter_map(row).collect()
});
static BY_NAME: LazyLock<HashMap<&'static str, &'static Icon>> = LazyLock::new(|| ALL.iter().map(|i| (i.name, i)).collect());

pub fn all() -> &'static [Icon] {
    &ALL
}

pub fn get(name: &str) -> Option<&'static Icon> {
    BY_NAME.get(name).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_of_the_file_is_an_icon_with_a_plain_drawing() {
        assert_eq!(all().len(), DATA.lines().count() - 1);
        for icon in all() {
            let shapes = icon.drawing.matches('<').count();
            assert!(shapes > 0 && icon.drawing.matches("<path ").count() == shapes, "{}", icon.name);
        }
        assert_eq!(get("plant").map(|i| i.category), Some("Nature"));
        assert_eq!(get("no-such-icon"), None);
    }
}
