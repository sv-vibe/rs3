use crate::{forge::list::fold, search::{Subject, fold_words, rank_threads}};
use rs3_wire::generated::{ServerProviderSkill as Skill, ServerProviderModel as Model, ServerProviderSlashCommand as Command};
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

pub fn threads(subjects: &[&Subject], query: &str, now: f64) -> Vec<usize> {
    if query.trim().is_empty() { return vec![]; }
    rank_threads(subjects, query, now, Some(5), false).into_iter().map(|(i, _)| i).collect()
}

pub fn projects(items: &[(&str, &str)], query: &str) -> Vec<usize> {
    let q = fold_words(query);
    if q.is_empty() { return vec![]; }
    let mut hits = vec![];
    for (i, &(title, root)) in items.iter().enumerate() {
        let title = fold_words(title);
        let folder = fold_words(root.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default());
        if title.contains(&q) || folder.contains(&q) { hits.push((title != q && folder != q, i)); }
    }
    hits.sort_unstable();
    hits.into_iter().take(5).map(|(_, i)| i).collect()
}

fn units(text: &str) -> usize { text.encode_utf16().count() }

fn direct(value: &str, q: &str, base: usize, model: bool) -> Option<usize> {
    if value.is_empty() || q.is_empty() { return None; }
    if value == q { return Some(base); }
    let penalty = if model { 0 } else { units(value).saturating_sub(units(q)).min(64) };
    if value.starts_with(q) { return Some(base + 2 + penalty); }
    let at = value.find(q)?;
    let markers = if !model && base == 0 { "-_/" } else { " -_/" };
    if model || base != 40 {
        for (i, c) in value.char_indices() {
            if markers.contains(c) && value[i+c.len_utf8()..].starts_with(q) {
                return Some(base + 4 + penalty + if model { 0 } else { 2 * units(&value[..=i]) });
            }
        }
    }
    Some(base + if !model && base == 40 { 4 } else { 6 } + penalty + if model { 0 } else { 2 * units(&value[..at]) })
}

fn score(value: &str, q: &str, base: usize) -> Option<usize> {
    if let Some(score) = direct(value, q, base, false) { return Some(score); }
    if base > 1 || q.is_empty() { return None; }
    let mut rest = value;
    let mut score = 100 + 10 * base + units(value).saturating_sub(units(q)).min(64);
    for (i, c) in q.chars().enumerate() {
        let position = rest.find(c)?;
        score += units(&rest[..position]) * if i == 0 { 2 } else { 4 };
        rest = &rest[position+c.len_utf8()..];
    }
    Some(score)
}

pub fn models(items: &[(&Model, &str, &str)], query: &str) -> Vec<usize> {
    static PART: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"[\p{L}\p{M}\p{N}]").unwrap());
    let q = fold(query).replace([':', '/'], " ");
    let loose = q.replace('-', " ");
    if loose.split_whitespace().map(units).sum::<usize>() < 2 { return vec![]; }
    for query in [&q, &loose] {
        let words: Vec<_> = query.split_whitespace().collect();
        let mut hits = vec![];
        for (i, &(model, driver, provider)) in items.iter().enumerate() {
            if model.is_legacy == Some(true) || model.supports_text_generation == Some(false) { continue; }
            let mut fields = [&model.name, model.short_name.as_deref().unwrap_or(""), model.sub_provider.as_deref().unwrap_or(""), driver, provider, "", &model.slug].map(|s| fold(s.trim()));
            fields[5] = fields[..5].iter().filter(|s| !s.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" ");
            let hay = format!("{} {}", fields[5], fields[6]);
            if !words.iter().all(|word| hay.starts_with(word) || hay.char_indices().any(|(at,c)| hay[at+c.len_utf8()..].starts_with(word) && !PART.is_match(c.encode_utf8(&mut [0;4])))) { continue; }
            let exact = [0,1,6].iter().any(|&i| fields[i].split_whitespace().eq(words.iter().copied()));
            let cost: usize = words.iter().filter_map(|word| fields.iter().enumerate().find_map(|(slot, s)| direct(s, word, slot * 10, true))).sum();
            hits.push((!exact, if exact { 0 } else { cost }, i));
        }
        hits.sort_unstable();
        if !hits.is_empty() || q == loose { return hits.into_iter().take(8).map(|(_,_,i)| i).collect(); }
    }
    vec![]
}

