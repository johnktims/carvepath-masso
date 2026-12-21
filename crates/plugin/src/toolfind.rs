//! Finding tools in the Tool Database panel: the Find box's words and the filters beside it.
//!
//! Everything Find matched before still matches: each word in a tool's name, notes, group, type or
//! number, as typed. On top of that a word also matches
//!
//! - with spaces and punctuation left out on both sides (`endmill`, `vbit`, `46202` for 46-202);
//! - with one slip in a word of five letters or more, two from eight (`compresion`, `drills`);
//! - as a size: `6mm`, `1/4"`, `1 1/4 in` find tools of that diameter, and a plain number
//!   (`6`, `1/4`) one of that diameter in the tool's own units;
//! - the maker's name and part number, when the tool has them.
//!
//! `T5` (or `#5`) is the exception: it finds only the tool numbered 5 on the machine, not T50 to
//! T59, nor a tool whose part number or name reads T5.

use crate::tooldb::parse_amount;
use carvepath_engine::library::LibTool;
use carvepath_engine::ops::ToolKind;
use carvepath_engine::setup::JobUnits;

/// How close a size must be to a tool's diameter: half of 0.001 in, so a size typed to three
/// places in inches (or two in mm) finds the tool.
pub const SIZE_TOL_MM: f64 = 0.0127;

/// One word of the Find box.
#[derive(Debug, Clone, PartialEq)]
pub enum Word {
    /// `T5` or `#5`: the tool numbered 5 on the machine, and only that tool (a part number or
    /// name reading T5 doesn't count).
    Number(u32),
    /// A size with its unit, in mm, with the words it was typed as: a tool this diameter, or (as
    /// before) one with every one of those words in its text.
    Size(f64, Vec<String>),
    /// Anything else.
    Text(String),
}

fn unit_word(w: &str) -> bool {
    matches!(w, "mm" | "in" | "inch" | "inches")
}

fn starts_numeric(w: &str) -> bool {
    w.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.')
}

/// `t5`, `#5`: a tool number.
fn tool_number(w: &str) -> Option<u32> {
    let n = w.strip_prefix('t').or_else(|| w.strip_prefix('#'))?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then(|| n.parse().ok()).flatten()
}

/// A size with an explicit unit, in mm.
fn sized(text: &str) -> Option<f64> {
    match parse_amount(text)? {
        (v, Some(u)) if v > 0.0 => Some(v * u.mm()),
        _ => None,
    }
}

/// The Find box's words: lower case, with `1/4"` read as `1/4 in` (as before), and sizes with
/// their units kept together.
pub fn words(text: &str) -> Vec<Word> {
    let lower = text.to_lowercase().replace(['"', '\u{201d}', '\u{2033}'], " in ");
    let toks: Vec<&str> = lower.split_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if let Some(n) = tool_number(t) {
            out.push(Word::Number(n));
            i += 1;
            continue;
        }
        if starts_numeric(t) {
            // 1 1/4 in
            if i + 2 < toks.len()
                && t.chars().all(|c| c.is_ascii_digit())
                && toks[i + 1].contains('/')
                && unit_word(toks[i + 2])
                && let Some(mm) = sized(&toks[i..i + 3].join(" "))
            {
                out.push(Word::Size(mm, toks[i..i + 3].iter().map(|s| s.to_string()).collect()));
                i += 3;
                continue;
            }
            // 6 mm, 1/4 in, 1-1/4 in
            if i + 1 < toks.len()
                && unit_word(toks[i + 1])
                && parse_amount(&mixed_numbers(t)).is_some_and(|(_, u)| u.is_none())
                && let Some(mm) = sized(&format!("{}{}", mixed_numbers(t), toks[i + 1]))
            {
                out.push(Word::Size(mm, vec![t.to_string(), toks[i + 1].to_string()]));
                i += 2;
                continue;
            }
            // 6mm, 0.25in, 1-1/4in
            if let Some(mm) = sized(&mixed_numbers(t)) {
                out.push(Word::Size(mm, vec![t.to_string()]));
                i += 1;
                continue;
            }
        }
        out.push(Word::Text(t.to_string()));
        i += 1;
    }
    out
}

