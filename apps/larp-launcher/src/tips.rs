// What is said under the pointer, in one shape everywhere: a title, a sentence to a line with room between the thoughts,
// what a line is about in bold, what something costs in color, and small at the foot where a thing is and comes from.
//
// The texts stay plain (a blank line parts two thoughts). Only these are marked in them:
/// Before a title, and before a line that says what is wanting.
const TITLE: char = '\u{1}';
const WANTS: char = '\u{2}';
/// Round a name to be told apart. (Round what something costs: `*`.)
const NAMED: char = '\u{3}';

/// `text` under the title `name`, if it says anything.
fn titled(name: &str, text: &str) -> String {
    let name = name.trim_end_matches([':', '\u{ff1a}', ' ']);
    if text.is_empty() { String::new() } else { format!("{TITLE}{name}\n\n{text}") }
}
/// `text` with each of `names` told apart where it first stands, also where a sentence writes its first letter small.
fn told_apart(text: &str, names: &[&str]) -> String {
    let mut text = text.to_owned();
    for name in names {
        let small = name.chars().next().map(|c| c.to_lowercase().chain(name.chars().skip(1)).collect::<String>()).unwrap_or_default();
        if let Some(own) = [*name, small.as_str()].into_iter().find(|n| !n.is_empty() && text.contains(n)) {
            text = text.replacen(own, &format!("{NAMED}{own}{NAMED}"), 1);
        }
    }
    text
}
/// The sentences of a thought. A period ends one only before a space and a capital (or a script without them), and not
/// after a single letter: "e.g. 20" and "z. B." are not two.
fn sentences(text: &str) -> Vec<&str> {
    let (mut out, mut from) = (vec![], 0);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (i, &(at, ch)) in chars.iter().enumerate() {
        let next = chars.get(i + 1).map(|c| c.1);
        let ends = match ch {
            '\u{3002}' | '\u{ff01}' | '\u{ff1f}' => next.is_some(),
            '.' | '!' | '?' | '\u{964}' | '\u{6d4}' | '\u{61f}' => {
                let word = chars[..i].iter().rev().take_while(|c| !c.1.is_whitespace()).count();
                next == Some(' ') && word > 1 && chars.get(i + 2).is_some_and(|c| !c.1.is_lowercase() && !c.1.is_ascii_digit())
            }
            _ => false,
        };
        if ends {
            let end = at + ch.len_utf8();
            out.push(text[from..end].trim());
            from = end;
        }
    }
    out.push(text[from..].trim());
    out.retain(|s| !s.is_empty());
    out
}
/// Whether a line is a folder or an address.
fn is_place(line: &str) -> bool {
    line.starts_with("https://") || line.starts_with("\\\\") || line.get(1..3) == Some(":\\")
}
/// One line: what it is about, up to its colon, in bold; a cost in color; the rest plain.
fn tip_line(line: &str, font: FontId, ink: Color32) -> egui::text::LayoutJob {
    let strong = FontId::new(font.size, FontFamily::Name("semibold".into()));
    let mut job = egui::text::LayoutJob::default();
    // (A name is short, or has its kind in brackets behind it; what is longer is half of a sentence.)
    let about = line.char_indices().take(44).find(|&(at, ch)| ch == '\u{ff1a}' || (ch == ':' && line[at + 1..].starts_with(' '))).map_or(0, |(at, ch)| at + ch.len_utf8());
    let about = if line[..about].chars().count() <= 24 || line[..about].contains(['(', '\u{ff08}']) { about } else { 0 };
    let mut put = |text: &str, bold: bool| {
        for (i, part) in text.split('*').enumerate() {
            for (j, part) in part.split(NAMED).enumerate().filter(|(_, p)| !p.is_empty()) {
                let format = match (i % 2, bold || j % 2 == 1) {
                    (1, _) => egui::TextFormat::simple(strong.clone(), c::WARN()),
                    (_, true) => egui::TextFormat::simple(strong.clone(), c::INK()),
                    _ => egui::TextFormat::simple(font.clone(), ink),
                };
                job.append(part, 0., format);
            }
        }
    };
    put(&line[..about], true);
    put(&line[about..], false);
    job
}
/// All of a tooltip.
fn tip_body(ui: &mut egui::Ui, text: &str) {
    ui.spacing_mut().item_spacing.y = 3.;
    let say = |ui: &mut egui::Ui, job: egui::text::LayoutJob| drop(ui.add(egui::Label::new(job).wrap()));
    for (i, thought) in text.split("\n\n").filter(|t| !t.trim().is_empty()).enumerate() {
        if i > 0 {
            ui.add_space(5.);
        }
        if let Some(title) = thought.strip_prefix(TITLE) {
            say(ui, egui::text::LayoutJob::simple(title.to_owned(), face("semibold", 14.), c::INK(), f32::INFINITY));
        } else if let Some(wants) = thought.strip_prefix(WANTS) {
            say(ui, egui::text::LayoutJob::simple(wants.to_owned(), face("semibold", 12.7), c::WARN(), f32::INFINITY));
        } else if thought.lines().any(is_place) {
            // Where it is and where it is from, and how it comes from there: for whoever looks for it.
            for line in thought.lines() {
                let line = line.strip_prefix("https://").unwrap_or(line);
                say(ui, egui::text::LayoutJob::simple(line.to_owned(), FontId::new(larger(11.), FontFamily::Proportional), c::DIM(), f32::INFINITY));
            }
        } else {
            for line in thought.lines().flat_map(sentences) {
                say(ui, tip_line(line, desc(), c::TEXT()));
            }
        }
    }
}
/// `text` under the pointer, in that shape.
fn tip(res: egui::Response, text: &str) -> egui::Response {
    if text.is_empty() { res } else { res.on_hover_ui(|ui| tip_body(ui, text)) }
}

#[cfg(test)]
mod tip_tests {
    use super::*;

    #[test]
    fn a_thought_is_told_sentence_by_sentence() {
        for (text, want) in [
            ("It runs on RTX cards only.", vec!["It runs on RTX cards only."]),
            ("The DLSS 3.7 network. Light, e.g. 2 ms. Needs 16 GB. Good.", vec!["The DLSS 3.7 network.", "Light, e.g. 2 ms.", "Needs 16 GB.", "Good."]),
            ("Mit z. B. Auto 30. Gut.", vec!["Mit z. B. Auto 30.", "Gut."]),
            ("\u{7f51}\u{7edc}\u{3002}\u{753b}\u{9762}\u{3002}", vec!["\u{7f51}\u{7edc}\u{3002}", "\u{753b}\u{9762}\u{3002}"]),
        ] {
            assert_eq!(sentences(text), want);
        }
        assert!(is_place("https://github.com") && is_place("C:\\LumeGX\\bin") && !is_place("Auto 30: 15") && !is_place("\u{7f51}\u{7edc}"));
        assert_eq!(told_apart("Set the real frame cap.", &["Real frame cap"]), "Set the \u{3}real frame cap\u{3}.");
        let job = tip_line("Preset K (extra): takes *2.5* times", desc(), Color32::GRAY);
        assert_eq!((job.text.as_str(), job.sections.len()), ("Preset K (extra): takes 2.5 times", 4));
        assert_eq!(tip_line("Upscaling renders below the output size: faster.", desc(), Color32::GRAY).sections.len(), 1);
    }
}
