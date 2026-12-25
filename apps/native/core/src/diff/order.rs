//! The order files are reviewed in: `diffFileOrder.ts` and `changedFileKind.ts`, and the web panel's
//! plain order by path.
use regex::Regex;
use std::{cmp::Ordering, collections::HashMap, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Source,
    Tests,
    Generated,
}

#[derive(PartialEq)]
enum FileKind {
    Code,
    Tests,
    Mocks,
    Generated,
}

const GENERATED_FILES: [&str; 26] = [
    ".terraform.lock.hcl", "bun.lock", "bun.lockb", "cargo.lock", "composer.lock", "deno.lock", "flake.lock", "gemfile.lock", "go.sum",
    "go.work.sum", "gradle.lockfile", "mix.lock", "module.bazel.lock", "npm-shrinkwrap.json", "package-lock.json", "package.resolved",
    "packages.lock.json", "pdm.lock", "pipfile.lock", "pixi.lock", "pnpm-lock.yaml", "podfile.lock", "poetry.lock", "pubspec.lock",
    "uv.lock", "yarn.lock",
];
const GENERATED_DIRS: [&str; 3] = [
    "__generated__", "_generated", "generated",
];
const MOCK_DIRS: [&str; 10] = [
    "__fixtures__", "__mocks__", "__snapshots__", "fakes", "fixture", "fixtures", "mock", "mocks", "stubs", "testdata",
];
const TEST_DIRS: [&str; 9] = [
    "__tests__", "__test__", "cypress", "e2e", "evals", "spec", "specs", "test", "tests",
];
static GENERATED_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)(^zz_generated\.|\.generated\.|\.gen\.|\.(g|freezed)\.dart$|\.designer\.cs$|\.g(\.i)?\.cs$|\.pb\.(gw\.)?go$|\.(pb|grpc)\.swift$|\.pb(grpc|enum|json|server)?\.dart$|_pb2(_grpc)?\.pyi?$|_pb\.(js|ts|d\.ts)$|\.pb-c\.[ch]$|\.pb\.(cc|h)$|\.min\.(js|css)$|\.([cm]?js|jsx|d\.[cm]?ts|css)\.map$)"));
static MOCK_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)(\.snap$|\.(mocks?|fixtures?|stubs?|fakes?)\.[^.]+$)"));
static MOCK_PREFIX: LazyLock<Regex> = LazyLock::new(|| pattern(r"^([Mm]ocks?|[Ff]ixtures?|[Ss]tubs?|[Ff]akes?)([-_.A-Z]|$)"));
static TEST_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)(\.(test|spec|e2e|eval|stories)\.[^.]+$|\.(test|spec)-d\.[cm]?[jt]sx?$|\.(cy|story)\.[cm]?[jt]sx?$|_(tests?|spec)\.[^.]+$|^test_.+\.py$|^tests\.(py|rs)$|\.tftest\.(hcl|json)$|^conftest\.py$|^(vitest|jest)\.setup\.[^.]+$|\.bats$)"));
static CLASS_TEST_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"((Tests?|Spec)\.(java|kt|kts|scala|groovy|cs|php|swift|m)|Tests?\.mm)$"));
static CPP_FILE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\.(cc|cpp|cxx|mm|h|hpp)$"));
static CPP_UNITTEST_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)_unittests?\.[^.]+$"));
static CPP_CLASS_TEST_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"Tests?\.(cc|cpp|cxx)$"));
static CPP_CLASS_TEST_DIR: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(ut|ft|unittests|localtests)_"));
static STANDALONE_JS_TEST: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^(test|spec)\.([cm]?[jt]s|[jt]sx)$"));
static OUTPUT: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|/)(?:__snapshots__|dist|build|vendor)/|\.snap$"));

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("a valid pattern")
}