/// Letters and digits only.
fn compact(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Optimal string alignment distance: edits, with a swap of two neighbours counting as one.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut prev2: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cur[j] = cur[j].min(prev2[j - 2] + 1);
            }
        }
        prev2 = std::mem::replace(&mut prev, cur);
    }
    prev[b.len()]
}

/// Whether a word of letters is a slip away from one of `tokens`, or from how one of them starts
/// (a word still being typed).
fn near(word: &str, tokens: &[String]) -> bool {
    let w: Vec<char> = word.chars().collect();
    if w.len() < 5 || !w.iter().all(|c| c.is_alphabetic()) {
        return false;
    }
    let allowed = if w.len() >= 8 { 2 } else { 1 };
    tokens.iter().any(|t| {
        let t: Vec<char> = t.chars().collect();
        if t.len() + allowed < w.len() {
            return false;
        }
        if distance(&w, &t) <= allowed {
            return true;
        }
        // A start of the token about as long as the word.
        (w.len().saturating_sub(1)..=w.len() + 1).filter(|&k| k < t.len()).any(|k| distance(&w, &t[..k]) <= allowed)
    })
}

/// A tool's text as Find reads it.
pub struct Hay {
    /// As before: name, notes, group, type and number (`t5`), with `"` read as ` in `; then the
    /// maker and part number.
    text: String,
    compact: String,
    tokens: Vec<String>,
}

impl Hay {
    pub fn new(t: &LibTool, group: &str, kind: &str, machine: &str) -> Hay {
        let number = t.number_on(machine).map(|n| format!("t{n}")).unwrap_or_default();
        let text =
            format!("{} {} {} {} {} {} {}", t.name, t.notes, group, kind, number, t.manufacturer, t.part_number).to_lowercase().replace('"', " in ");
        let compact = compact(&text);
        let tokens = text.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).map(String::from).collect();
        Hay { text, compact, tokens }
    }
}

fn near_diameter(t: &LibTool, mm: f64) -> bool {
    (t.geometry.diameter - mm).abs() <= SIZE_TOL_MM
}

/// Whether a tool matches one word.
pub fn word_matches(w: &Word, hay: &Hay, t: &LibTool, machine: &str) -> bool {
    match w {
        Word::Number(n) => t.number_on(machine) == Some(*n),
        Word::Size(mm, typed) => near_diameter(t, *mm) || typed.iter().all(|x| hay.text.contains(x.as_str())),
        Word::Text(x) => {
            if hay.text.contains(x.as_str()) {
                return true;
            }
            let c = compact(x);
            if !c.is_empty() && hay.compact.contains(&c) {
                return true;
            }
            // A plain number: a diameter in the tool's own units.
            if let Some((v, None)) = parse_amount(x)
                && v > 0.0
                && near_diameter(t, v * t.units().mm())
            {
                return true;
            }
            near(x, &hay.tokens)
        }
    }
}

/// Whether a tool matches every word.
pub fn matches(words: &[Word], hay: &Hay, t: &LibTool, machine: &str) -> bool {
    words.iter().all(|w| word_matches(w, hay, t, machine))
}

// ---------------------------------------------------------------- filters ----

/// A diameter range, mm, both ends included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    pub lo: f64,
    pub hi: f64,
}

impl Sizes {
    pub fn holds(&self, mm: f64) -> bool {
        mm >= self.lo && mm <= self.hi
    }
}

/// An amount, in mm: in its own unit, else `default`.
fn amount_mm(text: &str, default: JobUnits) -> Option<f64> {
    let (v, u) = parse_amount(text)?;
    (v >= 0.0).then_some(v * u.unwrap_or(default).mm())
}

/// `1-1/4` (a whole number, a dash and a fraction, as bit makers' catalogs write sizes) as the
/// mixed number `1 1/4`, so it isn't read as a range from 1 to 1/4.
fn mixed_numbers(t: &str) -> String {
    let c: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len());
    for i in 0..c.len() {
        if c[i] == '-' && i > 0 && c[i - 1].is_ascii_digit() {
            // The whole number before the dash: digits only, starting a word.
            let start = (0..i).rev().take_while(|&j| c[j].is_ascii_digit()).last().unwrap_or(i);
            let whole = start == 0 || !(c[start - 1].is_ascii_alphanumeric() || matches!(c[start - 1], '.' | '/' | ','));
            // A fraction after it: digits, a slash, digits.
            let rest: String = c[i + 1..].iter().take_while(|x| x.is_ascii_digit() || **x == '/').collect();
            let fraction = rest.split_once('/').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('/'));
            if whole && fraction {
                out.push(' ');
                continue;
            }
        }
        out.push(c[i]);
    }
    out
}