fn normalized(s: &str) -> String { s.to_lowercase().nfc().collect() }

pub fn label(skill: &Skill) -> &str {
    skill.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&skill.name)
}

fn skill_score(skill: &Skill, query: &str) -> Option<usize> {
    let q = normalized(query);
    [(0, Some(skill.name.as_str())), (1, Some(label(skill))), (20, skill.short_description.as_deref()), (30, skill.description.as_deref()), (40, skill.scope.as_deref())]
        .into_iter().filter_map(|(base, field)| score(&normalized(field?), &q, base)).min()
}

#[derive(Clone, Copy, Debug)]
pub enum CommandItem<'a> {
    Builtin(&'a str, &'a str),
    Provider(&'a Command),
    Skill(&'a Skill),
}

impl<'a> CommandItem<'a> {
    pub fn name(&self) -> &'a str {
        match self { Self::Builtin(name, _) => name, Self::Provider(command) => &command.name, Self::Skill(skill) => &skill.name }
    }

    pub fn description(&self) -> String {
        match self {
            Self::Builtin(_, description) => description.to_string(),
            Self::Provider(command) => command.description.as_ref().or_else(|| command.input.as_ref().map(|input| &input.hint)).cloned().unwrap_or_else(|| "Run provider command".into()),
            Self::Skill(skill) => skill.short_description.clone().or_else(|| skill.description.clone()).or_else(|| skill.scope.as_ref().map(|scope| format!("{scope} skill"))).unwrap_or_default(),
        }
    }
}

pub struct Slash<'a> {
    pub builtins: &'a [(&'a str, &'a str)],
    pub commands: &'a [Command],
    pub start: bool,
    pub show_skills: bool,
    pub driver: &'a str,
}

pub fn commands<'a>(skills: &'a [Skill], slash: Option<Slash<'a>>, query: &str) -> Vec<CommandItem<'a>> {
    use CommandItem::*;
    let mut names = HashSet::new();
    let skills: Vec<_> = skills.iter().filter(|s| s.enabled && s.user_invocable != Some(false) && names.insert(normalized(s.name.trim()))).collect();
    let mut items = vec![];
    if let Some(menu) = &slash {
        for &(name, desc) in menu.builtins {
            if menu.start || matches!(name, "model" | "secret") { items.push(Builtin(name, desc)); }
        }
        if menu.start {
            items.extend(menu.commands.iter().filter(|c| !names.contains(&normalized(c.name.trim())) && c.name != "fork" && !menu.builtins.iter().any(|(name,_)| *name == c.name)).map(Provider));
        }
    }
    if slash.as_ref().is_none_or(|menu| menu.show_skills) { items.extend(skills.into_iter().map(Skill)); }
    let q = if slash.is_some() { query.trim().trim_start_matches('/') } else { query.trim().trim_start_matches(super::currency) }.to_lowercase();
    if q.is_empty() { return items; }
    let folded = fold(&q);
    let driver = slash.as_ref().map_or("", |s| s.driver);
    let mut ranked = vec![];
    for item in items {
        let (cost, tie) = match item {
            Skill(skill) if slash.is_none() => (skill_score(skill, &q), format!("{}{}", label(skill).to_lowercase(), skill.name)),
            Skill(skill) => {
                let term = q.strip_prefix("skill:").unwrap_or(&q);
                let cost = if term.is_empty() || q == "skill" { Some(0) } else { skill_score(skill, term).or_else(|| "skill".starts_with(&q).then_some(usize::MAX)) };
                (cost, format!("2{}{driver}", skill.name))
            }
            _ => {
                let name = item.name();
                let cost = score(&fold(name), &folded, 0).map(|n| if n == 0 && normalized(name) != normalized(&q) { 1 } else { n });
                let desc = score(&fold(&item.description()), &folded, 20);
                (cost.into_iter().chain(desc).min(), if matches!(item, Provider(_)) { format!("1{name}{driver}") } else { format!("0{name}") })
            }
        };
        if let Some(cost) = cost { ranked.push((cost, (fold(&tie), tie), item)); }
    }
    ranked.sort_by(|a,b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_,_,item)| item).collect()
}
