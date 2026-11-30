//! Theme names. The window owns the colors.

/// Slug and label of every theme. The first one is the default.
const THEMES: &[(&str, &str)] = &[("night", "Night"), ("day", "Day"), ("taffy", "Taffy")];

/// Resolves a slug or alias to a slug and label.
pub(crate) fn parse(input: &str) -> Option<(&'static str, &'static str)> {
    let normalized = input.trim().to_lowercase().replace([' ', '_'], "-");
    let slug = match normalized.trim_matches('-') {
        "night" | "dark" | "white-smoke" | "whitesmoke" | "smoke" | "white" => "night",
        "day" | "light" => "day",
        "taffy" | "taffy-pink" | "pink" => "taffy",
        _ => return None,
    };
    THEMES.iter().copied().find(|(known, _)| *known == slug)
}

/// Missing or unknown saved values resolve to Night.
pub(crate) fn from_saved(value: Option<&str>) -> &'static str {
    value.and_then(parse).map_or("night", |(slug, _)| slug)
}

pub(crate) fn list(current: &str) -> String {
    let mut out = String::from("Themes:\n");
    for (slug, label) in THEMES {
        let marker = if *slug == current { "*" } else { " " };
        out.push_str(&format!("  {} {:<12} {}\n", marker, slug, label));
    }
    out.push_str("Usage: /themes <night|day|taffy>\n");
    out.push_str("Default: night\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_night_and_day_is_selectable() {
        assert_eq!(from_saved(None), "night");
        assert_eq!(from_saved(Some("")), "night");
        assert_eq!(from_saved(Some("nope")), "night");
        assert_eq!(parse("night"), Some(("night", "Night")));
        assert_eq!(parse("Light"), Some(("day", "Day")));
        assert_eq!(parse("taffy pink"), Some(("taffy", "Taffy")));
    }
}