/// The Diameter filter as typed: a size (`1/4"`, `6mm`, or a plain number in `default` units), a
/// range (`3-8mm`, `1/8 to 1/2 in`: the unit given once counts for both ends), or a bound (`<6mm`,
/// `>= 1/4in`). Empty: no filter.
pub fn sizes(text: &str, default: JobUnits) -> Result<Option<Sizes>, String> {
    let t = text.trim().to_lowercase().replace(['"', '\u{201d}', '\u{2033}'], "in").replace('\u{2264}', "<=").replace('\u{2265}', ">=");
    let t = mixed_numbers(&t);
    if t.is_empty() {
        return Ok(None);
    }
    let bad = || format!("Diameter: can't read '{}' (try 1/4in, 6mm, 3-8mm or <1/2in)", text.trim());
    let one = |s: &str| amount_mm(s.trim(), default).ok_or_else(bad);
    for (op, f) in [("<=", 0), (">=", 1), ("<", 2), (">", 3)] {
        if let Some(rest) = t.strip_prefix(op) {
            let v = one(rest)?;
            let tol = SIZE_TOL_MM;
            return Ok(Some(match f {
                0 => Sizes { lo: 0.0, hi: v + tol },
                1 => Sizes { lo: v - tol, hi: f64::INFINITY },
                2 => Sizes { lo: 0.0, hi: v - tol },
                _ => Sizes { lo: v + tol, hi: f64::INFINITY },
            }));
        }
    }
    let split = t.split_once(" to ").or_else(|| t.split_once("..")).or_else(|| t.split_once('-'));
    if let Some((a, b)) = split {
        let b_mm = one(b)?;
        // A unit given only at the end counts for both ends.
        let end_unit = parse_amount(b.trim()).and_then(|(_, u)| u).unwrap_or(default);
        let a_mm = match parse_amount(a.trim()).ok_or_else(bad)? {
            (v, Some(u)) => v * u.mm(),
            (v, None) => v * end_unit.mm(),
        };
        let (lo, hi) = if a_mm <= b_mm { (a_mm, b_mm) } else { (b_mm, a_mm) };
        return Ok(Some(Sizes { lo: lo - SIZE_TOL_MM, hi: hi + SIZE_TOL_MM }));
    }
    let v = one(&t)?;
    Ok(Some(Sizes { lo: v - SIZE_TOL_MM, hi: v + SIZE_TOL_MM }))
}

/// Whether a tool is by `maker`: its manufacturer, when set, else its name or notes naming it.
/// Spaces, punctuation, case and a slip in a longer name don't matter.
pub fn by_maker(maker: &str, t: &LibTool) -> bool {
    let want = compact(maker);
    if want.is_empty() {
        return true;
    }
    let of = if t.manufacturer.trim().is_empty() { format!("{} {}", t.name, t.notes) } else { t.manufacturer.clone() };
    if compact(&of).contains(&want) {
        return true;
    }
    let tokens: Vec<String> = of.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).map(String::from).collect();
    near(&maker.trim().to_lowercase(), &tokens)
}

/// The panel's filters, as read from what was typed and picked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filters {
    pub kind: Option<ToolKind>,
    pub maker: String,
    pub sizes: Option<Sizes>,
    pub pinned_only: bool,
}