/// Documents count as code here: only tests and generated files stand apart.
fn kind(path: &str) -> FileKind {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let folders: Vec<String> = folders.split('/').map(str::to_lowercase).collect();
    let within = |names: &[&str]| folders.iter().any(|folder| names.contains(&folder.as_str()));
    let is_cpp_test = || {
        let in_test_folder = || folders.iter().any(|folder| CPP_CLASS_TEST_DIR.is_match(folder));
        CPP_FILE.is_match(name) && (CPP_UNITTEST_NAME.is_match(name) || within(&["unittests"]) || CPP_CLASS_TEST_NAME.is_match(name) && in_test_folder())
    };
    if GENERATED_FILES.contains(&name.to_lowercase().as_str()) || GENERATED_NAME.is_match(name) || within(&GENERATED_DIRS) {
        FileKind::Generated
    } else if MOCK_NAME.is_match(name) || MOCK_PREFIX.is_match(name) || within(&MOCK_DIRS) {
        FileKind::Mocks
    } else if TEST_NAME.is_match(name) || CLASS_TEST_NAME.is_match(name) || STANDALONE_JS_TEST.is_match(name) || within(&TEST_DIRS) || is_cpp_test() {
        FileKind::Tests
    } else {
        FileKind::Code
    }
}

pub fn is_test(path: &str) -> bool {
    matches!(kind(path), FileKind::Tests | FileKind::Mocks)
}

pub fn tier(path: &str) -> Tier {
    match kind(path) {
        _ if OUTPUT.is_match(path) => Tier::Generated,
        FileKind::Generated => Tier::Generated,
        FileKind::Tests | FileKind::Mocks => Tier::Tests,
        FileKind::Code => Tier::Source,
    }
}

/// A character's place in the root collation: marks, then digits, then letters without their case.
fn weight(c: char) -> (u32, char) {
    const MARKS: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    match c {
        c if c.is_whitespace() => (0, c),
        c if c.is_ascii_digit() => (200, c),
        c if c.is_alphabetic() => (300, c.to_lowercase().next().unwrap_or(c)),
        c => MARKS.find(c).map_or((199, c), |at| (at as u32 + 1, c)),
    }
}

/// How JavaScript's `localeCompare` orders ASCII paths; other letters go by code point.
pub fn compare(left: &str, right: &str) -> Ordering {
    let by_letter = left.chars().map(weight).cmp(right.chars().map(weight));
    // Lower case first, once nothing else tells them apart.
    by_letter.then_with(|| right.cmp(left))
}

/// The web panel's order: numbers by value, and case does not count.
pub fn compare_paths(left: &str, right: &str) -> Ordering {
    let keys = |text: &str| {
        let mut keys = Vec::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits > 0 {
                let number = rest[..digits].trim_start_matches('0');
                keys.push((200, number.len(), number.to_owned()));
                rest = &rest[digits..];
            } else {
                let (group, letter) = weight(c);
                keys.push((group, 0, letter.to_string()));
                rest = &rest[c.len_utf8()..];
            }
        }
        keys
    };
    keys(left).cmp(&keys(right))
}

/// Source, then tests, then generated files, each folder's files together so the list matches a tree.
pub fn for_review<T>(files: Vec<T>, path: impl Fn(&T) -> &str) -> Vec<T> {
    let mut ranked: Vec<(Tier, T)> = files.into_iter().map(|file| (tier(path(&file)), file)).collect();
    ranked.sort_by(|(left, a), (right, b)| left.cmp(right).then_with(|| compare(path(a), path(b))));
    by_folder(ranked.into_iter().map(|(_, file)| file).collect(), &path, 0)
}

fn by_folder<T>(files: Vec<T>, path: &impl Fn(&T) -> &str, depth: usize) -> Vec<T> {
    let (mut groups, mut places): (Vec<(bool, Vec<T>)>, HashMap<(String, bool), usize>) = Default::default();
    for file in files {
        let mut parts = path(&file).split('/').skip(depth);
        let key = (parts.next().unwrap_or_default().to_owned(), parts.next().is_some());
        let is_folder = key.1;
        let place = *places.entry(key).or_insert(groups.len());
        if place == groups.len() {
            groups.push((is_folder, vec![]));
        }
        groups[place].1.push(file);
    }
    groups.into_iter().flat_map(|(is_folder, group)| if is_folder { by_folder(group, path, depth + 1) } else { group }).collect()
}
