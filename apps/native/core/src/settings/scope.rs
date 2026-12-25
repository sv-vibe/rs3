//! Which environments and projects the settings pages show and change. Ports `settingsScope.ts`
//! and `settingsScopeAxis.ts`. A target that is gone resolves to nothing, never to another one.

/// One project folder on one environment.
#[derive(Clone, Debug, PartialEq)]
pub struct Checkout {
    pub environment: String,
    pub project: String,
    pub root: String,
}

impl Checkout {
    /// Tells it from other folders, on this environment and others.
    pub fn key(&self) -> String {
        format!("{}:{}", self.environment, self.root)
    }
}

/// The checkouts of one repository, on any environment.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub checkouts: Vec<Checkout>,
    pub is_archived: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub id: String,
    pub label: String,
    pub address: String,
}

/// What the user chose. All of it absent means every environment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub project: Option<String>,
    pub environment: Option<String>,
    pub checkout: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    All,
    Environment,
    Project,
    Checkout,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    /// Why the choice cannot be used otherwise.
    pub kind: Result<Kind, &'static str>,
    pub label: String,
    pub checkouts: Vec<Checkout>,
    pub environments: Vec<String>,
}

impl Scope {
    pub fn is_project(&self) -> bool {
        matches!(self.kind, Ok(Kind::Project | Kind::Checkout))
    }
}

pub fn resolve(choice: &Choice, groups: &[Group], environments: &[Known]) -> Scope {
    let unavailable = |why| Scope { kind: Err(why), label: "Unavailable selection".into(), checkouts: vec![], environments: vec![] };
    if choice.checkout.is_some() && choice.project.is_none() {
        return unavailable("Select a project to choose one of its checkouts.");
    }
    let environment = environments.iter().find(|known| Some(&known.id) == choice.environment.as_ref());
    if choice.environment.is_some() && environment.is_none() {
        return unavailable("This environment is no longer available.");
    }
    let Some(project) = &choice.project else {
        return match environment {
            Some(known) => Scope { kind: Ok(Kind::Environment), label: known.label.clone(), checkouts: vec![], environments: vec![known.id.clone()] },
            None => Scope { kind: Ok(Kind::All), label: "All environments".into(), checkouts: vec![], environments: environments.iter().map(|known| known.id.clone()).collect() },
        };
    };
    let Some(group) = groups.iter().find(|group| group.key == *project) else { return unavailable("This project is no longer available.") };
    let is_chosen = |checkout: &&Checkout| {
        choice.environment.as_ref().is_none_or(|id| *id == checkout.environment) && choice.checkout.as_ref().is_none_or(|key| *key == checkout.key())
    };
    let checkouts: Vec<Checkout> = group.checkouts.iter().filter(is_chosen).cloned().collect();
    let Some(first) = checkouts.first() else {
        return unavailable(match choice.checkout {
            Some(_) => "This checkout is no longer available in the selected project and environment.",
            None => "This project has no checkout on this environment.",
        });
    };
    if choice.checkout.is_none() {
        let mut ids: Vec<String> = Vec::new();
        for checkout in &checkouts {
            if !ids.contains(&checkout.environment) {
                ids.push(checkout.environment.clone());
            }
        }
        let place = environment.map_or("All checkouts", |known| &known.label);
        return Scope { kind: Ok(Kind::Project), label: format!("{} / {place}", group.name), checkouts, environments: ids };
    }
    let Some(home) = environments.iter().find(|known| known.id == first.environment) else {
        return unavailable("This checkout's environment is no longer available.");
    };
    let shares = group.checkouts.iter().any(|other| other.environment == first.environment && other.key() != first.key());
    let root = if shares { format!(" · {}", first.root) } else { String::new() };
    Scope { kind: Ok(Kind::Checkout), label: format!("{} / {}{root}", group.name, home.label), environments: vec![first.environment.clone()], checkouts }
}

/// For a page that shows one environment: the chosen one, or the first that can be used.
pub fn single(choice: &Choice, scope: &Scope, connected: &[String]) -> Choice {
    if choice.environment.is_some() || scope.kind.is_err() {
        return choice.clone();
    }
    let first = scope.environments.iter().find(|id| connected.contains(id)).or(scope.environments.first());
    Choice { environment: first.cloned(), ..choice.clone() }
}

/// Folders of one environment that only this choice can tell apart. Empty when there is no choice.
pub fn checkout_choices<'a>(group: &'a Group, choice: &Choice) -> Vec<&'a Checkout> {
    let chosen = group.checkouts.iter().find(|checkout| Some(checkout.key()) == choice.checkout);
    let environment = choice.environment.as_ref().or(chosen.map(|checkout| &checkout.environment));
    let found: Vec<_> = group.checkouts.iter().filter(|checkout| environment.is_none_or(|id| *id == checkout.environment)).collect();
    if found.len() > 1 && found.iter().all(|checkout| checkout.environment == found[0].environment) { found } else { vec![] }
}

/// An environment's name, and what tells it from others of the same name.
pub fn names(known: &Known, all: &[Known]) -> (String, String) {
    let twins: Vec<_> = all.iter().filter(|other| other.id != known.id && other.label == known.label).collect();
    let host = |known: &Known| url::Url::parse(&known.address).ok().map(|url| url[url::Position::BeforeHost..url::Position::AfterPort].to_owned()).filter(|host| !host.is_empty());
    let address = |known: &Known| host(known).unwrap_or_else(|| if known.address.is_empty() { known.id.clone() } else { known.address.clone() });
    let second = match () {
        _ if twins.is_empty() => String::new(),
        _ if twins.iter().any(|other| other.address == known.address) || known.address.is_empty() => known.id.clone(),
        _ if twins.iter().any(|other| address(other) == address(known)) => known.address.clone(),
        _ => address(known),
    };
    (known.label.clone(), second)
}