impl Filters {
    pub fn any(&self) -> bool {
        self.kind.is_some() || !self.maker.trim().is_empty() || self.sizes.is_some() || self.pinned_only
    }
    pub fn pass(&self, t: &LibTool, pinned: bool) -> bool {
        self.kind.is_none_or(|k| k == t.geometry.kind)
            && by_maker(&self.maker, t)
            && self.sizes.is_none_or(|s| s.holds(t.geometry.diameter))
            && (!self.pinned_only || pinned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carvepath_engine::library::{Geometry, Number};

    fn tool(name: &str, kind: ToolKind, mm: f64, number: u32) -> LibTool {
        LibTool {
            id: name.to_lowercase().replace(' ', "-"),
            name: name.into(),
            geometry: Geometry { kind, diameter: mm, ..Geometry::default() },
            numbers: vec![Number { machine: "My router".into(), number }],
            ..LibTool::default()
        }
    }

    fn found(q: &str, t: &LibTool) -> bool {
        let hay = Hay::new(t, "End Mills", "End mill", "My router");
        matches(&words(q), &hay, t, "My router")
    }

    #[test]
    fn what_find_matched_before_still_matches() {
        let t = LibTool { notes: "Upcut, for MDF".into(), ..tool("1/4 in compression end mill", ToolKind::EndMill, 6.35, 5) };
        for q in ["1/4\" compression", "T5", "compression", "end mill", "mdf", "end mills", "1/4 in", "upcut"] {
            assert!(found(q, &t), "{q}");
        }
        assert!(!found("ball", &t));
    }

    #[test]
    fn a_tool_number_is_exact() {
        let t5 = tool("Five", ToolKind::EndMill, 3.0, 5);
        let t50 = tool("Fifty", ToolKind::EndMill, 3.0, 50);
        assert!(found("T5", &t5) && found("t5", &t5) && found("#5", &t5));
        assert!(!found("T5", &t50));
        assert!(found("T50", &t50) && !found("T50", &t5));
        let five_flute = LibTool { name: "5 flute spiral".into(), ..tool("x", ToolKind::EndMill, 3.0, 9) };
        assert!(!found("#5", &five_flute), "#5 is the number, not a separate 5 in the name");
        // A part number or name reading T5 or T99 is not a tool number.
        let decoy = LibTool { part_number: "T5".into(), name: "T99 bit".into(), ..tool("Decoy", ToolKind::EndMill, 6.35, 2) };
        for q in ["T5", "#5", "t5", "T99", "#99"] {
            assert!(!found(q, &decoy), "{q}");
        }
        assert!(found("T2", &decoy) && found("#2", &decoy));
    }

    #[test]
    fn spacing_punctuation_and_slips_are_forgiven() {
        let t = LibTool { manufacturer: "Amana Tool".into(), part_number: "46-202".into(), ..tool("V-bit 90° Up-cut", ToolKind::VBit, 12.7, 3) };
        for q in ["vbit", "v bit", "upcut", "46202", "46-202", "amana", "amanna", "AMANA 46202"] {
            assert!(found(q, &t), "{q}");
        }
        let c = tool("Compression spiral", ToolKind::EndMill, 6.35, 7);
        for q in ["compresion", "comprssion", "spirla", "compre"] {
            assert!(found(q, &c), "{q}");
        }
        assert!(!found("ball", &tool("Bull nose", ToolKind::BullNose, 6.0, 1)), "short words need to be exact");
        assert!(!found("46203", &t), "part numbers have no slips");
    }

    #[test]
    fn sizes_find_tools_in_either_unit() {
        let quarter = tool("Quarter end mill", ToolKind::EndMill, 6.35, 1);
        let six = tool("Six end mill", ToolKind::EndMill, 6.0, 2);
        let eighth = LibTool { units: Some(JobUnits::In), ..tool("Small", ToolKind::EndMill, 3.175, 3) };
        assert!(found("1/4\"", &quarter) && found("6.35mm", &quarter) && found("0.25 in", &quarter) && found("1/4in", &quarter));
        assert!(!found("6mm", &quarter) && found("6mm", &six) && found("6 mm", &six));
        assert!(found("1/8", &eighth) && found("0.125", &eighth), "a plain number in the tool's units");
        assert!(found("6", &six));
        assert!(!found("1/4\"", &six));
        let big = tool("Surfacing", ToolKind::EndMill, 31.75, 4);
        assert!(found("1 1/4 in", &big) && found("1 1/4\"", &big));
        assert!(found("1-1/4\"", &big) && found("1-1/4in", &big) && found("1-1/4 in", &big), "catalogs' mixed numbers");
        assert!(!found("1-1/4\"", &quarter));
        assert_eq!(words("1 1/4\" ball"), vec![Word::Size(31.75, vec!["1".into(), "1/4".into(), "in".into()]), Word::Text("ball".into())]);
    }

    #[test]
    fn the_diameter_filter_reads_sizes_ranges_and_bounds() {
        let r = |s: &str, u| sizes(s, u).unwrap().unwrap();
        assert!(r("1/4\"", JobUnits::Mm).holds(6.35) && !r("1/4\"", JobUnits::Mm).holds(6.0));
        assert!(r("6", JobUnits::Mm).holds(6.0) && r("1/4", JobUnits::In).holds(6.35));
        let range = r("3-8mm", JobUnits::In);
        assert!(range.holds(3.0) && range.holds(6.35) && range.holds(8.0) && !range.holds(9.0) && !range.holds(2.0));
        let range = r("1/8 to 1/2 in", JobUnits::Mm);
        assert!(range.holds(3.175) && range.holds(12.7) && !range.holds(13.0));
        let mixed = r("3mm-1/2in", JobUnits::Mm);
        assert!(mixed.holds(3.0) && mixed.holds(12.7));
        assert!(r("<6mm", JobUnits::Mm).holds(3.0) && !r("<6mm", JobUnits::Mm).holds(6.0) && r("<=6mm", JobUnits::Mm).holds(6.0));
        assert!(r(">= 1/4in", JobUnits::Mm).holds(6.35) && !r(">1/4in", JobUnits::Mm).holds(6.35));
        // Catalogs' mixed numbers: one size, not a range from 1 to 1/4.
        let big = r("1-1/4in", JobUnits::Mm);
        assert!(big.holds(31.75) && !big.holds(25.4) && !big.holds(6.35));
        assert!(r("1-1/4\"", JobUnits::Mm).holds(31.75) && r("<1-1/4in", JobUnits::Mm).holds(25.4));
        let span = r("1-1/4 to 1-1/2 in", JobUnits::Mm);
        assert!(span.holds(31.75) && span.holds(38.1) && !span.holds(25.4));
        let plain = r("3-8mm", JobUnits::Mm);
        assert!(plain.holds(6.0), "a plain range still reads as a range");
        assert!(r("1/8-1/4in", JobUnits::Mm).holds(4.0), "a range of fractions");
        assert_eq!(sizes("  ", JobUnits::Mm), Ok(None));
        assert!(sizes("quarter", JobUnits::Mm).is_err() && sizes("3-x", JobUnits::Mm).is_err());
    }

    #[test]
    fn filters_combine() {
        let mut t = tool("Downcut 1/8", ToolKind::EndMill, 3.175, 1);
        let f =
            Filters { kind: Some(ToolKind::EndMill), maker: "whiteside".into(), sizes: sizes("1/8in", JobUnits::Mm).unwrap(), pinned_only: false };
        assert!(!f.pass(&t, false), "no maker");
        t.manufacturer = "Whiteside".into();
        assert!(f.pass(&t, false));
        assert!(!Filters { pinned_only: true, ..f.clone() }.pass(&t, false) && Filters { pinned_only: true, ..f.clone() }.pass(&t, true));
        assert!(!Filters { kind: Some(ToolKind::VBit), ..f.clone() }.pass(&t, true));
        // Unknown maker: the name can name it.
        assert!(by_maker("amana", &tool("Amana 46202 V-bit", ToolKind::VBit, 12.7, 2)));
        assert!(!Filters::default().any() && f.any());
    }

    #[test]
    fn a_large_library_is_searched_quickly() {
        let tools: Vec<LibTool> = (0..5000)
            .map(|i| LibTool {
                manufacturer: ["Amana", "Whiteside", "Freud", ""][i % 4].into(),
                part_number: format!("{}-{}", 40 + i % 60, i),
                notes: "Two flute upcut spiral for hardwood and MDF".into(),
                ..tool(&format!("Tool {i} end mill"), ToolKind::EndMill, 1.0 + (i % 50) as f64 * 0.5, i as u32 + 1)
            })
            .collect();
        let start = std::time::Instant::now();
        let mut n = 0;
        for q in ["compresion spiral 1/4\"", "T4000", "amana 6mm", "zzzz nothing"] {
            let w = words(q);
            n += tools.iter().filter(|t| matches(&w, &Hay::new(t, "End Mills", "End mill", "My router"), t, "My router")).count();
        }
        assert!(n > 0);
        assert!(start.elapsed().as_secs_f64() < 2.0, "{:?}", start.elapsed());
    }
}
